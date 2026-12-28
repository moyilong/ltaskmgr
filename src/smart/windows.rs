use super::{
    Device, State,
    raw::{self, AtaCommand, Identity},
};
use std::{
    mem::{offset_of, size_of},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::{
    Foundation::*,
    Storage::{FileSystem::*, IscsiDisc::*},
    System::{IO::DeviceIoControl, Ioctl::*},
};

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: this owned handle came from CreateFileW and is closed once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}
fn open(path: &str, access: u32) -> Result<Handle, String> {
    let path: Vec<_> = path.encode_utf16().chain([0]).collect();
    // SAFETY: path is NUL terminated. No security attributes or template handle are used.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        Err(std::io::Error::last_os_error().to_string())
    } else {
        Ok(Handle(handle))
    }
}
fn control(
    handle: &Handle,
    code: u32,
    input: *const std::ffi::c_void,
    input_len: usize,
    output: *mut std::ffi::c_void,
    output_len: usize,
) -> Result<usize, String> {
    let mut returned = 0;
    // SAFETY: all callers pass live buffers of the declared lengths and synchronous handles.
    if unsafe {
        DeviceIoControl(
            handle.0,
            code,
            input,
            input_len as u32,
            output,
            output_len as u32,
            &mut returned,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if returned as usize > output_len {
        return Err("驱动返回长度超出缓冲区".into());
    }
    Ok(returned as usize)
}
fn disks() -> Result<Vec<String>, String> {
    let mut buffer = vec![0u16; 65536];
    // SAFETY: null name requests the DOS-device list in the bounded UTF-16 buffer.
    let count = unsafe { QueryDosDeviceW(ptr::null(), buffer.as_mut_ptr(), buffer.len() as u32) };
    if count == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if count as usize > buffer.len() {
        return Err("设备列表长度超出缓冲区".into());
    }
    let mut disks: Vec<_> = buffer[..count as usize]
        .split(|v| *v == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .filter(|s| {
            s.strip_prefix("PhysicalDrive")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|s| format!("\\\\.\\{s}"))
        .collect();
    disks.sort();
    disks.dedup();
    Ok(disks)
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
fn descriptor(handle: &Handle) -> Result<(Identity, i32), String> {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut data = vec![0u8; 65536];
    let returned = control(
        handle,
        IOCTL_STORAGE_QUERY_PROPERTY,
        (&query as *const STORAGE_PROPERTY_QUERY).cast(),
        size_of::<STORAGE_PROPERTY_QUERY>(),
        data.as_mut_ptr().cast(),
        data.len(),
    )?;
    data.truncate(returned);
    if returned < 36 {
        return Err("设备描述符过短".into());
    }
    let text = |field| {
        let offset = u32_at(&data, field).unwrap_or(0) as usize;
        if offset == 0 {
            return String::new();
        }
        let Some(bytes) = data.get(offset..) else {
            return String::new();
        };
        String::from_utf8_lossy(bytes.split(|b| *b == 0).next().unwrap_or_default())
            .trim()
            .to_owned()
    };
    Ok((
        Identity {
            model: format!("{} {}", text(12), text(16)).trim().to_owned(),
            serial: text(24),
            firmware: text(20),
            capacity: None,
        },
        u32_at(&data, 28).unwrap_or(0) as i32,
    ))
}

#[repr(C)]
struct ProtocolQuery {
    property: i32,
    kind: i32,
    protocol: STORAGE_PROTOCOL_SPECIFIC_DATA,
    data: [u8; 512],
}
fn nvme_bytes(handle: &Handle) -> Result<[u8; 512], String> {
    let mut query = ProtocolQuery {
        property: StorageDeviceProtocolSpecificProperty,
        kind: PropertyStandardQuery,
        protocol: STORAGE_PROTOCOL_SPECIFIC_DATA {
            ProtocolType: ProtocolTypeNvme,
            DataType: NVMeDataTypeLogPage as u32,
            ProtocolDataRequestValue: 2,
            ProtocolDataOffset: size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>() as u32,
            ProtocolDataLength: 512,
            ProtocolDataRequestSubValue4: 1,
            ..Default::default()
        },
        data: [0; 512],
    };
    let pointer = (&mut query as *mut ProtocolQuery).cast();
    let returned = control(
        handle,
        IOCTL_STORAGE_QUERY_PROPERTY,
        pointer,
        size_of::<ProtocolQuery>(),
        pointer,
        size_of::<ProtocolQuery>(),
    )?;
    // SAFETY: the initialized repr(C) buffer remains alive, with length validated by control().
    let bytes = unsafe {
        std::slice::from_raw_parts((&query as *const ProtocolQuery).cast::<u8>(), returned)
    };
    protocol_log(bytes)
}
fn protocol_log(bytes: &[u8]) -> Result<[u8; 512], String> {
    let required = size_of::<STORAGE_PROTOCOL_DATA_DESCRIPTOR>();
    if bytes.len() < required
        || u32_at(bytes, 0).unwrap_or(0) < required as u32
        || u32_at(bytes, 4).unwrap_or(0) < required as u32
    {
        return Err("NVMe 协议描述符长度或版本错误".into());
    }
    if u32_at(bytes, 8) != Some(ProtocolTypeNvme as u32)
        || u32_at(bytes, 12) != Some(NVMeDataTypeLogPage as u32)
    {
        return Err("驱动返回了不同的存储协议".into());
    }
    let offset = u32_at(bytes, 24).unwrap_or(0) as usize;
    let length = u32_at(bytes, 28).unwrap_or(0) as usize;
    if offset < size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>() || length < 512 {
        return Err("NVMe 数据偏移或长度错误".into());
    }
    let start = 8usize.checked_add(offset).ok_or("NVMe 偏移溢出")?;
    bytes
        .get(start..start.checked_add(512).ok_or("NVMe 偏移溢出")?)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| "NVMe 健康日志被截断".into())
}

#[repr(C)]
struct AtaPacket {
    header: ATA_PASS_THROUGH_EX,
    data: [u8; 512],
}
#[repr(C)]
struct ScsiPacket {
    header: SCSI_PASS_THROUGH,
    sense: [u8; 64],
    data: [u8; 512],
}
fn ata_direct(handle: &Handle, command: AtaCommand) -> Result<([u8; 512], Option<bool>), String> {
    let mut packet = AtaPacket {
        header: ATA_PASS_THROUGH_EX {
            Length: size_of::<ATA_PASS_THROUGH_EX>() as u16,
            AtaFlags: (ATA_FLAGS_DRDY_REQUIRED
                | if command.data_in() {
                    ATA_FLAGS_DATA_IN
                } else {
                    0
                }) as u16,
            DataTransferLength: if command.data_in() { 512 } else { 0 },
            TimeOutValue: 2,
            DataBufferOffset: offset_of!(AtaPacket, data),
            CurrentTaskFile: command.registers(),
            ..Default::default()
        },
        data: [0; 512],
    };
    let pointer = (&mut packet as *mut AtaPacket).cast();
    let returned = control(
        handle,
        IOCTL_ATA_PASS_THROUGH,
        pointer,
        size_of::<AtaPacket>(),
        pointer,
        size_of::<AtaPacket>(),
    )?;
    if returned < size_of::<ATA_PASS_THROUGH_EX>() || packet.header.CurrentTaskFile[6] & 0x21 != 0 {
        return Err("ATA 命令失败".into());
    }
    if command.data_in()
        && (packet.header.DataTransferLength != 512 || returned < offset_of!(AtaPacket, data) + 512)
    {
        return Err("ATA 数据页被截断".into());
    }
    let status = raw::ata_status(
        packet.header.CurrentTaskFile[3],
        packet.header.CurrentTaskFile[4],
    );
    Ok((
        packet.data,
        if command == AtaCommand::Status {
            status
        } else {
            None
        },
    ))
}
fn ata_sat(handle: &Handle, command: AtaCommand) -> Result<([u8; 512], Option<bool>), String> {
    let mut packet = ScsiPacket {
        header: SCSI_PASS_THROUGH {
            Length: size_of::<SCSI_PASS_THROUGH>() as u16,
            CdbLength: 16,
            SenseInfoLength: 64,
            DataIn: if command.data_in() {
                SCSI_IOCTL_DATA_IN
            } else {
                SCSI_IOCTL_DATA_UNSPECIFIED
            } as u8,
            DataTransferLength: if command.data_in() { 512 } else { 0 },
            TimeOutValue: 2,
            DataBufferOffset: offset_of!(ScsiPacket, data),
            SenseInfoOffset: offset_of!(ScsiPacket, sense) as u32,
            Cdb: command.cdb(),
            ..Default::default()
        },
        sense: [0; 64],
        data: [0; 512],
    };
    let pointer = (&mut packet as *mut ScsiPacket).cast();
    let returned = control(
        handle,
        IOCTL_SCSI_PASS_THROUGH,
        pointer,
        size_of::<ScsiPacket>(),
        pointer,
        size_of::<ScsiPacket>(),
    )?;
    if returned < size_of::<SCSI_PASS_THROUGH>() {
        return Err("SCSI 描述符被截断".into());
    }
    if command == AtaCommand::Status {
        let sense_length = usize::from(packet.header.SenseInfoLength).min(64);
        if returned < offset_of!(ScsiPacket, sense) + sense_length {
            return Err("SCSI 状态数据被截断".into());
        }
        return raw::sense_status(&packet.sense[..sense_length])
            .map(|status| (packet.data, Some(status)))
            .ok_or_else(|| "设备未返回 ATA 健康状态".into());
    }
    if packet.header.ScsiStatus != 0
        || packet.header.DataTransferLength != 512
        || returned < offset_of!(ScsiPacket, data) + 512
    {
        return Err("ATA/SAT 只读直通失败".into());
    }
    Ok((packet.data, None))
}
fn ata(path: &str, mut identity: Identity) -> Device {
    let read = |identity: &mut Identity| -> Result<Device, String> {
        // ATA/SCSI pass-through requires these access rights even for read-only commands.
        let handle = open(path, GENERIC_READ | GENERIC_WRITE)?;
        let command = |c| ata_direct(&handle, c).or_else(|_| ata_sat(&handle, c));
        if let Ok((bytes, _)) = command(AtaCommand::Identify)
            && let Some(value) = raw::ata_identity(&bytes)
        {
            *identity = value;
        }
        let (data, _) = command(AtaCommand::Data)?;
        let thresholds = command(AtaCommand::Thresholds).ok().map(|(d, _)| d);
        let status = command(AtaCommand::Status).ok().and_then(|(_, s)| s);
        raw::ata_report(
            path,
            identity.clone(),
            &data,
            thresholds.as_ref().map(|d| d.as_slice()),
            status,
        )
    };
    read(&mut identity).unwrap_or_else(|e| raw::failure(path, identity, "ATA/SATA", e))
}

pub(super) fn read_all(stop: &AtomicBool) -> State {
    let mut state = State::default();
    let paths = match disks() {
        Ok(paths) => paths,
        Err(error) => {
            return State {
                message: Some(error),
                ..State::default()
            };
        }
    };
    for path in paths {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let read = || -> Result<Device, String> {
            let handle = open(&path, 0)?;
            let (identity, bus) = descriptor(&handle)?;
            if bus == BusTypeNvme {
                Ok(
                    match nvme_bytes(&handle).and_then(|bytes| {
                        raw::nvme_health(
                            &path,
                            &identity.model,
                            &identity.serial,
                            &identity.firmware,
                            &bytes,
                        )
                    }) {
                        Ok(d) => d,
                        Err(e) => raw::failure(&path, identity, "NVMe", e),
                    },
                )
            } else {
                Ok(ata(&path, identity))
            }
        };
        state
            .devices
            .push(read().unwrap_or_else(|e| raw::failure(&path, Identity::default(), "未知", e)));
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nvme_protocol_offsets_and_truncation_are_checked() {
        let mut bytes = vec![0u8; 560];
        for (offset, value) in [(0, 48u32), (4, 48), (8, 3), (12, 2), (24, 40), (28, 512)] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[48] = 7;
        assert_eq!(protocol_log(&bytes).unwrap()[0], 7);
        assert!(protocol_log(&bytes[..559]).is_err());
        bytes[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(protocol_log(&bytes).is_err());
        bytes[24..28].copy_from_slice(&0u32.to_le_bytes());
        assert!(protocol_log(&bytes).is_err());
    }
}
