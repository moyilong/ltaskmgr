use super::{line, wrapped_rows};
use crate::{
    terminal::Key,
    ui::{Line, Style},
};
use std::sync::atomic::AtomicBool;
#[cfg(windows)]
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Query,
    Preview,
    Apply,
}

#[derive(Clone)]
// The form is shared across platforms; only the Windows backend consumes these fields.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Request {
    pub mode: Mode,
    pub format: &'static str,
    pub path: String,
    pub key: String,
    pub password: String,
    pub expected_thumbprint: String,
}

pub struct Outcome {
    current: String,
    current_subject: String,
    certificate: Option<Certificate>,
    message: String,
}
#[derive(Clone)]
struct Certificate {
    thumbprint: String,
    subject: String,
    expires: String,
}

#[cfg(windows)]
fn powershell() -> Option<std::path::PathBuf> {
    let path = std::path::PathBuf::from(std::env::var_os("SystemRoot")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    path.is_file().then_some(path)
}
pub fn available() -> bool {
    #[cfg(windows)]
    {
        powershell().is_some()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn run(request: &Request, stop: &AtomicBool) -> Result<Outcome, String> {
    #[cfg(windows)]
    {
        use std::{
            io::{Read, Write},
            process::{Command, Stdio},
            thread,
            time::{Duration, Instant},
        };
        let path = powershell().ok_or("未找到系统 Windows PowerShell")?;
        let script = include_str!("rdp_cert.ps1");
        let encoded = super::windows_tools::encoded_powershell(script);
        let input = serde_json::json!({
            "mode": match request.mode { Mode::Query => "query", Mode::Preview => "preview", Mode::Apply => "apply" },
            "format": request.format, "path": request.path, "key": request.key,
            "password": request.password, "expectedThumbprint": request.expected_thumbprint,
        }).to_string();
        if stop.load(Ordering::Relaxed) {
            return Err("已取消证书查询".into());
        }
        let mut command = Command::new(path);
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
        let mut child = command
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-EncodedCommand",
                &encoded,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("无法运行 PowerShell：{e}"))?;
        let mut stdin = child.stdin.take().ok_or("无法向证书工具传递输入")?;
        let writer = thread::spawn(move || stdin.write_all(input.as_bytes()));
        let read = |pipe: Box<dyn Read + Send>, limit: u64| {
            thread::spawn(move || -> Result<String, String> {
                let mut bytes = Vec::new();
                pipe.take(limit + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                if bytes.len() as u64 > limit {
                    return Err("证书工具输出超出大小限制".into());
                }
                Ok(String::from_utf8_lossy(&bytes).into_owned())
            })
        };
        let stdout = read(
            Box::new(child.stdout.take().ok_or("无法读取证书工具输出")?),
            1024 * 1024,
        );
        let stderr = read(
            Box::new(child.stderr.take().ok_or("无法读取证书工具错误")?),
            64 * 1024,
        );
        let deadline = Instant::now() + Duration::from_secs(120);
        let status = loop {
            if request.mode != Mode::Apply && stop.load(Ordering::Relaxed) {
                let _ = child.kill();
                break Err("已取消证书查询".to_string());
            }
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Err(error) => break Err(error.to_string()),
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    break Err("证书工具运行超过 120 秒".into());
                }
                Ok(None) => thread::sleep(Duration::from_millis(25)),
            }
        };
        let _ = child.wait();
        writer
            .join()
            .map_err(|_| "证书工具输入线程失败")?
            .map_err(|error| format!("无法传递证书工具输入：{error}"))?;
        let output = stdout.join().map_err(|_| "证书工具输出线程失败")??;
        let error = stderr.join().map_err(|_| "证书工具错误线程失败")??;
        if !status?.success() {
            return Err(format!("证书工具执行失败：{error}"));
        }
        parse(&output)
    }
    #[cfg(not(windows))]
    {
        let _ = (request, stop);
        Err("此工具仅支持 Windows".into())
    }
}

#[cfg(any(windows, test))]
fn parse(output: &str) -> Result<Outcome, String> {
    let value: serde_json::Value =
        serde_json::from_str(output.trim_start_matches('\u{feff}').trim())
            .map_err(|error| format!("证书工具响应无效：{error}"))?;
    if value["ok"].as_bool() != Some(true) {
        return Err(value["message"]
            .as_str()
            .unwrap_or("证书操作失败")
            .to_string());
    }
    let certificate = value["certificate"].as_object().map(|cert| Certificate {
        thumbprint: cert
            .get("thumbprint")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        subject: cert
            .get("subject")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
        expires: cert
            .get("expires")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .into(),
    });
    Ok(Outcome {
        current: value["current"]["thumbprint"].as_str().unwrap_or("").into(),
        current_subject: value["current"]["subject"].as_str().unwrap_or("").into(),
        certificate,
        message: value["message"].as_str().unwrap_or("").into(),
    })
}

pub enum Input {
    Handled,
    Unhandled,
    Back,
    Run(Request),
}
pub struct Form {
    format: &'static str,
    path: String,
    key: String,
    password: String,
    selected: usize,
    scroll: usize,
    editing: Option<String>,
    confirming: bool,
    preview: Option<Certificate>,
    current: String,
    current_subject: String,
    message: String,
}
impl Form {
    pub fn new() -> Self {
        Self {
            format: "pfx",
            path: String::new(),
            key: String::new(),
            password: String::new(),
            selected: 0,
            scroll: 0,
            editing: None,
            confirming: false,
            preview: None,
            current: String::new(),
            current_subject: String::new(),
            message: String::new(),
        }
    }
    fn request(&self, mode: Mode) -> Request {
        Request {
            mode,
            format: self.format,
            path: self.path.clone(),
            key: self.key.clone(),
            password: self.password.clone(),
            expected_thumbprint: self
                .preview
                .as_ref()
                .map_or(String::new(), |p| p.thumbprint.clone()),
        }
    }
    pub fn finish(&mut self, mode: Mode, result: Result<Outcome, String>) {
        match result {
            Ok(outcome) => {
                self.current = outcome.current;
                self.current_subject = outcome.current_subject;
                if mode == Mode::Query {
                    self.preview = None;
                }
                if mode == Mode::Preview {
                    self.preview = outcome.certificate;
                }
                if mode == Mode::Apply {
                    self.preview = None;
                    self.password.clear();
                }
                self.message = outcome.message;
            }
            Err(error) => {
                self.preview = None;
                self.message = error;
            }
        }
    }
    pub fn input(&mut self, key: Key, busy: bool) -> Input {
        if let Some(draft) = &mut self.editing {
            match key {
                Key::Escape => self.editing = None,
                Key::Enter => {
                    let value = draft.trim().to_owned();
                    match self.selected {
                        1 => self.path = value,
                        2 if self.format == "pem" => self.key = value,
                        _ => self.password = draft.clone(),
                    }
                    self.editing = None;
                    self.preview = None;
                }
                Key::Backspace => {
                    draft.pop();
                }
                Key::Char(c) if !c.is_control() && draft.len() < 1024 => draft.push(c),
                _ => {}
            }
            return Input::Handled;
        }
        if self.confirming {
            match key {
                Key::Char('y' | 'Y') if !busy => {
                    self.confirming = false;
                    return Input::Run(self.request(Mode::Apply));
                }
                Key::Enter | Key::Escape | Key::Char('n' | 'N') => {
                    self.confirming = false;
                    self.message = "已取消设置".into();
                }
                Key::Tab | Key::Quit | Key::Function(1..=8) | Key::Char('q' | '1'..='8') => {
                    self.confirming = false;
                    return Input::Unhandled;
                }
                _ => {}
            }
            return Input::Handled;
        }
        match key {
            Key::Escape if !busy => Input::Back,
            Key::Up => {
                self.selected = self.selected.saturating_sub(1);
                Input::Handled
            }
            Key::Down => {
                self.selected = (self.selected + 1).min(if self.format == "pem" { 2 } else { 3 });
                Input::Handled
            }
            Key::PageUp => {
                self.scroll = self.scroll.saturating_sub(8);
                Input::Handled
            }
            Key::PageDown => {
                self.scroll = self.scroll.saturating_add(8);
                Input::Handled
            }
            Key::Home => {
                self.scroll = 0;
                Input::Handled
            }
            Key::End => {
                self.scroll = usize::MAX;
                Input::Handled
            }
            Key::Char('r' | 'R') if !busy => Input::Run(self.request(Mode::Query)),
            Key::Char('p' | 'P') if !busy => {
                self.preview = None;
                Input::Run(self.request(Mode::Preview))
            }
            Key::Char('s' | 'S') if !busy => {
                if self.preview.is_some() {
                    self.confirming = true;
                } else {
                    self.message = "请先按 p 预览证书".into();
                }
                Input::Handled
            }
            Key::Enter if !busy => {
                if self.selected == 0 {
                    self.format = if self.format == "pfx" { "pem" } else { "pfx" };
                    self.preview = None;
                    self.password.clear();
                } else {
                    self.editing = Some(match self.selected {
                        1 => self.path.clone(),
                        2 if self.format == "pem" => self.key.clone(),
                        _ => self.password.clone(),
                    });
                }
                Input::Handled
            }
            Key::Enter | Key::Escape | Key::Char('r' | 'R' | 'p' | 'P' | 's' | 'S') => {
                Input::Handled
            }
            _ => Input::Unhandled,
        }
    }
    pub fn footer(&self) -> &'static str {
        if self.editing.is_some() {
            "输入路径或密码 Enter保存 Esc取消"
        } else if self.confirming {
            "y设置证书 Enter/n/Esc取消"
        } else {
            "↑↓选择 Enter编辑 p预览 s设置 r刷新 Esc返回 | q退出"
        }
    }
    pub fn rows(&mut self, width: usize, height: usize) -> Vec<Line> {
        let mut rows = vec![line("Windows 远程桌面证书", Style::Header)];
        wrapped_rows(
            &format!(
                "当前证书：{}",
                if self.current.is_empty() {
                    "未绑定或未读取"
                } else {
                    &self.current
                }
            ),
            width,
            Style::Normal,
            &mut rows,
        );
        if !self.current_subject.is_empty() {
            wrapped_rows(
                &format!("当前主体：{}", self.current_subject),
                width,
                Style::Muted,
                &mut rows,
            );
        }
        let values = [
            format!("格式：{}", self.format.to_uppercase()),
            format!("证书文件：{}", self.path),
            if self.format == "pem" {
                format!("私钥文件：{}", self.key)
            } else {
                "私钥文件：PFX 内含".into()
            },
            format!(
                "PFX 密码：{}",
                if self.password.is_empty() {
                    "（空）"
                } else {
                    "••••••"
                }
            ),
        ];
        for (index, value) in values.into_iter().enumerate() {
            if index == 3 && self.format == "pem" {
                continue;
            }
            wrapped_rows(
                &format!(
                    "{} {}{}",
                    if index == self.selected { "›" } else { " " },
                    value,
                    if index == self.selected && self.editing.is_some() {
                        "▏"
                    } else {
                        ""
                    }
                ),
                width,
                if index == self.selected {
                    Style::Selected
                } else {
                    Style::Normal
                },
                &mut rows,
            );
        }
        if let Some(preview) = &self.preview {
            wrapped_rows(
                &format!("预览指纹：{}", preview.thumbprint),
                width,
                Style::Accent,
                &mut rows,
            );
            wrapped_rows(
                &format!("主体：{}", preview.subject),
                width,
                Style::Normal,
                &mut rows,
            );
            wrapped_rows(
                &format!("有效期至：{}", preview.expires),
                width,
                Style::Normal,
                &mut rows,
            );
        }
        if self.confirming {
            wrapped_rows(
                "确认将证书导入本机证书库、授予远程桌面服务读取私钥，并绑定到 RDP-Tcp。按 y 执行。",
                width,
                Style::Warning,
                &mut rows,
            );
        }
        if !self.message.is_empty() {
            wrapped_rows(&self.message, width, Style::Warning, &mut rows);
        }
        self.scroll = self.scroll.min(rows.len().saturating_sub(height));
        rows.into_iter().skip(self.scroll).take(height).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_and_explicit_confirmation_are_required() {
        let mut form = Form::new();
        assert!(matches!(form.input(Key::Char('s'), false), Input::Handled));
        assert!(!form.confirming);
        form.finish(Mode::Preview, parse(r#"{"ok":true,"current":{"thumbprint":"old","subject":"old"},"certificate":{"thumbprint":"new","subject":"CN=host","expires":"tomorrow"},"message":""}"#));
        assert!(matches!(form.input(Key::Char('s'), false), Input::Handled));
        assert!(matches!(form.input(Key::Enter, false), Input::Handled));
        assert!(!form.confirming);
        form.input(Key::Char('s'), false);
        assert!(matches!(
            form.input(Key::Char('y'), false),
            Input::Run(Request {
                mode: Mode::Apply,
                ..
            })
        ));
        form.finish(Mode::Query, parse(r#"{"ok":true,"current":{"thumbprint":"old","subject":"old"},"certificate":null,"message":""}"#));
        assert!(form.preview.is_none());
    }
}
