use super::{command, line, wrapped_rows};
use crate::{
    terminal::Key,
    ui::{Line, Style},
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

pub fn detect() -> Option<PathBuf> {
    command::find("openssl")
}

pub struct Report {
    pub target: String,
    pub rows: Vec<(String, bool)>,
}

pub enum Input {
    Handled,
    Unhandled,
    Back,
    Check,
}

pub struct Form {
    target: String,
    draft: Option<String>,
    report: Option<Report>,
}

impl Form {
    pub fn new() -> Self {
        Self {
            target: "example.com:443".into(),
            draft: None,
            report: None,
        }
    }
    pub fn target(&self) -> &str {
        &self.target
    }
    pub fn finish(&mut self, report: Report) {
        self.report = Some(report);
    }

    pub fn clear(&mut self) {
        self.report = None;
    }
    pub fn input(&mut self, key: Key, busy: bool) -> Input {
        if let Some(draft) = &mut self.draft {
            match key {
                Key::Escape => self.draft = None,
                Key::Enter => {
                    self.target = draft.trim().to_owned();
                    self.draft = None;
                    self.report = None;
                }
                Key::Backspace => {
                    draft.pop();
                }
                Key::Char(c) if c.is_ascii_graphic() && draft.len() < 253 => draft.push(c),
                _ => {}
            }
            return Input::Handled;
        }
        match key {
            Key::Escape => Input::Back,
            Key::Char('e' | 'E') if !busy => {
                self.draft = Some(self.target.clone());
                Input::Handled
            }
            Key::Char('s' | 'S' | 'r' | 'R') | Key::Enter if !busy => Input::Check,
            _ => Input::Unhandled,
        }
    }
    pub fn footer(&self) -> &'static str {
        if self.draft.is_some() {
            "输入主机:端口 Enter保存 Esc取消"
        } else {
            "e编辑目标 s/Enter检查 ↑↓/PgUp/PgDn滚动 Esc返回工具 | q退出"
        }
    }
    pub fn rows(&self, width: usize, busy: bool) -> Vec<Line> {
        let mut rows = vec![
            line("SSL/TLS 端口检查", Style::Header),
            line(
                format!(
                    "目标  {}{}",
                    self.draft.as_ref().unwrap_or(&self.target),
                    if self.draft.is_some() { "▏" } else { "" }
                ),
                if self.draft.is_some() {
                    Style::Selected
                } else {
                    Style::Normal
                },
            ),
            line(
                "仅在按 s / Enter 后连接目标；不发送 Early Data",
                Style::Muted,
            ),
        ];
        if busy {
            rows.push(line("正在检查 TLS 握手与证书…", Style::Accent));
        }
        if let Some(report) = &self.report {
            rows.push(line(format!("检查结果  {}", report.target), Style::Header));
            for (text, warning) in &report.rows {
                wrapped_rows(
                    text,
                    width,
                    if *warning {
                        Style::Warning
                    } else {
                        Style::Normal
                    },
                    &mut rows,
                );
            }
        }
        rows
    }
}

fn parse_target(input: &str) -> Result<(String, u16), String> {
    let input = input.trim();
    if input.is_empty()
        || input.len() > 253
        || !input.is_ascii()
        || input
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err("请输入有效的主机:端口".into());
    }
    let (host, port) = if let Some(rest) = input.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or("IPv6 地址须使用 [地址]:端口")?;
        if !tail.is_empty() && !tail.starts_with(':') {
            return Err("IPv6 地址须使用 [地址]:端口".into());
        }
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return Err("IPv6 地址无效".into());
        }
        (host, tail.strip_prefix(':').unwrap_or("443"))
    } else if let Some((host, port)) = input.rsplit_once(':') {
        if host.contains(':') {
            return Err("IPv6 地址须使用 [地址]:端口".into());
        }
        (host, port)
    } else {
        (input, "443")
    };
    let port = port.parse::<u16>().map_err(|_| "端口必须为 1–65535")?;
    if port == 0
        || host.is_empty()
        || host.starts_with('-')
        || host
            .bytes()
            .any(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':')))
    {
        return Err("目标主机或端口无效".into());
    }
    Ok((host.to_owned(), port))
}

fn field<'a>(output: &'a str, prefix: &str) -> Option<&'a str> {
    output
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix(prefix).map(str::trim))
}
fn certificate_pem(output: &str) -> Option<&str> {
    let start = output.find("-----BEGIN CERTIFICATE-----")?;
    let end = output[start..].find("-----END CERTIFICATE-----")?
        + start
        + "-----END CERTIFICATE-----".len();
    Some(&output[start..end])
}

fn certificate_details(path: &Path, pem: &str, stop: &AtomicBool) -> Result<String, String> {
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let file = std::env::temp_dir().join(format!(
        "ltaskmgr-cert-{}-{}.pem",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut handle = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
        .map_err(|e| e.to_string())?;
    let write = handle.write_all(pem.as_bytes()).map_err(|e| e.to_string());
    drop(handle);
    let result = write.and_then(|()| {
        let filename = file.to_str().ok_or("临时路径无法传给 OpenSSL")?;
        let output = command::command_with_timeout(
            path,
            &[
                "x509",
                "-in",
                filename,
                "-noout",
                "-subject",
                "-issuer",
                "-dates",
                "-serial",
                "-fingerprint",
                "-sha256",
                "-ext",
                "subjectAltName",
            ],
            stop,
            Duration::from_secs(5),
        )?;
        if output.success {
            Ok(output.stdout)
        } else {
            Err(output.stderr)
        }
    });
    let _ = fs::remove_file(file);
    result
}

pub fn check(path: &Path, target: &str, stop: &AtomicBool) -> Result<Report, String> {
    let (host, port) = parse_target(target)?;
    let address = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut args = vec![
        "s_client",
        "-connect",
        &address,
        "-status",
        "-showcerts",
        "-prexit",
    ];
    let is_ip = host.parse::<std::net::IpAddr>().is_ok();
    args.extend(if is_ip {
        vec!["-verify_ip", &host]
    } else {
        vec!["-servername", &host, "-verify_hostname", &host]
    });
    let output = command::command_with_timeout(path, &args, stop, Duration::from_secs(12))?;
    let combined = format!("{}\n{}", output.stdout, output.stderr);
    let pem = certificate_pem(&combined).ok_or_else(|| {
        format!(
            "TLS 握手未返回证书：{}",
            combined.lines().take(4).collect::<Vec<_>>().join(" | ")
        )
    })?;
    let mut rows = Vec::new();
    for (title, prefix) in [
        ("协议", "Protocol  :"),
        ("加密套件", "Cipher    :"),
        ("验证结果", "Verify return code:"),
        ("OCSP", "OCSP Response Status:"),
        ("OCSP 证书状态", "Cert Status:"),
        ("OCSP 本次更新", "This Update:"),
        ("OCSP 下次更新", "Next Update:"),
        ("Early Data", "Max Early Data:"),
    ] {
        if let Some(value) = field(&combined, prefix) {
            rows.push((
                format!("{title}  {value}"),
                title == "验证结果" && !value.starts_with("0 (ok)"),
            ));
        }
    }
    if combined.contains("OCSP response: no response sent") {
        rows.push(("OCSP  服务器未装订响应".into(), true));
    } else if !rows.iter().any(|(row, _)| row.starts_with("OCSP")) {
        rows.push(("OCSP  未取得可确认的装订状态".into(), true));
    }
    if !rows.iter().any(|(row, _)| row.starts_with("Early Data")) {
        rows.push(("Early Data  未报告；未发送 0-RTT 数据".into(), false));
    }
    rows.push((
        "Early Data  本次未发送 0-RTT 数据，不能据此判断服务器实际接受情况".into(),
        false,
    ));
    match certificate_details(path, pem, stop) {
        Ok(details) => rows.extend(details.lines().map(|line| (line.to_owned(), false))),
        Err(error) => rows.push((format!("证书详情读取失败  {error}"), true)),
    }
    if !output.success {
        rows.push((format!("OpenSSL  {}", output.stderr.trim()), true));
    }
    Ok(Report {
        target: address,
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_and_certificate_parsing() {
        assert_eq!(
            parse_target("example.com:443").unwrap(),
            ("example.com".into(), 443)
        );
        assert_eq!(parse_target("[::1]:8443").unwrap(), ("::1".into(), 8443));
        assert!(parse_target("bad host:443").is_err());
        assert!(parse_target("example.com:0").is_err());
        assert!(parse_target("::1:443").is_err());
        assert!(parse_target("[::1]extra").is_err());
        assert!(parse_target("[not-ip]:443").is_err());
        assert_eq!(
            certificate_pem("x-----BEGIN CERTIFICATE-----\nABC\n-----END CERTIFICATE-----y"),
            Some("-----BEGIN CERTIFICATE-----\nABC\n-----END CERTIFICATE-----")
        );
    }
}
