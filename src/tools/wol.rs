use super::{line, wrapped_rows};
use crate::{
    terminal::Key,
    ui::{Line, Style, fit},
};
use std::{
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    time::Duration,
};

#[derive(Debug, Clone)]
pub struct Request {
    mac: [u8; 6],
    destination: SocketAddrV4,
    source: Ipv4Addr,
}

fn parse_mac(input: &str) -> Result<[u8; 6], String> {
    let input = input.trim();
    let compact = if input.contains(':') || input.contains('-') {
        let separator = if input.contains(':') { ':' } else { '-' };
        let groups: Vec<_> = input.split(separator).collect();
        if groups.len() != 6 || groups.iter().any(|g| g.len() != 2) {
            return Err(
                "MAC 格式应为 AA:BB:CC:DD:EE:FF、AA-BB-CC-DD-EE-FF 或 12 位十六进制".into(),
            );
        }
        groups.concat()
    } else {
        input.into()
    };
    if compact.len() != 12 || !compact.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("MAC 必须包含 12 位十六进制数字".into());
    }
    let mut mac = [0; 6];
    for (index, byte) in mac.iter_mut().enumerate() {
        *byte =
            u8::from_str_radix(&compact[index * 2..index * 2 + 2], 16).map_err(|_| "MAC 无效")?;
    }
    if mac == [0; 6] || mac[0] & 1 != 0 {
        return Err("请填写目标设备的单播 MAC，不能使用全零、广播或组播 MAC".into());
    }
    Ok(mac)
}

impl Request {
    fn parse(fields: &[String; 4]) -> Result<Self, String> {
        let mac = parse_mac(&fields[0])?;
        let destination = fields[1]
            .trim()
            .parse::<Ipv4Addr>()
            .map_err(|_| "目标地址必须是 IPv4，例如 192.168.1.255")?;
        if destination.is_unspecified() || destination.is_multicast() {
            return Err("目标地址不能是 0.0.0.0 或组播地址".into());
        }
        let port = fields[2]
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("UDP 端口范围为 1–65535")?;
        let source = if fields[3].trim().is_empty() {
            Ipv4Addr::UNSPECIFIED
        } else {
            fields[3]
                .trim()
                .parse::<Ipv4Addr>()
                .map_err(|_| "本机地址必须是 IPv4；0.0.0.0 表示自动选择")?
        };
        if source.is_multicast() || source.is_broadcast() {
            return Err("本机地址应填写网卡 IPv4，不能是组播或广播地址".into());
        }
        Ok(Self {
            mac,
            destination: SocketAddrV4::new(destination, port),
            source,
        })
    }
}

fn packet(mac: &[u8; 6]) -> [u8; 102] {
    let mut bytes = [0xff; 102];
    for copy in bytes[6..].as_chunks_mut::<6>().0 {
        copy.copy_from_slice(mac);
    }
    bytes
}

pub fn send(request: &Request) -> Result<String, String> {
    let socket = UdpSocket::bind((request.source, 0))
        .map_err(|e| format!("无法绑定本机地址 {}：{e}", request.source))?;
    socket
        .set_broadcast(true)
        .map_err(|e| format!("无法启用 UDP 广播：{e}"))?;
    socket
        .set_write_timeout(Some(Duration::from_secs(1)))
        .map_err(|e| e.to_string())?;
    let bytes = packet(&request.mac);
    let sent = socket
        .send_to(&bytes, request.destination)
        .map_err(|e| format!("WOL 发送失败：{e}"))?;
    if sent != bytes.len() {
        return Err(format!("WOL 数据包未完整发送：{sent}/{} 字节", bytes.len()));
    }
    let mac = request
        .mac
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    Ok(format!(
        "已发送 {sent} 字节 → {}，MAC {mac}；未确认目标开机",
        request.destination
    ))
}

pub enum Input {
    Handled,
    Back,
    Send(Request),
    Unhandled,
}
pub struct Form {
    fields: [String; 4],
    selected: usize,
    editing: Option<String>,
    result: Option<Result<String, String>>,
}
impl Form {
    pub fn new() -> Self {
        Self {
            fields: [
                String::new(),
                "255.255.255.255".into(),
                "9".into(),
                "0.0.0.0".into(),
            ],
            selected: 0,
            editing: None,
            result: None,
        }
    }
    pub fn finish(&mut self, result: Result<String, String>) {
        self.result = Some(result);
    }
    pub fn input(&mut self, key: Key, busy: bool) -> Input {
        if let Some(draft) = &mut self.editing {
            match key {
                Key::Escape => self.editing = None,
                Key::Enter => {
                    self.fields[self.selected] = draft.trim().into();
                    self.editing = None;
                    self.result = None;
                }
                Key::Backspace => {
                    draft.pop();
                }
                Key::Char(c) if c.is_ascii() && !c.is_control() && draft.len() < 64 => {
                    draft.push(c)
                }
                _ => {}
            }
            return Input::Handled;
        }
        match key {
            Key::Escape => return Input::Back,
            Key::Up => self.selected = self.selected.saturating_sub(1),
            Key::Down => self.selected = (self.selected + 1).min(3),
            Key::Enter | Key::Char('e') => {
                if !busy {
                    self.editing = Some(self.fields[self.selected].clone());
                }
            }
            Key::Char('s' | 'S') => {
                if busy {
                    self.finish(Err("任务正在进行，请稍候再发送".into()));
                } else {
                    match Request::parse(&self.fields) {
                        Ok(request) => {
                            self.result = None;
                            return Input::Send(request);
                        }
                        Err(error) => self.finish(Err(error)),
                    }
                }
            }
            // Refresh has no send side effect.
            Key::Char('r' | 'R') => {}
            _ => return Input::Unhandled,
        }
        Input::Handled
    }
    pub fn footer(&self) -> &'static str {
        if self.editing.is_some() {
            "输入字段 Enter保存 Esc取消"
        } else {
            "↑↓选择 Enter/e编辑 s发送 PgUp/PgDn滚动 Esc返回 | q退出"
        }
    }
    pub fn rows(&self, width: usize) -> Vec<Line> {
        let mut rows = vec![line("WOL 网络唤醒", Style::Header)];
        for (index, label) in ["目标 MAC", "目标 IPv4", "UDP 端口", "本机 IPv4"]
            .iter()
            .enumerate()
        {
            let value = if index == self.selected {
                self.editing.as_ref().unwrap_or(&self.fields[index])
            } else {
                &self.fields[index]
            };
            let text = format!(
                "{} {}  {}{}",
                if index == self.selected { "›" } else { " " },
                fit(label, 12),
                if value.is_empty() {
                    "（未填写）"
                } else {
                    value
                },
                if index == self.selected && self.editing.is_some() {
                    "▏"
                } else {
                    ""
                }
            );
            wrapped_rows(
                &text,
                width,
                if index == self.selected {
                    Style::Selected
                } else {
                    Style::Normal
                },
                &mut rows,
            );
        }
        wrapped_rows(
            "目标可填子网广播地址；本机 0.0.0.0 自动选路，也可填指定网卡 IPv4。",
            width,
            Style::Muted,
            &mut rows,
        );
        if let Some(result) = &self.result {
            match result {
                Ok(message) => wrapped_rows(message, width, Style::Accent, &mut rows),
                Err(message) => wrapped_rows(message, width, Style::Warning, &mut rows),
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mac_formats_validation_and_packet_layout() {
        let expected = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
        for value in ["02:11:22:33:44:55", "02-11-22-33-44-55", "021122334455"] {
            assert_eq!(parse_mac(value).unwrap(), expected);
        }
        for value in [
            "",
            "00:00:00:00:00:00",
            "FF:FF:FF:FF:FF:FF",
            "01:00:5e:00:00:01",
            "02:11-22:33:44:55",
            "0:11:22:33:44:55",
            "0211223344xz",
            "中文中文中文",
        ] {
            assert!(parse_mac(value).is_err(), "{value}");
        }
        let bytes = packet(&expected);
        assert_eq!(&bytes[..6], &[0xff; 6]);
        let (copies, remainder) = bytes[6..].as_chunks::<6>();
        assert_eq!(copies.len(), 16);
        assert!(remainder.is_empty());
        assert!(copies.iter().all(|c| c == &expected));
    }
    #[test]
    fn request_rejects_invalid_addresses_and_ports() {
        let mut fields = [
            "02:11:22:33:44:55".into(),
            "192.168.1.255".into(),
            "9".into(),
            "0.0.0.0".into(),
        ];
        assert!(Request::parse(&fields).is_ok());
        for value in ["0", "65536", "-1", "abc"] {
            fields[2] = value.into();
            assert!(Request::parse(&fields).is_err());
        }
        fields[2] = "9".into();
        for value in ["0.0.0.0", "224.0.0.1", "::1", "example.com"] {
            fields[1] = value.into();
            assert!(Request::parse(&fields).is_err());
        }
        fields[1] = "255.255.255.255".into();
        fields[3] = "255.255.255.255".into();
        assert!(Request::parse(&fields).is_err());
    }
    #[test]
    fn loopback_receiver_gets_exactly_one_magic_packet() {
        let receiver = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let request = Request::parse(&[
            "02:11:22:33:44:55".into(),
            "127.0.0.1".into(),
            receiver.local_addr().unwrap().port().to_string(),
            "127.0.0.1".into(),
        ])
        .unwrap();
        assert!(send(&request).unwrap().contains("未确认目标开机"));
        let mut bytes = [0; 256];
        let (len, peer) = receiver.recv_from(&mut bytes).unwrap();
        assert!(peer.ip().is_loopback());
        assert_eq!(&bytes[..len], &packet(&request.mac));
        receiver.set_nonblocking(true).unwrap();
        assert_eq!(
            receiver.recv_from(&mut bytes).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    #[test]
    fn editing_enter_and_refresh_never_send() {
        let mut form = Form::new();
        assert!(matches!(form.input(Key::Char('s'), false), Input::Handled));
        assert!(form.result.as_ref().unwrap().is_err());
        form.input(Key::Enter, false);
        for c in "02:11:22:33:44:55".chars() {
            assert!(matches!(form.input(Key::Char(c), false), Input::Handled));
        }
        assert!(matches!(form.input(Key::Enter, false), Input::Handled));
        assert!(matches!(form.input(Key::Char('r'), false), Input::Handled));
        assert!(matches!(form.input(Key::Char('s'), true), Input::Handled));
        assert!(matches!(form.input(Key::Char('s'), false), Input::Send(_)));
        form.input(Key::Enter, false);
        form.input(Key::Backspace, false);
        form.input(Key::Escape, false);
        assert_eq!(form.fields[0], "02:11:22:33:44:55");
        assert!(matches!(
            form.input(Key::Char('q'), false),
            Input::Unhandled
        ));
    }
}
