use super::{Device, Report, apply_firmware, protocol, smbios};
use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::Foundation::{
    TBS_E_ACCESS_DENIED, TBS_E_SERVICE_NOT_RUNNING, TBS_E_TPM_NOT_FOUND,
};
use windows_sys::Win32::System::{
    SystemInformation::{GetSystemFirmwareTable, RSMB},
    TpmBaseServices::*,
};

fn error(operation: &str, code: u32) -> String {
    let reason = match code {
        value if value == TBS_E_ACCESS_DENIED as u32 => "访问权限不足",
        value if value == TBS_E_SERVICE_NOT_RUNNING as u32 => "TPM Base Services 服务未运行",
        value if value == TBS_E_TPM_NOT_FOUND as u32 => "未检测到可用 TPM",
        _ => "系统返回错误",
    };
    format!("{operation}：{reason}（TBS 0x{code:08X}）")
}

pub(super) fn read(stop: &AtomicBool) -> Result<Report, String> {
    if stop.load(Ordering::Relaxed) {
        return Err("TPM 查询已取消".into());
    }
    let mut info = TPM_DEVICE_INFO {
        structVersion: 1,
        ..TPM_DEVICE_INFO::default()
    };
    // SAFETY: correctly sized writable TPM_DEVICE_INFO buffer.
    let result = unsafe {
        Tbsi_GetDeviceInfo(
            size_of::<TPM_DEVICE_INFO>() as u32,
            (&mut info as *mut TPM_DEVICE_INFO).cast(),
        )
    };
    if result != TBS_SUCCESS {
        let entries = firmware_table()
            .map(|table| smbios(&table))
            .unwrap_or_default();
        let devices = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let mut device = Device {
                    name: format!("TPM {} · 仅 SMBIOS 固件记录", index + 1),
                    ..Device::default()
                };
                apply_firmware(&mut device, std::slice::from_ref(entry));
                device
            })
            .collect();
        return Ok(Report {
            devices,
            notes: vec![error("TPM 设备信息读取", result)],
        });
    }
    let major = match info.tpmVersion {
        TPM_VERSION_12 => 1,
        TPM_VERSION_20 => 2,
        _ => 0,
    };
    let mut device = Device {
        name: "系统 TPM".into(),
        ..Device::default()
    };
    device.set(
        "TPM 版本",
        match major {
            1 => "1.2",
            2 => "2.0",
            _ => "未知",
        },
    );
    device.set(
        "接口类型",
        match info.tpmInterfaceType {
            TPM_IFTYPE_1 => "TIS",
            TPM_IFTYPE_TRUSTZONE => "TrustZone",
            TPM_IFTYPE_HW => "硬件接口",
            TPM_IFTYPE_EMULATOR => "模拟器",
            TPM_IFTYPE_SPB => "SPB",
            _ => "未知",
        },
    );
    device.set("实现修订（TBS）", info.tpmImpRevision.to_string());
    if major != 0 && !stop.load(Ordering::Relaxed) {
        let params = TBS_CONTEXT_PARAMS2 {
            version: TBS_CONTEXT_VERSION_TWO,
            Anonymous: TBS_CONTEXT_PARAMS2_0 {
                asUINT32: if major == 2 { 1 << 2 } else { 1 << 1 },
            },
        };
        let mut handle: *mut c_void = ptr::null_mut();
        // SAFETY: TBS_CONTEXT_PARAMS2 starts with the version field; the flags select
        // only the detected TPM version, without requesting raw/passthrough mode.
        let result = unsafe {
            Tbsi_Context_Create((&params as *const TBS_CONTEXT_PARAMS2).cast(), &mut handle)
        };
        if result == TBS_SUCCESS && !handle.is_null() {
            struct Context(*mut c_void);
            impl Drop for Context {
                fn drop(&mut self) {
                    unsafe {
                        Tbsip_Context_Close(self.0);
                    }
                }
            }
            let context = Context(handle);
            protocol::query(&mut device, major, stop, |command| {
                let mut bytes = vec![0u8; 4096];
                let mut size = bytes.len() as u32;
                // SAFETY: input/output pointers reference live buffers of the supplied sizes;
                // only this module's GetCapability command builder reaches this transport.
                let result = unsafe {
                    Tbsip_Submit_Command(
                        context.0,
                        TBS_COMMAND_LOCALITY_ZERO,
                        TBS_COMMAND_PRIORITY_NORMAL,
                        command.as_ptr(),
                        command.len() as u32,
                        bytes.as_mut_ptr(),
                        &mut size,
                    )
                };
                if result != TBS_SUCCESS {
                    return Err(error("TPM GetCapability", result));
                }
                if size as usize > bytes.len() {
                    return Err("TBS 返回的长度超出缓冲区".into());
                }
                bytes.truncate(size as usize);
                Ok(bytes)
            });
        } else {
            device.notes.push(error("TPM 查询上下文创建", result));
        }
    }
    if let Some(table) = firmware_table() {
        apply_firmware(&mut device, &smbios(&table));
    }
    Ok(Report {
        devices: vec![device],
        notes: Vec::new(),
    })
}

fn firmware_table() -> Option<Vec<u8>> {
    // SAFETY: first call determines size; subsequent call writes only to the allocated buffer.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, ptr::null_mut(), 0) };
    if !(8..=16 * 1024 * 1024).contains(&size) {
        return None;
    }
    let mut bytes = vec![0u8; size as usize];
    let written = unsafe { GetSystemFirmwareTable(RSMB, 0, bytes.as_mut_ptr(), size) };
    if !(8..=size).contains(&written) {
        return None;
    }
    let length = u32::from_le_bytes(bytes[4..8].try_into().ok()?) as usize;
    if length > written as usize - 8 {
        return None;
    }
    Some(bytes[8..8 + length].to_vec())
}
