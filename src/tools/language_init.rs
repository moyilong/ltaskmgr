use super::{command, line, wrapped_rows};
use crate::{
    terminal::Key,
    ui::{Line, Style},
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    Node,
    Python,
    Rust,
}
impl Language {
    fn label(self) -> &'static str {
        match self {
            Self::Node => "Node.js",
            Self::Python => "Python",
            Self::Rust => "Rust",
        }
    }
}
#[derive(Clone)]
pub struct Backends {
    node: Option<PathBuf>,
    python: Option<PathBuf>,
    rust: Option<PathBuf>,
}
impl Backends {
    pub fn detect() -> Self {
        Self {
            node: command::find("node"),
            python: command::find("python3")
                .or_else(|| command::find("python"))
                .or_else(|| command::find("py")),
            rust: command::find("cargo"),
        }
    }
    pub fn any(&self) -> bool {
        self.node.is_some() || self.python.is_some() || self.rust.is_some()
    }
    fn available(&self, language: Language) -> bool {
        match language {
            Language::Node => self.node.is_some(),
            Language::Python => self.python.is_some(),
            Language::Rust => self.rust.is_some(),
        }
    }
    fn first(&self) -> Language {
        [Language::Node, Language::Python, Language::Rust]
            .into_iter()
            .find(|lang| self.available(*lang))
            .unwrap_or(Language::Node)
    }
}
pub struct Request {
    pub language: Language,
    pub path: PathBuf,
}

fn project_name(path: &Path, language: Language) -> Result<String, String> {
    let raw = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("目标目录需要有效名称")?;
    if raw.is_empty()
        || raw.len() > 64
        || !raw.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("目录名须以英文字母开头，仅含字母、数字、- 或 _，最多 64 字节".into());
    }
    Ok(if language == Language::Node {
        raw.to_ascii_lowercase().replace('_', "-")
    } else {
        raw.to_ascii_lowercase()
    })
}
fn prepare_target(path: &Path) -> Result<PathBuf, String> {
    let parent = path.parent().ok_or("请输入项目目录路径")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let parent = parent
        .canonicalize()
        .map_err(|e| format!("目标上级目录不可访问：{e}"))?;
    let name = path.file_name().ok_or("请输入项目目录名称")?;
    let target = parent.join(name);
    if let Ok(metadata) = target.symlink_metadata() {
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err("目标已存在且不是普通目录".into());
        }
        if target
            .read_dir()
            .map_err(|e| format!("无法读取目标目录：{e}"))?
            .next()
            .is_some()
        {
            return Err("目标目录必须为空，避免覆盖现有文件".into());
        }
    } else {
        fs::create_dir(&target).map_err(|e| format!("无法创建项目目录：{e}"))?;
    }
    Ok(target)
}
fn write_new(path: &Path, content: &str) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("无法创建 {}：{e}", path.display()))?;
    file.write_all(content.as_bytes())
        .map_err(|e| format!("无法写入 {}：{e}", path.display()))
}
pub fn run(request: &Request, backends: &Backends, stop: &AtomicBool) -> Result<String, String> {
    if !backends.available(request.language) {
        return Err(format!("未找到 {} 运行环境", request.language.label()));
    }
    if stop.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("已取消项目初始化".into());
    }
    let name = project_name(&request.path, request.language)?;
    let target = prepare_target(&request.path)?;
    let result = match request.language {
        Language::Node => {
            let package = serde_json::json!({"name": name, "version": "1.0.0", "private": true, "scripts": {"start": "node index.js"}});
            write_new(
                &target.join("package.json"),
                &format!(
                    "{}\n",
                    serde_json::to_string_pretty(&package).map_err(|e| e.to_string())?
                ),
            )?;
            write_new(
                &target.join("index.js"),
                "console.log('Hello, Node.js!');\n",
            )?;
            write_new(&target.join(".gitignore"), "node_modules/\n")
        }
        Language::Python => {
            let python = backends.python.as_ref().ok_or("找不到 Python")?;
            let venv = target.join(".venv");
            let output = command::command_with_timeout(
                python,
                &["-m", "venv", &venv.to_string_lossy()],
                stop,
                Duration::from_secs(120),
            )?;
            if !output.success {
                return Err(format!(
                    "Python 虚拟环境创建失败：{} {}",
                    output.stderr.trim(),
                    output.stdout.trim()
                ));
            }
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("已取消项目初始化；虚拟环境可能已创建".into());
            }
            write_new(
                &target.join("main.py"),
                "def main():\n    print(\"Hello, Python!\")\n\n\nif __name__ == \"__main__\":\n    main()\n",
            )?;
            write_new(&target.join(".gitignore"), ".venv/\n__pycache__/\n*.pyc\n")
        }
        Language::Rust => {
            write_new(
                &target.join("Cargo.toml"),
                &format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n"
                ),
            )?;
            fs::create_dir(target.join("src")).map_err(|e| format!("无法创建 src：{e}"))?;
            write_new(
                &target.join("src/main.rs"),
                "fn main() {\n    println!(\"Hello, Rust!\");\n}\n",
            )?;
            write_new(&target.join(".gitignore"), "/target\n")
        }
    };
    result?;
    Ok(format!(
        "{} 项目已创建：{}",
        request.language.label(),
        target.display()
    ))
}

pub enum Input {
    Handled,
    Unhandled,
    Back,
    Run(Request),
}
pub struct Form {
    language: Language,
    path: String,
    editing: Option<String>,
    confirming: bool,
    scroll: usize,
    message: String,
}
impl Form {
    pub fn new(backends: &Backends) -> Self {
        Self {
            language: backends.first(),
            path: String::new(),
            editing: None,
            confirming: false,
            scroll: 0,
            message: String::new(),
        }
    }
    pub fn finish(&mut self, result: Result<String, String>) {
        self.message = result.unwrap_or_else(|e| e);
    }
    pub fn input(&mut self, key: Key, busy: bool, backends: &Backends) -> Input {
        if let Some(draft) = &mut self.editing {
            match key {
                Key::Escape => self.editing = None,
                Key::Enter => {
                    self.path = draft.trim().into();
                    self.editing = None;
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
                    return Input::Run(Request {
                        language: self.language,
                        path: PathBuf::from(&self.path),
                    });
                }
                Key::Enter | Key::Escape | Key::Char('n' | 'N') => {
                    self.confirming = false;
                    self.message = "已取消初始化".into();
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
            Key::Up | Key::Down if !busy => {
                let choices: Vec<_> = [Language::Node, Language::Python, Language::Rust]
                    .into_iter()
                    .filter(|lang| backends.available(*lang))
                    .collect();
                let index = choices
                    .iter()
                    .position(|lang| *lang == self.language)
                    .unwrap_or(0);
                let next = if key == Key::Up {
                    index.saturating_sub(1)
                } else {
                    (index + 1).min(choices.len().saturating_sub(1))
                };
                if let Some(lang) = choices.get(next) {
                    self.language = *lang;
                }
                Input::Handled
            }
            Key::Enter if !busy => {
                self.editing = Some(self.path.clone());
                Input::Handled
            }
            Key::Char('s' | 'S') if !busy => {
                if self.path.is_empty() {
                    self.message = "请先填写项目目录".into();
                } else {
                    self.confirming = true;
                }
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
            Key::Enter | Key::Escape | Key::Char('s' | 'S') => Input::Handled,
            _ => Input::Unhandled,
        }
    }
    pub fn footer(&self) -> &'static str {
        if self.editing.is_some() {
            "输入目标目录 Enter保存 Esc取消"
        } else if self.confirming {
            "y创建项目 Enter/n/Esc取消"
        } else {
            "↑↓选择语言 Enter编辑目录 s预览并创建 Esc返回"
        }
    }
    pub fn rows(
        &mut self,
        width: usize,
        height: usize,
        busy: bool,
        backends: &Backends,
    ) -> Vec<Line> {
        let mut rows = vec![line("语言项目快速初始化", Style::Header)];
        for lang in [Language::Node, Language::Python, Language::Rust] {
            if backends.available(lang) {
                rows.push(line(
                    format!(
                        "{} {}",
                        if lang == self.language { "›" } else { " " },
                        lang.label()
                    ),
                    if lang == self.language {
                        Style::Selected
                    } else {
                        Style::Normal
                    },
                ));
            }
        }
        wrapped_rows(
            &format!(
                "目标目录：{}{}",
                self.editing.as_ref().unwrap_or(&self.path),
                if self.editing.is_some() { "▏" } else { "" }
            ),
            width,
            Style::Normal,
            &mut rows,
        );
        let files = match self.language {
            Language::Node => "package.json、index.js、.gitignore",
            Language::Python => "Python .venv、main.py、.gitignore",
            Language::Rust => "Cargo.toml、src/main.rs、.gitignore",
        };
        wrapped_rows(&format!("将创建：{files}"), width, Style::Muted, &mut rows);
        if self.confirming {
            wrapped_rows(
                &format!(
                    "确认在 {} 创建 {} 项目？目标必须不存在或为空。按 y 执行。",
                    self.path,
                    self.language.label()
                ),
                width,
                Style::Warning,
                &mut rows,
            );
        }
        if busy {
            rows.push(line("正在初始化项目…", Style::Accent));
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
    use std::time::{SystemTime, UNIX_EPOCH};
    #[test]
    fn rejects_unsafe_project_names() {
        assert!(project_name(Path::new("hello_world"), Language::Rust).is_ok());
        assert!(project_name(Path::new("bad name"), Language::Node).is_err());
        assert!(project_name(Path::new("1bad"), Language::Rust).is_err());
    }
    #[test]
    fn creates_projects_only_in_empty_directories() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ltaskmgr-language-init-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        let backends = Backends {
            node: Some(PathBuf::from("node")),
            python: None,
            rust: Some(PathBuf::from("cargo")),
        };
        let stop = AtomicBool::new(false);
        let node = root.join("node_app");
        run(
            &Request {
                language: Language::Node,
                path: node.clone(),
            },
            &backends,
            &stop,
        )
        .unwrap();
        assert!(node.join("package.json").is_file());
        assert!(
            run(
                &Request {
                    language: Language::Node,
                    path: node.clone()
                },
                &backends,
                &stop
            )
            .unwrap_err()
            .contains("必须为空")
        );
        let rust = root.join("rust_app");
        run(
            &Request {
                language: Language::Rust,
                path: rust.clone(),
            },
            &backends,
            &stop,
        )
        .unwrap();
        assert!(rust.join("src/main.rs").is_file());
        fs::remove_file(node.join("package.json")).unwrap();
        fs::remove_file(node.join("index.js")).unwrap();
        fs::remove_file(node.join(".gitignore")).unwrap();
        fs::remove_dir(node).unwrap();
        fs::remove_file(rust.join("Cargo.toml")).unwrap();
        fs::remove_file(rust.join("src/main.rs")).unwrap();
        fs::remove_dir(rust.join("src")).unwrap();
        fs::remove_file(rust.join(".gitignore")).unwrap();
        fs::remove_dir(rust).unwrap();
        fs::remove_dir(root).unwrap();
    }
    #[test]
    fn form_requires_explicit_confirmation() {
        let backends = Backends {
            node: Some(PathBuf::from("node")),
            python: None,
            rust: None,
        };
        let mut form = Form::new(&backends);
        assert!(matches!(
            form.input(Key::Char('s'), false, &backends),
            Input::Handled
        ));
        assert!(!form.confirming);
        form.path = "example".into();
        form.input(Key::Char('s'), false, &backends);
        assert!(form.confirming);
        assert!(matches!(
            form.input(Key::Enter, false, &backends),
            Input::Handled
        ));
        form.input(Key::Char('s'), false, &backends);
        assert!(matches!(
            form.input(Key::Char('y'), false, &backends),
            Input::Run(_)
        ));
    }
}
