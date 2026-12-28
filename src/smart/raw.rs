use super::{Attribute, Device, Health};
use serde_json::json;

#[derive(Clone, Default)]
pub(super) struct Identity {
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub capacity: Option<u64>,
}

pub(super) fn ata_identity(data: &[u8]) -> Option<Identity> {
    if data.len() != 512 || data.iter().all(|b| *b == 0) {
        return None;
    }
    if data[510] == 0xa5 && data.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) != 0 {
        return None;
    }
    let word = |n: usize| u16::from_le_bytes([data[n * 2], data[n * 2 + 1]]);
    let string = |start: usize, words: usize| {
        let bytes: Vec<_> = data[start * 2..(start + words) * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|w| [w[1], w[0]])
            .collect();
        String::from_utf8_lossy(&bytes)
            .trim_matches(|c: char| c.is_whitespace() || c == '\0')
            .to_owned()
    };
    let sectors = if word(83) & 0xc400 == 0x4400 {
        u64::from_le_bytes(data[200..208].try_into().ok()?)
    } else {
        u64::from(u32::from_le_bytes(data[120..124].try_into().ok()?))
    };
    let sector_bytes = if word(106) & 0xd000 == 0x5000 {
        u64::from(u32::from_le_bytes(data[234..238].try_into().ok()?)) * 2
    } else {
        512
    };
    Some(Identity {
        model: string(27, 20),
        serial: string(10, 10),
        firmware: string(23, 4),
        capacity: sectors.checked_mul(sector_bytes).filter(|v| *v > 0),
    })
}

#[cfg(any(target_os = "linux", target_os = "windows", test))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AtaCommand {
    Identify,
    Data,
    Thresholds,
    Status,
}
#[cfg(any(target_os = "linux", target_os = "windows", test))]
impl AtaCommand {
    pub fn data_in(self) -> bool {
        self != Self::Status
    }
    pub fn registers(self) -> [u8; 8] {
        match self {
            Self::Identify => [0, 1, 0, 0, 0, 0x40, 0xec, 0],
            Self::Data => [0xd0, 1, 0, 0x4f, 0xc2, 0x40, 0xb0, 0],
            Self::Thresholds => [0xd1, 1, 0, 0x4f, 0xc2, 0x40, 0xb0, 0],
            Self::Status => [0xda, 0, 0, 0x4f, 0xc2, 0x40, 0xb0, 0],
        }
    }
    pub fn cdb(self) -> [u8; 16] {
        let r = self.registers();
        let mut cdb = [0u8; 16];
        cdb[0] = 0x85;
        cdb[1] = if self.data_in() { 4 << 1 } else { 3 << 1 };
        cdb[2] = if self.data_in() { 0x0e } else { 0x20 };
        cdb[4] = r[0];
        cdb[6] = r[1];
        cdb[8] = r[2];
        cdb[10] = r[3];
        cdb[12] = r[4];
        cdb[13] = r[5];
        cdb[14] = r[6];
        cdb
    }
}

#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(super) fn ata_status(mid: u8, high: u8) -> Option<bool> {
    match (mid, high) {
        (0x4f, 0xc2) => Some(true),
        (0xf4, 0x2c) => Some(false),
        _ => None,
    }
}

#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(super) fn sense_status(sense: &[u8]) -> Option<bool> {
    if sense.len() < 8 || !matches!(sense[0] & 0x7f, 0x72 | 0x73) || sense[1] & 15 > 1 {
        return None;
    }
    let end = (8 + usize::from(sense[7])).min(sense.len());
    let mut pos = 8;
    while pos + 2 <= end {
        let length = usize::from(sense[pos + 1]) + 2;
        if pos + length > end {
            return None;
        }
        if sense[pos] == 9 && length >= 14 && sense[pos + 13] & 0x21 == 0 {
            return ata_status(sense[pos + 9], sense[pos + 11]);
        }
        pos += length;
    }
    None
}

pub(super) fn ata_report(
    path: &str,
    identity: Identity,
    data: &[u8],
    thresholds: Option<&[u8]>,
    status: Option<bool>,
) -> Result<Device, String> {
    let attributes = ata_attributes(data, thresholds)?;
    let mut health = match status {
        Some(true) => Health::Passed,
        Some(false) => Health::Failed,
        None => Health::Unknown,
    };
    let mut values = Vec::new();
    if let Some(capacity) = identity.capacity {
        values.push(("容量".into(), super::data_size(capacity as u128, 1)));
    }
    if !identity.firmware.is_empty() {
        values.push(("固件".into(), identity.firmware));
    }
    for attribute in &attributes {
        if attribute.failed {
            health = Health::Failed;
        }
        if matches!(attribute.id, 5 | 187 | 197 | 198 | 199)
            && attribute.raw.parse::<u64>().is_ok_and(|n| n > 0)
            && health != Health::Failed
        {
            health = Health::Warning;
        }
        if matches!(attribute.id, 190 | 194)
            && !values.iter().any(|(k, _)| k == "温度")
            && let Ok(raw) = attribute.raw.parse::<u64>()
            && (1..=125).contains(&(raw & 255))
        {
            values.push(("温度".into(), format!("{} °C", raw & 255)));
        }
        if attribute.id == 9 {
            values.push(("通电计数（原始）".into(), attribute.raw.clone()));
        }
        if attribute.id == 12 {
            values.push(("通电次数".into(), attribute.raw.clone()));
        }
    }
    Ok(Device {
        path: path.into(),
        model: identity.model,
        serial: identity.serial,
        protocol: "ATA/SATA".into(),
        health,
        values,
        attributes,
        error: None,
    })
}

pub(super) fn failure(path: &str, identity: Identity, protocol: &str, error: String) -> Device {
    Device {
        path: path.into(),
        model: identity.model,
        serial: identity.serial,
        protocol: protocol.into(),
        health: Health::Unknown,
        values: Vec::new(),
        attributes: Vec::new(),
        error: Some(error),
    }
}

// NVMe SMART / Health Information log page (02h), NVM Express base specification.
pub(super) fn nvme_health(
    path: &str,
    model: &str,
    serial: &str,
    firmware: &str,
    log: &[u8],
) -> Result<Device, String> {
    if log.len() != 512 {
        return Err("NVMe 健康日志长度错误".into());
    }
    let counter = |offset| u128::from_le_bytes(log[offset..offset + 16].try_into().unwrap());
    let minutes = |offset| u32::from_le_bytes(log[offset..offset + 4].try_into().unwrap());
    let kelvin = u16::from_le_bytes([log[1], log[2]]);
    let temperature =
        (kelvin != 0 && kelvin != u16::MAX).then(|| (f64::from(kelvin) * 100.0 - 27315.0) / 100.0);
    let report = json!({
        "model_name": model, "serial_number": serial, "firmware_version": firmware,
        "smart_status": {"passed": log[0] == 0},
        "nvme_smart_health_information_log": {
            "critical_warning": log[0], "temperature": temperature,
            "available_spare": log[3], "available_spare_threshold": log[4], "percentage_used": log[5],
            "data_units_read": counter(32), "data_units_written": counter(48),
            "host_reads": counter(64), "host_writes": counter(80),
            "controller_busy_time": counter(96), "power_cycles": counter(112),
            "power_on_hours": counter(128), "unsafe_shutdowns": counter(144),
            "media_errors": counter(160), "num_err_log_entries": counter(176),
            "warning_temp_time": minutes(192), "critical_comp_time": minutes(196)
        }
    });
    Ok(super::parse_device(path, "NVMe", &report, 0))
}

pub(super) fn ata_attributes(
    data: &[u8],
    thresholds: Option<&[u8]>,
) -> Result<Vec<Attribute>, String> {
    let valid = |bytes: &[u8]| {
        bytes.len() == 512
            && bytes.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) == 0
            && u16::from_le_bytes([bytes[0], bytes[1]]) != 0
    };
    if !valid(data) {
        return Err("ATA SMART 属性数据长度或校验和错误".into());
    }
    let thresholds = thresholds.filter(|bytes| valid(bytes));
    let mut result = Vec::new();
    for entry in data[2..362].as_chunks::<12>().0 {
        let id = entry[0];
        if id == 0 {
            continue;
        }
        let threshold = thresholds.and_then(|bytes| {
            bytes[2..362]
                .as_chunks::<12>()
                .0
                .iter()
                .find(|t| t[0] == id)
                .map(|t| t[1])
        });
        let mut raw = [0u8; 8];
        raw[..6].copy_from_slice(&entry[5..11]);
        let name = match id {
            1 => "Raw_Read_Error_Rate",
            3 => "Spin_Up_Time",
            4 => "Start_Stop_Count",
            5 => "Reallocated_Sector_Ct",
            7 => "Seek_Error_Rate",
            9 => "Power_On_Hours",
            10 => "Spin_Retry_Count",
            12 => "Power_Cycle_Count",
            187 => "Reported_Uncorrect",
            188 => "Command_Timeout",
            190 => "Airflow_Temperature_Cel",
            194 => "Temperature_Celsius",
            196 => "Reallocated_Event_Count",
            197 => "Current_Pending_Sector",
            198 => "Offline_Uncorrectable",
            199 => "UDMA_CRC_Error_Count",
            _ => "Vendor_Attribute",
        };
        result.push(Attribute {
            id: u64::from(id),
            name: name.into(),
            value: entry[3].to_string(),
            worst: entry[4].to_string(),
            threshold: threshold
                .map(|v| v.to_string())
                .unwrap_or_else(|| "—".into()),
            raw: u64::from_le_bytes(raw).to_string(),
            failed: threshold.is_some_and(|limit| limit > 0 && entry[3] <= limit),
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identify_decodes_word_swapped_strings_and_4k_capacity() {
        let mut bytes = [0u8; 512];
        for (word, text) in [(10, "SERIAL  "), (23, "FW123456"), (27, "SSD MODEL ")] {
            for (i, pair) in text.as_bytes().as_chunks::<2>().0.iter().enumerate() {
                bytes[(word + i) * 2..(word + i) * 2 + 2].copy_from_slice(&[pair[1], pair[0]]);
            }
        }
        bytes[166..168].copy_from_slice(&0x4400u16.to_le_bytes());
        bytes[200..208].copy_from_slice(&1_000_000u64.to_le_bytes());
        bytes[212..214].copy_from_slice(&0x5000u16.to_le_bytes());
        bytes[234..238].copy_from_slice(&2048u32.to_le_bytes());
        let identity = ata_identity(&bytes).unwrap();
        assert_eq!(identity.model, "SSD MODEL");
        assert_eq!(identity.serial, "SERIAL");
        assert_eq!(identity.firmware, "FW123456");
        assert_eq!(identity.capacity, Some(4_096_000_000));
        assert!(ata_identity(&bytes[..511]).is_none());
        bytes[510] = 0xa5;
        bytes[511] = 0u8.wrapping_sub(bytes.iter().fold(0u8, |s, b| s.wrapping_add(*b)));
        assert!(ata_identity(&bytes).is_some());
        bytes[100] ^= 1;
        assert!(ata_identity(&bytes).is_none());
    }

    #[test]
    fn ata_transport_only_emits_read_only_commands_and_checks_status_sense() {
        for (command, opcode, feature) in [
            (AtaCommand::Identify, 0xec, 0),
            (AtaCommand::Data, 0xb0, 0xd0),
            (AtaCommand::Thresholds, 0xb0, 0xd1),
            (AtaCommand::Status, 0xb0, 0xda),
        ] {
            let cdb = command.cdb();
            assert_eq!(cdb[0], 0x85);
            assert_eq!(cdb[14], opcode);
            assert_eq!(cdb[4], feature);
            assert_eq!(cdb[2], if command.data_in() { 0x0e } else { 0x20 });
        }
        let mut sense = [0u8; 22];
        sense[0] = 0x72;
        sense[1] = 1;
        sense[7] = 14;
        sense[8] = 9;
        sense[9] = 12;
        sense[17] = 0x4f;
        sense[19] = 0xc2;
        sense[21] = 0x50;
        assert_eq!(sense_status(&sense), Some(true));
        sense[17] = 0xf4;
        sense[19] = 0x2c;
        assert_eq!(sense_status(&sense), Some(false));
        assert_eq!(sense_status(&sense[..21]), None);
        sense[21] |= 1;
        assert_eq!(sense_status(&sense), None);
    }

    #[test]
    fn missing_ata_status_is_unknown_and_threshold_failure_is_preserved() {
        let mut data = [0u8; 512];
        data[0] = 1;
        data[2] = 9;
        data[5] = 100;
        data[6] = 100;
        data[7] = 10;
        data[511] = 0u8.wrapping_sub(data.iter().fold(0u8, |s, b| s.wrapping_add(*b)));
        let report = ata_report("test", Identity::default(), &data, None, None).unwrap();
        assert_eq!(report.health, Health::Unknown);
        assert!(
            report
                .values
                .contains(&("通电计数（原始）".into(), "10".into()))
        );
        assert_eq!(
            ata_report("test", Identity::default(), &data, None, Some(true))
                .unwrap()
                .health,
            Health::Passed
        );
        let mut thresholds = [0u8; 512];
        thresholds[0] = 1;
        thresholds[2] = 9;
        thresholds[3] = 100;
        thresholds[511] = 0u8.wrapping_sub(thresholds.iter().fold(0u8, |s, b| s.wrapping_add(*b)));
        assert_eq!(
            ata_report(
                "test",
                Identity::default(),
                &data,
                Some(&thresholds),
                Some(true)
            )
            .unwrap()
            .health,
            Health::Failed
        );
    }

    #[test]
    fn ata_attributes_validate_checksum_thresholds_and_vendor_units() {
        fn checksum(data: &mut [u8; 512]) {
            data[511] = 0;
            data[511] = 0u8.wrapping_sub(data.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)));
        }
        let mut data = [0u8; 512];
        let mut limits = [0u8; 512];
        data[0] = 1;
        limits[0] = 1;
        data[2] = 5;
        data[5] = 10;
        data[6] = 9;
        data[7] = 3;
        limits[2] = 5;
        limits[3] = 10;
        data[14] = 241;
        data[17] = 100;
        data[18] = 100;
        data[19] = 10;
        checksum(&mut data);
        checksum(&mut limits);
        let parsed = ata_attributes(&data, Some(&limits)).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].raw, "3");
        assert!(parsed[0].failed);
        assert_eq!(parsed[1].name, "Vendor_Attribute");
        assert_eq!(parsed[1].raw, "10");
        assert_eq!(ata_attributes(&data, None).unwrap()[0].threshold, "—");
        assert!(!ata_attributes(&data, None).unwrap()[0].failed);
        data[20] ^= 1;
        assert!(ata_attributes(&data, Some(&limits)).is_err());
        assert!(ata_attributes(&data[..511], None).is_err());
    }
    #[test]
    fn nvme_health_log_units_large_counters_and_errors() {
        let mut data = [0u8; 512];
        data[1..3].copy_from_slice(&300u16.to_le_bytes());
        data[3] = 100;
        data[4] = 10;
        data[32..48].copy_from_slice(&u128::MAX.to_le_bytes());
        data[48..64].copy_from_slice(&2u128.to_le_bytes());
        data[128..144].copy_from_slice(&500u128.to_le_bytes());
        let report = nvme_health("/dev/nvme0", "Model", "Serial", "FW", &data).unwrap();
        assert_eq!(report.health, Health::Passed);
        assert!(
            report
                .values
                .iter()
                .any(|(name, value)| name == "累计写入" && value == "1.02 MB")
        );
        assert!(
            report
                .values
                .iter()
                .any(|(name, value)| name == "通电时间" && value == "500 小时")
        );
        assert!(
            report
                .values
                .iter()
                .any(|(name, value)| name == "累计读取" && value.ends_with("TB"))
        );
        data[0] = 1;
        assert_eq!(
            nvme_health("test", "", "", "", &data).unwrap().health,
            Health::Failed
        );
        assert!(nvme_health("test", "", "", "", &data[..511]).is_err());
        data[0] = 0;
        data[5] = 100;
        assert_eq!(
            nvme_health("test", "", "", "", &data).unwrap().health,
            Health::Warning
        );
    }
}
