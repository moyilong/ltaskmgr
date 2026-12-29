use super::{command, line, wrapped_rows};
use crate::{
    terminal::Key,
    ui::{Line, Style},
};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

const MAX_LINES: usize = 2000;

pub fn detect() -> Option<PathBuf> {
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        command::find("dmesg")
    } else {
        None
    }
}

pub struct Snapshot {
    pub text: String,
    pub observed: String,
}

pub fn read(path: &Path, stop: &AtomicBool) -> Result<Snapshot, String> {
    #[cfg(target_os = "linux")]
    let args = ["--time-format=iso", "--color=never"];
    #[cfg(not(target_os = "linux"))]
    let args: [&str; 0] = [];
    let output = command::command(path, &args, stop)?;
    if !output.success {
        return Err(format!(
            "dmesg 查询失败：{}",
            output.stderr.trim().to_string() + output.stdout.trim()
        ));
    }
    Ok(Snapshot {
        text: output.stdout,
        observed: local_time(),
    })
}

#[cfg(unix)]
fn local_time() -> String {
    let mut now: libc::time_t = 0;
    // SAFETY: `now` and `local` are writable, `localtime_r` fills the tm before strftime reads it.
    unsafe {
        libc::time(&mut now);
        let mut local: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut local).is_null() {
            return "时间未知".into();
        }
        let mut buffer = [0u8; 32];
        let len = libc::strftime(
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            c"%Y-%m-%d %H:%M:%S".as_ptr(),
            &local,
        );
        if len == 0 {
            return "时间未知".into();
        }
        String::from_utf8_lossy(&buffer[..len]).into_owned()
    }
}
#[cfg(not(unix))]
fn local_time() -> String {
    "时间未知".into()
}

fn overlap(old: &[String], new: &[String]) -> usize {
    if new.is_empty() {
        return 0;
    }
    let mut prefix = vec![0; new.len()];
    for i in 1..new.len() {
        let mut k = prefix[i - 1];
        while k > 0 && new[i] != new[k] {
            k = prefix[k - 1];
        }
        if new[i] == new[k] {
            k += 1;
        }
        prefix[i] = k;
    }
    let mut k = 0;
    for item in old {
        while k > 0 && (k == new.len() || *item != new[k]) {
            k = prefix[k - 1];
        }
        if k < new.len() && *item == new[k] {
            k += 1;
        }
    }
    k
}

fn time_prefix_len(entry: &str) -> usize {
    if let Some(rest) = entry.strip_prefix('[')
        && let Some(end) = rest.find(']')
        && rest[..end].chars().any(|c| c.is_ascii_digit())
    {
        return end + 2;
    }
    if entry.len() >= 19
        && entry.as_bytes().get(4) == Some(&b'-')
        && entry.as_bytes().get(7) == Some(&b'-')
        && entry.as_bytes().get(10) == Some(&b'T')
    {
        return entry.split_whitespace().next().map_or(0, str::len);
    }
    0
}

pub enum Input {
    Handled,
    Unhandled,
    Back,
    Refresh,
}
pub struct Form {
    previous: Vec<String>,
    lines: VecDeque<String>,
    observed: String,
    error: String,
    scroll: usize,
    follow: bool,
}
impl Form {
    pub fn new() -> Self {
        Self {
            previous: Vec::new(),
            lines: VecDeque::new(),
            observed: String::new(),
            error: String::new(),
            scroll: 0,
            follow: true,
        }
    }
    pub fn finish(&mut self, result: Result<Snapshot, String>) {
        match result {
            Ok(snapshot) => {
                let next: Vec<String> = snapshot.text.lines().map(str::to_owned).collect();
                let matched = overlap(&self.previous, &next);
                for entry in &next[matched..] {
                    self.lines.push_back(entry.clone());
                    if self.lines.len() > MAX_LINES {
                        self.lines.pop_front();
                        self.scroll = self.scroll.saturating_sub(1);
                    }
                }
                self.previous = next;
                self.observed = snapshot.observed;
                self.error.clear();
            }
            Err(error) => self.error = error,
        }
    }
    pub fn input(&mut self, key: Key, height: usize) -> Input {
        match key {
            Key::Escape => Input::Back,
            Key::Char('r' | 'R') => Input::Refresh,
            Key::Up => {
                self.scroll = self.scroll.saturating_sub(1);
                self.follow = false;
                Input::Handled
            }
            Key::Down => {
                self.scroll = self.scroll.saturating_add(1);
                self.follow = false;
                Input::Handled
            }
            Key::PageUp => {
                self.scroll = self.scroll.saturating_sub(height.saturating_sub(3).max(1));
                self.follow = false;
                Input::Handled
            }
            Key::PageDown => {
                self.scroll = self.scroll.saturating_add(height.saturating_sub(3).max(1));
                self.follow = false;
                Input::Handled
            }
            Key::Home => {
                self.scroll = 0;
                self.follow = false;
                Input::Handled
            }
            Key::End => {
                self.follow = true;
                Input::Handled
            }
            _ => Input::Unhandled,
        }
    }
    pub fn footer(&self) -> &'static str {
        "↑↓/PgUp/PgDn滚动 Home开头 End跟随最新 r刷新 Esc返回"
    }
    pub fn rows(&mut self, width: usize, height: usize, busy: bool) -> Vec<Line> {
        let mut header = vec![
            line("Kernel dmesg", Style::Header),
            line(
                format!(
                    "读取时间：{}   {}",
                    if self.observed.is_empty() {
                        "尚未读取"
                    } else {
                        &self.observed
                    },
                    if self.follow {
                        "跟随最新"
                    } else {
                        "滚动查看"
                    }
                ),
                if self.observed.is_empty() {
                    Style::Muted
                } else {
                    Style::Time {
                        start: "读取时间：".chars().count(),
                        len: self.observed.chars().count(),
                    }
                },
            ),
        ];
        let mut body = Vec::new();
        if !self.error.is_empty() {
            wrapped_rows(&self.error, width, Style::Warning, &mut body);
        }
        if self.lines.is_empty() {
            body.push(line(
                if busy {
                    "正在读取内核日志…"
                } else {
                    "暂无内核日志"
                },
                Style::Muted,
            ));
        }
        for entry in &self.lines {
            let first = body.len();
            wrapped_rows(entry, width, Style::Normal, &mut body);
            let mut remaining = time_prefix_len(entry);
            for row in &mut body[first..] {
                if remaining == 0 {
                    break;
                }
                let len = remaining.min(row.text.chars().count());
                row.style = Style::Time { start: 0, len };
                remaining -= len;
            }
        }
        let viewport = height.saturating_sub(header.len());
        if self.follow {
            self.scroll = body.len().saturating_sub(viewport);
        }
        self.scroll = self.scroll.min(body.len().saturating_sub(viewport));
        header.extend(body.into_iter().skip(self.scroll).take(viewport));
        header.truncate(height);
        header
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recognizes_only_timestamp_prefixes() {
        assert_eq!(time_prefix_len("[  12.345] kernel message"), 10);
        assert_eq!(
            time_prefix_len("2026-12-29T12:34:56,123456+08:00 kernel message"),
            32
        );
        assert_eq!(time_prefix_len("kernel message"), 0);
    }
    #[test]
    fn overlap_handles_append_wrap_and_repeated_lines() {
        let old = ["a", "b", "a", "b"].map(str::to_owned);
        assert_eq!(overlap(&old, &["a", "b", "c"].map(str::to_owned)), 2);
        assert_eq!(overlap(&old, &["x", "y"].map(str::to_owned)), 0);
    }
    #[test]
    fn refreshing_keeps_scroll_and_appends_only_new_lines() {
        let mut form = Form::new();
        form.finish(Ok(Snapshot {
            text: "a\nb\n".into(),
            observed: "now".into(),
        }));
        form.input(Key::Home, 3);
        form.finish(Ok(Snapshot {
            text: "b\nc\n".into(),
            observed: "later".into(),
        }));
        assert_eq!(
            form.lines.iter().map(String::as_str).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert!(!form.follow);
        assert_eq!(form.scroll, 0);
    }
}
