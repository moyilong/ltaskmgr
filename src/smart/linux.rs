use super::{
    Device, State,
    raw::{self, AtaCommand, Identity},
};
use std::{
    ffi::c_void,
    fs::{self, File},
    os::fd::AsRawFd,
    path::Path,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

fn text(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

#[repr(C)]
#[derive(Default)]
struct NvmeAdmin {
    opcode: u8,
    flags: u8,
    reserved: u16,
    nsid: u32,
    cdw2: u32,
    cdw3: u32,
    metadata: u64,
    address: u64,
    metadata_len: u32,
    data_len: u32,
    cdw10: u32,
    cdw11: u32,
    cdw12: u32,
    cdw13: u32,
    cdw14: u32,
    cdw15: u32,
    timeout_ms: u32,
    result: u32,
}

fn nvme(path: &str, sys: &Path) -> Device {
    let identity = Identity {
        model: text(sys.join("model")),
        serial: text(sys.join("serial")),
        firmware: text(sys.join("firmware_rev")),
        capacity: None,
    };
    let read = || -> Result<Device, String> {
        let file = File::open(path).map_err(|e| format!("无法打开 {path}：{e}"))?;
        let mut data = [0u8; 512];
        let mut command = NvmeAdmin {
            opcode: 2,
            nsid: u32::MAX,
            address: data.as_mut_ptr() as usize as u64,
            data_len: 512,
            cdw10: (127 << 16) | (1 << 15) | 2,
            timeout_ms: 2000,
            ..NvmeAdmin::default()
        };
        // SAFETY: this is the kernel's NVME_IOCTL_ADMIN_CMD layout. The live output
        // buffer is 512 bytes. Get Log Page retains asynchronous events (RAE=1).
        // glibc uses unsigned long for request; musl uses int. Cast the u32
        // request to libc's inferred ABI type, preserving its high bit on musl.
        let result = unsafe { libc::ioctl(file.as_raw_fd(), 0xc048_4e41u32 as _, &mut command) };
        if result < 0 {
            return Err(format!(
                "NVMe 健康日志读取失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        if result != 0 {
            return Err(format!("NVMe 命令状态：0x{result:x}"));
        }
        raw::nvme_health(
            path,
            &identity.model,
            &identity.serial,
            &identity.firmware,
            &data,
        )
    };
    read().unwrap_or_else(|error| raw::failure(path, identity, "NVMe", error))
}

#[repr(C)]
struct SgIo {
    interface_id: i32,
    direction: i32,
    command_len: u8,
    sense_max: u8,
    iovec_count: u16,
    transfer_len: u32,
    transfer: *mut c_void,
    command: *mut u8,
    sense: *mut u8,
    timeout: u32,
    flags: u32,
    pack_id: i32,
    user: *mut c_void,
    status: u8,
    masked_status: u8,
    message_status: u8,
    sense_written: u8,
    host_status: u16,
    driver_status: u16,
    residual: i32,
    duration: u32,
    info: u32,
}

fn ata_command(file: &File, command: AtaCommand) -> Result<([u8; 512], Option<bool>), String> {
    let mut data = [0u8; 512];
    let mut sense = [0u8; 64];
    let mut cdb = command.cdb();
    let mut io = SgIo {
        interface_id: i32::from(b'S'),
        direction: if command.data_in() { -3 } else { -1 },
        command_len: 16,
        sense_max: 64,
        iovec_count: 0,
        transfer_len: if command.data_in() { 512 } else { 0 },
        transfer: if command.data_in() {
            data.as_mut_ptr().cast()
        } else {
            ptr::null_mut()
        },
        command: cdb.as_mut_ptr(),
        sense: sense.as_mut_ptr(),
        timeout: 2000,
        flags: 0,
        pack_id: 0,
        user: ptr::null_mut(),
        status: 0,
        masked_status: 0,
        message_status: 0,
        sense_written: 0,
        host_status: 0,
        driver_status: 0,
        residual: 0,
        duration: 0,
        info: 0,
    };
    // SAFETY: SG_IO references live bounded buffers. AtaCommand only generates
    // IDENTIFY, SMART READ DATA/THRESHOLDS and SMART RETURN STATUS commands.
    if unsafe { libc::ioctl(file.as_raw_fd(), 0x2285u32 as _, &mut io) } < 0 {
        return Err(format!("ATA 直通失败：{}", std::io::Error::last_os_error()));
    }
    if io.host_status != 0 {
        return Err("ATA 传输失败".into());
    }
    if command == AtaCommand::Status {
        if let Some(status) =
            raw::sense_status(&sense[..usize::from(io.sense_written).min(sense.len())])
        {
            return Ok((data, Some(status)));
        }
        return Err("设备未返回 ATA 健康状态寄存器".into());
    }
    if io.status != 0 || io.driver_status != 0 || io.residual != 0 || io.info & 1 != 0 {
        return Err("设备未允许 ATA 只读直通".into());
    }
    Ok((data, None))
}

fn ata(path: &str, sys: &Path) -> Device {
    let mut identity = Identity {
        model: text(sys.join("device/model")),
        serial: text(sys.join("device/serial")),
        firmware: text(sys.join("device/rev")),
        capacity: None,
    };
    let read = |identity: &mut Identity| -> Result<Device, String> {
        let file = File::open(path).map_err(|e| format!("无法打开 {path}：{e}"))?;
        if let Ok((bytes, _)) = ata_command(&file, AtaCommand::Identify)
            && let Some(value) = raw::ata_identity(&bytes)
        {
            *identity = value;
        }
        let (data, _) = ata_command(&file, AtaCommand::Data)?;
        let thresholds = ata_command(&file, AtaCommand::Thresholds)
            .ok()
            .map(|(d, _)| d);
        let status = ata_command(&file, AtaCommand::Status)
            .ok()
            .and_then(|(_, s)| s);
        raw::ata_report(
            path,
            identity.clone(),
            &data,
            thresholds.as_ref().map(|d| d.as_slice()),
            status,
        )
    };
    read(&mut identity).unwrap_or_else(|error| raw::failure(path, identity, "ATA/SATA", error))
}

pub(super) fn read_all(stop: &AtomicBool) -> State {
    let mut state = State::default();
    if let Ok(entries) = fs::read_dir("/sys/class/nvme") {
        for entry in entries.flatten() {
            if stop.load(Ordering::Relaxed) {
                return state;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name
                .strip_prefix("nvme")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            {
                state
                    .devices
                    .push(nvme(&format!("/dev/{name}"), &entry.path()));
            }
        }
    }
    match fs::read_dir("/sys/class/block") {
        Ok(entries) => {
            for entry in entries.flatten() {
                if stop.load(Ordering::Relaxed) {
                    return state;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if !entry.path().join("partition").exists()
                    && (name.starts_with("sd") || name.starts_with("hd"))
                {
                    state
                        .devices
                        .push(ata(&format!("/dev/{name}"), &entry.path()));
                }
            }
        }
        Err(error) => state.message = Some(format!("无法枚举物理磁盘：{error}")),
    }
    state.devices.sort_by(|a, b| a.path.cmp(&b.path));
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kernel_ioctl_layouts() {
        assert_eq!(std::mem::size_of::<NvmeAdmin>(), 72);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<SgIo>(), 88);
    }
}
