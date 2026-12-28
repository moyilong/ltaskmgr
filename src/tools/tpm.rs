//! Read-only TPM discovery and GetCapability queries. No provisioning commands.
#[cfg(any(target_os = "linux", test))]
#[path = "tpm/linux.rs"]
mod linux;
#[cfg(any(target_os = "linux", windows, test))]
#[path = "tpm/protocol.rs"]
mod protocol;
#[cfg(windows)]
#[path = "tpm/windows.rs"]
mod windows;

use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug, Default)]
pub struct Device {
    pub name: String,
    pub fields: Vec<(String, String)>,
    pub notes: Vec<String>,
}
impl Device {
    #[cfg(any(target_os = "linux", windows, test))]
    fn set(&mut self, label: &str, value: impl Into<String>) {
        let value = value.into();
        if let Some((_, old)) = self.fields.iter_mut().find(|(key, _)| key == label) {
            *old = value;
        } else {
            self.fields.push((label.into(), value));
        }
    }
    #[cfg(any(target_os = "linux", windows, test))]
    fn get(&self, label: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(key, _)| key == label)
            .map(|(_, value)| value.as_str())
    }
}
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub devices: Vec<Device>,
    pub notes: Vec<String>,
}

pub fn read(stop: &AtomicBool) -> Result<Report, String> {
    #[cfg(windows)]
    {
        windows::read(stop)
    }
    #[cfg(target_os = "linux")]
    {
        linux::read(stop)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = stop;
        Ok(Report {
            devices: Vec::new(),
            notes: vec![if cfg!(target_os = "macos") {
                "macOS 未提供标准 TPM 查询接口；Secure Enclave 不属于 TPM".into()
            } else {
                "当前平台未实现 TPM 查询接口".into()
            }],
        })
    }
}

#[cfg(any(target_os = "linux", windows, test))]
fn text_id(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take_while(|b| **b != 0)
        .map(|b| {
            if b.is_ascii_graphic() || *b == b' ' {
                char::from(*b)
            } else {
                '.'
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(any(target_os = "linux", windows, test))]
fn manufacturer(id: u32) -> String {
    let code = text_id(&id.to_be_bytes());
    let name = match code.as_str() {
        "AMD" => "AMD",
        "INTC" => "Intel",
        "IFX" => "Infineon",
        "NTC" => "Nuvoton",
        "STM" => "STMicroelectronics",
        "MSFT" => "Microsoft",
        "IBM" => "IBM",
        "GOOG" => "Google",
        _ => {
            return format!(
                "{} (0x{id:08X})",
                if code.is_empty() {
                    "未知厂商"
                } else {
                    &code
                }
            );
        }
    };
    format!("{name} / {code} (0x{id:08X})")
}

#[cfg(any(target_os = "linux", windows, test))]
#[derive(Debug)]
struct FirmwareDevice {
    vendor: [u8; 4],
    description: String,
    version: String,
    firmware: [u32; 2],
}

#[cfg(any(target_os = "linux", windows, test))]
fn smbios(table: &[u8]) -> Vec<FirmwareDevice> {
    let mut result = Vec::new();
    let mut offset = 0;
    while let Some(header) = table.get(offset..offset + 4) {
        let length = usize::from(header[1]);
        if length < 4 {
            break;
        }
        let Some(body) = table.get(offset..offset + length) else {
            break;
        };
        let tail = &table[offset + length..];
        let Some(end) = tail.windows(2).position(|v| v == [0, 0]) else {
            break;
        };
        if header[0] == 43 && body.len() >= 19 {
            let index = usize::from(body[18]);
            let description = if index > 0 {
                tail[..end]
                    .split(|b| *b == 0)
                    .nth(index - 1)
                    .map(|v| String::from_utf8_lossy(v).trim().to_owned())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            result.push(FirmwareDevice {
                vendor: body[4..8].try_into().unwrap(),
                description,
                version: format!("{}.{}", body[8], body[9]),
                firmware: [
                    u32::from_le_bytes(body[10..14].try_into().unwrap()),
                    u32::from_le_bytes(body[14..18].try_into().unwrap()),
                ],
            });
        }
        if header[0] == 127 {
            break;
        }
        offset += length + end + 2;
    }
    result
}

#[cfg(any(target_os = "linux", windows, test))]
fn apply_firmware(device: &mut Device, entries: &[FirmwareDevice]) {
    if entries.len() != 1 {
        return;
    }
    let entry = &entries[0];
    if let Some(live_vendor) = device.get("厂商") {
        let id = format!("0x{:08X}", u32::from_be_bytes(entry.vendor));
        if !live_vendor.contains(&id) {
            return;
        }
    }
    // Keep the firmware-table provenance explicit; do not invent a marketing model.
    if !entry.description.is_empty() {
        device.set("型号描述（SMBIOS）", &entry.description);
    }
    device.set("厂商标识（SMBIOS）", text_id(&entry.vendor));
    device.set("TPM 版本（SMBIOS）", &entry.version);
    for (index, version) in entry.firmware.iter().enumerate() {
        device.set(
            &format!("固件版本 {}（SMBIOS 原始值）", index + 1),
            format!("0x{version:08X}"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smbios_tpm_model_is_bounded_and_keeps_provenance() {
        let mut data = vec![43, 31, 0, 0];
        data.extend(b"IFX\0");
        data.extend([2, 0]);
        data.extend([0; 8]);
        data.push(1);
        data.extend([0; 12]);
        data.extend(b"SLB 9670\0\0");
        for end in 0..data.len() {
            assert!(smbios(&data[..end]).is_empty());
        }
        let parsed = smbios(&data);
        assert_eq!(parsed[0].description, "SLB 9670");
        let mut device = Device::default();
        apply_firmware(&mut device, &parsed);
        assert_eq!(device.get("型号描述（SMBIOS）"), Some("SLB 9670"));
        assert_eq!(device.get("TPM 版本（SMBIOS）"), Some("2.0"));
        let mut other = Device::default();
        other.set("厂商", manufacturer(u32::from_be_bytes(*b"AMD\0")));
        apply_firmware(&mut other, &parsed);
        assert_eq!(other.get("型号描述（SMBIOS）"), None);
        assert!(manufacturer(u32::from_be_bytes(*b"IFX\0")).contains("Infineon"));
        assert!(manufacturer(u32::from_be_bytes(*b"ABCD")).contains("ABCD"));
    }
}
