use super::{Device, manufacturer, text_id};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
};

fn command2(property: u32, count: u32) -> Vec<u8> {
    let mut command = vec![0x80, 0x01]; // TPM_ST_NO_SESSIONS
    for value in [22u32, 0x0000_017a, 6, property, count] {
        command.extend(value.to_be_bytes());
    }
    command
}

fn header(response: &[u8], tag: u16) -> Result<&[u8], String> {
    if response.len() < 10 {
        return Err("TPM 响应不足 10 字节".into());
    }
    let size = u32::from_be_bytes(response[2..6].try_into().unwrap()) as usize;
    if size != response.len() {
        return Err("TPM 响应长度不匹配".into());
    }
    let code = u32::from_be_bytes(response[6..10].try_into().unwrap());
    if code != 0 {
        return Err(format!("TPM GetCapability 返回错误 0x{code:08X}"));
    }
    if u16::from_be_bytes(response[..2].try_into().unwrap()) != tag {
        return Err("TPM 响应 tag 不匹配".into());
    }
    Ok(&response[10..])
}

fn properties(response: &[u8], start: u32, requested: u32) -> Result<BTreeMap<u32, u32>, String> {
    let body = header(response, 0x8001)?;
    if body.len() < 9 || body[0] > 1 || body[1..5] != 6u32.to_be_bytes() {
        return Err("TPM properties 响应格式无效".into());
    }
    let count = u32::from_be_bytes(body[5..9].try_into().unwrap());
    if count > requested || body.len() != 9 + count as usize * 8 {
        return Err("TPM 属性数量或长度无效".into());
    }
    let mut result = BTreeMap::new();
    for record in body[9..].as_chunks::<8>().0 {
        let key = u32::from_be_bytes(record[..4].try_into().unwrap());
        let value = u32::from_be_bytes(record[4..].try_into().unwrap());
        if key < start
            || key / 0x100 != start / 0x100
            || result
                .last_key_value()
                .is_some_and(|(previous, _)| *previous >= key)
        {
            return Err("TPM 属性编号或顺序无效".into());
        }
        result.insert(key, value);
    }
    Ok(result)
}

fn describe2(device: &mut Device, props: &BTreeMap<u32, u32>) {
    if let Some(value) = props.get(&0x100) {
        device.set("TPM 家族", text_id(&value.to_be_bytes()));
    }
    if let Some(value) = props.get(&0x101) {
        device.set("规范级别", value.to_string());
    }
    if let Some(value) = props.get(&0x102) {
        device.set("规范修订", format!("{}.{:02}", value / 100, value % 100));
    }
    if let Some(value) = props.get(&0x103) {
        device.set("规范年份", value.to_string());
    }
    if let Some(value) = props.get(&0x104) {
        device.set("规范年内日序", value.to_string());
    }
    if let Some(value) = props.get(&0x105) {
        device.set("厂商", manufacturer(*value));
    }
    let mut vendor = Vec::new();
    for property in 0x106..=0x109 {
        if let Some(value) = props.get(&property) {
            vendor.extend(value.to_be_bytes());
        } else {
            break;
        }
    }
    let description = text_id(&vendor);
    if !description.is_empty() {
        device.set("厂商描述", description);
    }
    if let Some(value) = props.get(&0x10a) {
        device.set("厂商设备类型", format!("0x{value:08X}"));
    }
    for (property, label) in [
        (0x10b, "固件版本 1（原始值）"),
        (0x10c, "固件版本 2（原始值）"),
    ] {
        if let Some(value) = props.get(&property) {
            device.set(label, format!("0x{value:08X}"));
        }
    }
    if let Some(value) = props.get(&0x200) {
        for (mask, label) in [
            (1, "所有者授权已设置"),
            (2, "背书授权已设置"),
            (4, "锁定授权已设置"),
            (1 << 8, "清除操作已禁用"),
            (1 << 9, "处于锁定状态"),
        ] {
            device.set(label, if value & mask != 0 { "是" } else { "否" });
        }
    }
    if let Some(value) = props.get(&0x201) {
        for (mask, label) in [
            (1, "平台层级启用"),
            (2, "存储层级启用"),
            (4, "背书层级启用"),
        ] {
            device.set(label, if value & mask != 0 { "是" } else { "否" });
        }
    }
}

fn command12() -> Vec<u8> {
    let mut command = vec![0, 0xc1]; // TPM_TAG_RQU_COMMAND
    for value in [18u32, 0x65, 0x1a, 0] {
        command.extend(value.to_be_bytes());
    }
    command
}

fn describe12(device: &mut Device, response: &[u8]) -> Result<(), String> {
    let body = header(response, 0x00c4)?;
    if body.len() < 4 {
        return Err("TPM 1.2 capability 缺少长度".into());
    }
    let size = u32::from_be_bytes(body[..4].try_into().unwrap()) as usize;
    let data = &body[4..];
    if size != data.len() || data.len() < 15 || data[..2] != [0, 0x30] {
        return Err("TPM 1.2 版本结构无效".into());
    }
    let vendor_size = u16::from_be_bytes(data[13..15].try_into().unwrap()) as usize;
    if data.len() != 15 + vendor_size {
        return Err("TPM 1.2 厂商信息长度无效".into());
    }
    device.set("TPM 版本", format!("{}.{}", data[2], data[3]));
    device.set("固件版本", format!("{}.{}", data[4], data[5]));
    device.set(
        "规范级别",
        u16::from_be_bytes(data[6..8].try_into().unwrap()).to_string(),
    );
    device.set("规范勘误", data[8].to_string());
    device.set(
        "厂商",
        manufacturer(u32::from_be_bytes(data[9..13].try_into().unwrap())),
    );
    Ok(())
}

pub(super) fn query(
    device: &mut Device,
    major: u32,
    stop: &AtomicBool,
    mut submit: impl FnMut(&[u8]) -> Result<Vec<u8>, String>,
) {
    if major == 2 {
        for (start, count, label) in [(0x100, 32, "版本信息"), (0x200, 2, "状态信息")] {
            if stop.load(Ordering::Relaxed) {
                device.notes.push("TPM 查询已取消".into());
                break;
            }
            match submit(&command2(start, count)).and_then(|bytes| properties(&bytes, start, count))
            {
                Ok(props) if !props.is_empty() => describe2(device, &props),
                Ok(_) => device.notes.push(format!("TPM {label}未返回属性")),
                Err(error) => device.notes.push(format!("TPM {label}未读取：{error}")),
            }
        }
    } else if major == 1 {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if let Err(error) = submit(&command12()).and_then(|bytes| describe12(device, &bytes)) {
            device.notes.push(format!("TPM 1.2 版本未读取：{error}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn response(props: &[(u32, u32)]) -> Vec<u8> {
        let mut bytes = vec![0x80, 1];
        bytes.extend((19 + props.len() as u32 * 8).to_be_bytes());
        bytes.extend([0; 4]);
        bytes.push(0);
        bytes.extend(6u32.to_be_bytes());
        bytes.extend((props.len() as u32).to_be_bytes());
        for (key, value) in props {
            bytes.extend(key.to_be_bytes());
            bytes.extend(value.to_be_bytes());
        }
        bytes
    }
    #[test]
    fn capabilities_are_read_only_and_decode_identity_and_unknowns() {
        let stop = AtomicBool::new(false);
        let mut device = Device::default();
        let mut calls = 0;
        query(&mut device, 2, &stop, |command| {
            assert_eq!(&command[..10], &[0x80, 1, 0, 0, 0, 22, 0, 0, 1, 0x7a]);
            assert_eq!(&command[10..14], &6u32.to_be_bytes());
            calls += 1;
            Ok(if calls == 1 {
                response(&[
                    (0x100, u32::from_be_bytes(*b"2.0\0")),
                    (0x102, 164),
                    (0x105, u32::from_be_bytes(*b"IFX\0")),
                    (0x106, u32::from_be_bytes(*b"SLB ")),
                    (0x107, u32::from_be_bytes(*b"9670")),
                    (0x10b, 0x0007003e),
                ])
            } else {
                response(&[(0x200, 1 | 1 << 9), (0x201, 6)])
            })
        });
        assert_eq!(calls, 2);
        assert_eq!(device.get("厂商描述"), Some("SLB 9670"));
        assert_eq!(device.get("规范修订"), Some("1.64"));
        assert_eq!(device.get("处于锁定状态"), Some("是"));
        assert_eq!(device.get("固件版本 2（原始值）"), None);
        assert_eq!(device.get("平台层级启用"), Some("否"));
    }
    #[test]
    fn rejects_truncated_error_wrong_capability_and_duplicate_responses() {
        let good = response(&[(0x105, 0x49465800)]);
        for end in 0..good.len() {
            assert!(properties(&good[..end], 0x100, 32).is_err());
        }
        let mut bad = good.clone();
        bad[9] = 1;
        assert!(
            properties(&bad, 0x100, 32)
                .unwrap_err()
                .contains("0x00000001")
        );
        let mut bad = good;
        bad[14] = 5;
        assert!(properties(&bad, 0x100, 32).is_err());
        assert!(properties(&response(&[(0x105, 0), (0x105, 0)]), 0x100, 32).is_err());
        assert!(properties(&response(&[(0x200, 0)]), 0x100, 32).is_err());
    }
    #[test]
    fn tpm12_version_and_cancellation_do_not_send_modifying_commands() {
        assert_eq!(
            command12(),
            [
                0, 0xc1, 0, 0, 0, 18, 0, 0, 0, 0x65, 0, 0, 0, 0x1a, 0, 0, 0, 0
            ]
        );
        let mut response = vec![
            0, 0xc4, 0, 0, 0, 29, 0, 0, 0, 0, 0, 0, 0, 15, 0, 0x30, 1, 2, 5, 62, 0, 2, 3,
        ];
        response.extend(b"IFX\0");
        response.extend([0, 0]);
        let mut device = Device::default();
        describe12(&mut device, &response).unwrap();
        assert_eq!(device.get("固件版本"), Some("5.62"));
        query(&mut device, 2, &AtomicBool::new(true), |_| {
            panic!("cancelled query must not send")
        });
    }
}
