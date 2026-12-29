use super::{command, line, wrapped_rows};
use crate::{
    terminal::Key,
    ui::{Line, Style},
};
use std::{path::PathBuf, sync::atomic::AtomicBool, time::Duration};

#[derive(Clone, Copy)]
pub enum Action {
    Summary,
    Details,
    Expiration,
    SetHost,
    SetKey,
    Activate,
}

pub fn available() -> bool {
    paths().is_some()
}

fn paths() -> Option<(PathBuf, PathBuf)> {
    if !cfg!(windows) {
        return None;
    }
    let root = PathBuf::from(std::env::var_os("SystemRoot")?);
    let system = root.join("System32");
    let cscript = system.join("cscript.exe");
    let slmgr = system.join("slmgr.vbs");
    (cscript.is_file() && slmgr.is_file()).then_some((cscript, slmgr))
}

fn valid_host(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'))
}
fn valid_key(value: &str) -> bool {
    let parts: Vec<_> = value.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .all(|p| p.len() == 5 && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

pub fn run(action: Action, value: &str, stop: &AtomicBool) -> Result<String, String> {
    let (cscript, slmgr) = paths().ok_or("找不到系统 cscript.exe 或 slmgr.vbs")?;
    let switch = match action {
        Action::Summary => "/dli",
        Action::Details => "/dlv",
        Action::Expiration => "/xpr",
        Action::SetHost => "/skms",
        Action::SetKey => "/ipk",
        Action::Activate => "/ato",
    };
    if matches!(action, Action::SetHost) && !valid_host(value) {
        return Err("KMS 主机名或地址格式无效".into());
    }
    if matches!(action, Action::SetKey) && !valid_key(value) {
        return Err("Windows 产品密钥应为五组、每组五个字母或数字".into());
    }
    let script = slmgr.to_string_lossy();
    let argument = match action {
        Action::SetHost | Action::SetKey => Some(value),
        _ => None,
    };
    let mut args = vec!["//Nologo", "//U", script.as_ref(), switch];
    if let Some(argument) = argument {
        args.push(argument);
    }
    let output = command::command_with_timeout(&cscript, &args, stop, Duration::from_secs(60))?;
    let text = format!("{}{}", output.stdout, output.stderr);
    if !output.success {
        return Err(format!("slmgr.vbs {switch} 失败：{}", text.trim()));
    }
    if text.trim().is_empty() {
        return Err(format!("slmgr.vbs {switch} 未返回结果"));
    }
    Ok(text)
}

pub enum Input {
    Handled,
    Unhandled,
    Back,
    Run(Action, String),
}
pub struct Form {
    host: String,
    key: String,
    selected: usize,
    editing: Option<String>,
    confirming: bool,
    result: String,
    message: String,
    scroll: usize,
}
impl Form {
    pub fn new() -> Self {
        Self {
            host: String::new(),
            key: String::new(),
            selected: 0,
            editing: None,
            confirming: false,
            result: String::new(),
            message: String::new(),
            scroll: 0,
        }
    }
    pub fn finish(&mut self, result: Result<String, String>) {
        match result {
            Ok(text) => {
                self.result = text;
                self.message.clear();
            }
            Err(error) => self.message = error,
        }
        self.key.clear();
    }
    pub fn input(&mut self, key: Key, busy: bool) -> Input {
        if let Some(draft) = &mut self.editing {
            match key {
                Key::Escape => self.editing = None,
                Key::Enter => {
                    if self.selected == 3 {
                        self.host = draft.trim().into();
                    } else {
                        self.key = draft.trim().to_ascii_uppercase();
                    }
                    self.editing = None;
                }
                Key::Backspace => {
                    draft.pop();
                }
                Key::Char(c)
                    if draft.len() < 253
                        && (c.is_ascii_alphanumeric()
                            || matches!(c, '.' | '-' | ':' | '[' | ']')) =>
                {
                    draft.push(c);
                }
                _ => {}
            }
            return Input::Handled;
        }
        if self.confirming {
            match key {
                Key::Char('y' | 'Y') if !busy => {
                    self.confirming = false;
                    let action = match self.selected {
                        3 => Action::SetHost,
                        4 => Action::SetKey,
                        _ => Action::Activate,
                    };
                    let value = if self.selected == 3 {
                        self.host.clone()
                    } else {
                        self.key.clone()
                    };
                    return Input::Run(action, value);
                }
                Key::Enter | Key::Escape | Key::Char('n' | 'N') => {
                    self.confirming = false;
                    self.message = "已取消操作".into();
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
                self.selected = (self.selected + 1).min(5);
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
            Key::Enter if !busy => match self.selected {
                0 => Input::Run(Action::Summary, String::new()),
                1 => Input::Run(Action::Details, String::new()),
                2 => Input::Run(Action::Expiration, String::new()),
                3 | 4 => {
                    self.editing = Some(if self.selected == 3 {
                        self.host.clone()
                    } else {
                        self.key.clone()
                    });
                    Input::Handled
                }
                _ => {
                    self.confirming = true;
                    Input::Handled
                }
            },
            Key::Char('s' | 'S') if !busy && self.selected >= 3 => {
                self.confirming = true;
                Input::Handled
            }
            Key::Enter | Key::Escape | Key::Char('s' | 'S') => Input::Handled,
            _ => Input::Unhandled,
        }
    }
    pub fn footer(&self) -> &'static str {
        if self.editing.is_some() {
            "输入内容 Enter保存 Esc取消"
        } else if self.confirming {
            "y执行 Enter/n/Esc取消"
        } else {
            "↑↓选择 Enter查询/编辑 s执行设置或激活 PgUp/PgDn滚动 Esc返回"
        }
    }
    pub fn rows(&mut self, width: usize, height: usize, busy: bool) -> Vec<Line> {
        let mut rows = vec![line("Windows 许可与激活（slmgr.vbs）", Style::Header)];
        let items = [
            "查看许可摘要 /dli".to_string(),
            "查看详细许可与激活计数 /dlv".to_string(),
            "查看到期时间 /xpr".to_string(),
            format!(
                "设置 KMS 主机 /skms：{}",
                self.editing
                    .as_ref()
                    .filter(|_| self.selected == 3)
                    .unwrap_or(&self.host)
            ),
            format!(
                "安装产品密钥 /ipk：{}",
                if self.key.is_empty() {
                    "（未填写）"
                } else {
                    "•••••-•••••-•••••-•••••-•••••"
                }
            ),
            "激活 Windows /ato".to_string(),
        ];
        for (i, item) in items.iter().enumerate() {
            wrapped_rows(
                &format!("{} {}", if i == self.selected { "›" } else { " " }, item),
                width,
                if i == self.selected {
                    Style::Selected
                } else {
                    Style::Normal
                },
                &mut rows,
            );
        }
        if self.confirming {
            wrapped_rows(
                &format!("确认执行：{}。按 y 继续。", items[self.selected]),
                width,
                Style::Warning,
                &mut rows,
            );
        }
        if busy {
            rows.push(line("正在执行 slmgr.vbs…", Style::Accent));
        }
        if !self.message.is_empty() {
            wrapped_rows(&self.message, width, Style::Warning, &mut rows);
        }
        if !self.result.is_empty() {
            rows.push(line("命令输出", Style::Header));
            wrapped_rows(&self.result, width, Style::Normal, &mut rows);
        }
        self.scroll = self.scroll.min(rows.len().saturating_sub(height));
        rows.into_iter().skip(self.scroll).take(height).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_inputs() {
        assert!(valid_key("AAAAA-BBBBB-CCCCC-DDDDD-EEEEE"));
        assert!(!valid_key("AAAAA-BBBBB"));
        assert!(valid_host("kms.example.com:1688"));
        assert!(!valid_host("host /ato"));
    }
}
