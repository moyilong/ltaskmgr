use super::{command, line, wrapped_rows};
use crate::{
    terminal::Key,
    ui::{Line, Style},
};
use std::{path::PathBuf, sync::atomic::AtomicBool, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Node,
    Python,
    Rust,
}
impl Language {
    pub fn index(self) -> usize {
        match self {
            Self::Node => 0,
            Self::Python => 1,
            Self::Rust => 2,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Node => "Node.js",
            Self::Python => "Python",
            Self::Rust => "Rust",
        }
    }
    fn installed(self) -> bool {
        match self {
            Self::Node => command::find("node").is_some(),
            Self::Python => ["python3", "python", "py"]
                .iter()
                .any(|name| command::find(name).is_some()),
            Self::Rust => command::find("cargo").is_some(),
        }
    }
}
// Each target constructs only its native package-manager variants.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Manager {
    Chocolatey,
    Apt,
    Dnf,
    Pacman,
    Apk,
    Zypper,
    Homebrew,
}
impl Manager {
    fn label(self) -> &'static str {
        match self {
            Self::Chocolatey => "Chocolatey",
            Self::Apt => "APT",
            Self::Dnf => "DNF",
            Self::Pacman => "pacman",
            Self::Apk => "APK",
            Self::Zypper => "Zypper",
            Self::Homebrew => "Homebrew",
        }
    }
    fn command(self) -> &'static str {
        match self {
            Self::Chocolatey => "choco",
            Self::Apt => "apt-get",
            Self::Dnf => "dnf",
            Self::Pacman => "pacman",
            Self::Apk => "apk",
            Self::Zypper => "zypper",
            Self::Homebrew => "brew",
        }
    }
    fn packages(self, language: Language) -> &'static [&'static str] {
        match (self, language) {
            (Self::Chocolatey, Language::Node) => &["nodejs-lts"],
            (Self::Chocolatey, Language::Python) => &["python"],
            (Self::Chocolatey, Language::Rust) => &["rust"],
            (Self::Apt, Language::Node)
            | (Self::Apk, Language::Node)
            | (Self::Pacman, Language::Node) => &["nodejs", "npm"],
            (Self::Apt, Language::Python) => &["python3", "python3-venv"],
            (Self::Apt, Language::Rust) => &["rustc", "cargo"],
            (Self::Dnf, Language::Node) | (Self::Zypper, Language::Node) => &["nodejs", "npm"],
            (Self::Dnf, Language::Python)
            | (Self::Apk, Language::Python)
            | (Self::Zypper, Language::Python) => &["python3"],
            (Self::Dnf, Language::Rust)
            | (Self::Apk, Language::Rust)
            | (Self::Zypper, Language::Rust) => &["rust", "cargo"],
            (Self::Pacman, Language::Python) => &["python"],
            (Self::Pacman, Language::Rust) => &["rust"],
            (Self::Homebrew, Language::Node) => &["node"],
            (Self::Homebrew, Language::Python) => &["python"],
            (Self::Homebrew, Language::Rust) => &["rust"],
        }
    }
    fn args(self, language: Language) -> Vec<&'static str> {
        let mut args = match self {
            Self::Chocolatey => vec!["install"],
            Self::Apt => vec!["install", "-y"],
            Self::Dnf => vec!["install", "-y"],
            Self::Pacman => vec!["-S", "--noconfirm"],
            Self::Apk => vec!["add"],
            Self::Zypper => vec!["--non-interactive", "install"],
            Self::Homebrew => vec!["install"],
        };
        args.extend(self.packages(language));
        if self == Self::Chocolatey {
            args.extend(["--yes", "--no-progress"]);
        }
        args
    }
}
#[derive(Clone)]
pub struct Backend {
    manager: Manager,
    path: PathBuf,
}
impl Backend {
    pub fn detect() -> Option<Self> {
        #[cfg(windows)]
        let order = [Manager::Chocolatey].as_slice();
        #[cfg(target_os = "linux")]
        let order = [
            Manager::Apt,
            Manager::Dnf,
            Manager::Pacman,
            Manager::Apk,
            Manager::Zypper,
        ]
        .as_slice();
        #[cfg(target_os = "macos")]
        let order = [Manager::Homebrew].as_slice();
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let order: &[Manager] = &[];
        order.iter().find_map(|manager| {
            command::find(manager.command()).map(|path| Self {
                manager: *manager,
                path,
            })
        })
    }
    pub fn label(&self) -> &'static str {
        self.manager.label()
    }
    pub fn packages(&self, language: Language) -> &'static [&'static str] {
        self.manager.packages(language)
    }
    pub fn preview(&self, language: Language) -> String {
        format!(
            "{} {}",
            self.path.display(),
            self.manager.args(language).join(" ")
        )
    }
}
pub fn run(language: Language, backend: &Backend, stop: &AtomicBool) -> Result<String, String> {
    let args = backend.manager.args(language);
    let output =
        command::command_with_timeout(&backend.path, &args, stop, Duration::from_secs(1800))?;
    let text = format!("{}\n{}", output.stdout.trim(), output.stderr.trim());
    let mut tail: Vec<char> = text.chars().rev().take(16_000).collect();
    tail.reverse();
    let message: String = tail.into_iter().collect();
    let message = if message.len() < text.len() {
        format!("（仅显示末尾输出）\n{message}")
    } else {
        message
    };
    if !output.success {
        return Err(format!(
            "{} 安装失败（{}）：{}",
            language.label(),
            backend.label(),
            message.trim()
        ));
    }
    Ok(format!(
        "{} 返回成功。请重新打开终端验证 {} 是否可用。\n{}",
        backend.label(),
        language.label(),
        message.trim()
    ))
}

pub enum Input {
    Handled,
    Unhandled,
    Back,
    Run,
}
pub struct Form {
    language: Language,
    confirming: bool,
    scroll: usize,
    message: String,
    error: bool,
}
impl Form {
    pub fn new(language: Language) -> Self {
        Self {
            language,
            confirming: false,
            scroll: 0,
            message: String::new(),
            error: false,
        }
    }
    pub fn finish(&mut self, result: Result<String, String>) {
        self.error = result.is_err();
        self.message = result.unwrap_or_else(|e| e);
    }
    pub fn input(&mut self, key: Key, busy: bool) -> Input {
        if self.confirming {
            match key {
                Key::Char('y' | 'Y') if !busy => {
                    self.confirming = false;
                    return Input::Run;
                }
                Key::Enter | Key::Escape | Key::Char('n' | 'N') => {
                    self.confirming = false;
                    self.message = "已取消安装".into();
                    self.error = false;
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
            Key::Char('s' | 'S') if !busy => {
                self.confirming = true;
                Input::Handled
            }
            Key::Up => {
                self.scroll = self.scroll.saturating_sub(1);
                Input::Handled
            }
            Key::Down => {
                self.scroll = self.scroll.saturating_add(1);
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
            Key::Escape | Key::Char('s' | 'S') => Input::Handled,
            _ => Input::Unhandled,
        }
    }
    pub fn footer(&self) -> &'static str {
        if self.confirming {
            "y安装 Enter/n/Esc取消"
        } else {
            "s预览并安装 ↑↓/PgUp/PgDn滚动 Esc返回"
        }
    }
    pub fn rows(
        &mut self,
        width: usize,
        height: usize,
        busy: bool,
        backend: &Backend,
    ) -> Vec<Line> {
        let mut rows = vec![line(
            format!("{} 安装工具", self.language.label()),
            Style::Header,
        )];
        rows.push(line(format!("安装器：{}", backend.label()), Style::Normal));
        rows.push(line(
            format!("包：{}", backend.packages(self.language).join("、")),
            Style::Normal,
        ));
        let installed = self.language.installed();
        rows.push(line(
            format!(
                "当前 PATH：{}",
                if installed {
                    "已检测到运行环境"
                } else {
                    "未检测到运行环境"
                }
            ),
            Style::Muted,
        ));
        wrapped_rows(
            &format!("命令：{}", backend.preview(self.language)),
            width,
            Style::Muted,
            &mut rows,
        );
        if self.confirming {
            wrapped_rows(
                &format!(
                    "确认使用 {} 安装 {}？包管理器会修改系统环境，可能需要管理员/root 权限并连接软件源。按 y 执行。",
                    backend.label(),
                    self.language.label()
                ),
                width,
                Style::Warning,
                &mut rows,
            );
        }
        if busy {
            rows.push(line("安装正在后台进行，请等待完成…", Style::Accent));
        }
        if !self.message.is_empty() {
            wrapped_rows(
                &self.message,
                width,
                if self.error {
                    Style::Warning
                } else {
                    Style::Normal
                },
                &mut rows,
            );
        }
        self.scroll = self.scroll.min(rows.len().saturating_sub(height));
        rows.into_iter().skip(self.scroll).take(height).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn package_plans_are_fixed_and_separate() {
        assert_eq!(Manager::Chocolatey.packages(Language::Node), ["nodejs-lts"]);
        assert_eq!(
            Manager::Apt.packages(Language::Python),
            ["python3", "python3-venv"]
        );
        assert_eq!(Manager::Homebrew.args(Language::Rust), ["install", "rust"]);
    }
    #[test]
    fn form_never_installs_on_open_or_cancel() {
        let mut form = Form::new(Language::Node);
        assert!(matches!(form.input(Key::Enter, false), Input::Unhandled));
        assert!(matches!(form.input(Key::Char('s'), false), Input::Handled));
        assert!(matches!(form.input(Key::Enter, false), Input::Handled));
        assert!(matches!(form.input(Key::Char('s'), false), Input::Handled));
        assert!(matches!(form.input(Key::Char('y'), false), Input::Run));
    }
}
