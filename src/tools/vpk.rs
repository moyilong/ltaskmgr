use super::{command, line, wrapped_rows};
use crate::{
    terminal::Key,
    ui::{Line, Style},
};
use std::{path::PathBuf, sync::atomic::AtomicBool, time::Duration};

const SOURCE: &str = "https://api.nuget.org/v3/index.json";
const ARGS: &[&str] = &["tool", "install", "--global", "vpk", "--source", SOURCE];

pub fn detect() -> Option<PathBuf> {
    command::find("dotnet")
}

fn globally_installed(output: &str) -> bool {
    output.lines().any(|line| {
        line.split_whitespace()
            .next()
            .is_some_and(|id| id.eq_ignore_ascii_case("vpk"))
    })
}

pub fn run(dotnet: &std::path::Path, stop: &AtomicBool) -> Result<String, String> {
    let existing = command::command_with_timeout(
        dotnet,
        &["tool", "list", "--global"],
        stop,
        Duration::from_secs(30),
    )?;
    if !existing.success {
        return Err(format!(
            "无法检查已安装的 .NET 全局工具：{}",
            existing.stderr.trim()
        ));
    }
    if globally_installed(&existing.stdout) {
        return Ok("VPK 已作为当前用户的 .NET 全局工具安装。".into());
    }
    let output = command::command_with_timeout(dotnet, ARGS, stop, Duration::from_secs(600))?;
    let text = format!("{}\n{}", output.stdout.trim(), output.stderr.trim());
    let mut tail: Vec<char> = text.chars().rev().take(16_000).collect();
    tail.reverse();
    let detail: String = tail.into_iter().collect();
    if !output.success {
        return Err(format!("VPK 安装失败：{}", detail.trim()));
    }
    Ok(format!(
        "VPK 安装命令已成功完成。请重新打开终端并运行 vpk --version 验证。\n{}",
        detail.trim()
    ))
}

pub enum Input {
    Handled,
    Unhandled,
    Back,
    Run,
}
pub struct Form {
    confirming: bool,
    scroll: usize,
    message: String,
    error: bool,
}
impl Form {
    pub fn new() -> Self {
        Self {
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
            "y安装 VPK Enter/n/Esc取消"
        } else {
            "s预览并安装 ↑↓/PgUp/PgDn滚动 Esc返回"
        }
    }
    pub fn rows(
        &mut self,
        width: usize,
        height: usize,
        busy: bool,
        dotnet: &std::path::Path,
    ) -> Vec<Line> {
        let mut rows = vec![line("Velopack VPK 安装工具", Style::Header)];
        rows.push(line(
            format!(".NET 命令：{}", dotnet.display()),
            Style::Normal,
        ));
        rows.push(line(
            format!(
                "当前 PATH：{}",
                if command::find("vpk").is_some() {
                    "已检测到 vpk"
                } else {
                    "未检测到 vpk"
                }
            ),
            Style::Muted,
        ));
        wrapped_rows(
            &format!("命令：{} {}", dotnet.display(), ARGS.join(" ")),
            width,
            Style::Muted,
            &mut rows,
        );
        if self.confirming {
            wrapped_rows(
                "确认从 NuGet 官方源将 vpk 安装为当前用户的 .NET 全局工具？按 y 执行。",
                width,
                Style::Warning,
                &mut rows,
            );
        }
        if busy {
            rows.push(line("正在安装 VPK，请等待完成…", Style::Accent));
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
    fn uses_fixed_official_package_and_requires_confirmation() {
        assert_eq!(
            ARGS,
            ["tool", "install", "--global", "vpk", "--source", SOURCE]
        );
        let mut form = Form::new();
        assert!(matches!(form.input(Key::Enter, false), Input::Unhandled));
        form.input(Key::Char('s'), false);
        assert!(matches!(form.input(Key::Enter, false), Input::Handled));
        form.input(Key::Char('s'), false);
        assert!(matches!(form.input(Key::Char('y'), false), Input::Run));
    }
    #[test]
    fn detects_existing_global_tool_by_exact_package_id() {
        assert!(globally_installed(
            "Package Id Version Commands\nvpk 1.2.0 vpk\n"
        ));
        assert!(!globally_installed(
            "Package Id Version Commands\nvpk-helper 1.0 x\n"
        ));
    }
}
