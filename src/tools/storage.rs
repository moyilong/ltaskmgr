//! Read-only storage tool backends. Never import pools, mount volumes or reset counters.
mod btrfs;
mod mdadm;
mod zfs;

use super::command::{self, Output};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub enum Backend {
    Zfs { zpool: PathBuf, zfs: PathBuf },
    Btrfs(PathBuf),
    Mdadm(PathBuf),
}

impl Backend {
    pub fn zfs() -> Option<Self> {
        Some(Self::Zfs {
            zpool: command::find("zpool")?,
            zfs: command::find("zfs")?,
        })
    }
    pub fn btrfs() -> Option<Self> {
        // btrfs-progs requires the Linux filesystem/ioctl interfaces.
        if cfg!(target_os = "linux") {
            command::find("btrfs").map(Self::Btrfs)
        } else {
            None
        }
    }
    pub fn mdadm() -> Option<Self> {
        if cfg!(target_os = "linux") {
            command::find("mdadm").map(Self::Mdadm)
        } else {
            None
        }
    }
    pub fn read(&self, stop: &AtomicBool) -> Result<Report, String> {
        let reader = Reader {
            stop,
            started: Instant::now(),
        };
        match self {
            Self::Zfs { zpool, zfs } => zfs::read(zpool, zfs, &reader),
            Self::Btrfs(path) => btrfs::read(path, &reader),
            Self::Mdadm(path) => mdadm::read(path, &reader),
        }
    }
}

struct Reader<'a> {
    stop: &'a AtomicBool,
    started: Instant,
}
impl Reader<'_> {
    fn run(&self, path: &Path, args: &[&str]) -> Result<Output, String> {
        if self.started.elapsed() > Duration::from_secs(30) {
            return Err("本轮存储查询超过 30 秒，剩余详情未读取".into());
        }
        command::command(path, args, self.stop)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Normal,
    Warning,
}
#[derive(Debug)]
pub struct Row {
    pub text: String,
    pub tone: Tone,
}
#[derive(Debug, Default)]
pub struct Report {
    pub rows: Vec<Row>,
}
impl Report {
    fn push(&mut self, text: impl Into<String>, tone: Tone) {
        self.rows.push(Row {
            text: text.into(),
            tone,
        });
    }
    fn note(&mut self, text: impl Into<String>) {
        self.push(text, Tone::Warning);
    }
}

/// A preorder tree with explicit depth; preserve intermediate RAID/class nodes.
#[derive(Debug)]
struct Node {
    depth: usize,
    text: String,
    warning: bool,
}
fn tree(report: &mut Report, nodes: &[Node]) {
    let mut last_sibling = vec![false; nodes.len()];
    let mut next = Vec::<usize>::new();
    for (index, node) in nodes.iter().enumerate().rev() {
        while next.last().is_some_and(|i| nodes[*i].depth > node.depth) {
            next.pop();
        }
        last_sibling[index] = next.last().is_none_or(|i| nodes[*i].depth < node.depth);
        next.push(index);
    }
    let mut lasts = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        let depth = node.depth.min(64);
        let last = last_sibling[index];
        lasts.resize(depth + 1, false);
        lasts[depth] = last;
        let mut prefix = String::new();
        if depth > 0 {
            for ancestor_last in lasts.iter().take(depth).skip(1) {
                prefix.push_str(if *ancestor_last { "   " } else { "│  " });
            }
            prefix.push_str(if last { "└─ " } else { "├─ " });
        }
        report.push(
            format!(
                "{prefix}{}{}",
                if node.depth > 64 {
                    "[…深层关系] "
                } else {
                    ""
                },
                node.text
            ),
            if node.warning {
                Tone::Warning
            } else {
                Tone::Normal
            },
        );
    }
}

fn bytes(value: &str) -> String {
    let Ok(mut size) = value.parse::<f64>() else {
        return value.into();
    };
    let units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let mut unit = 0;
    while size >= 1024.0 && unit < units.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{size:.0} B")
    } else {
        format!("{size:.2} {}", units[unit])
    }
}

fn failure(command: &str, output: &Output) -> String {
    format!(
        "{command} 读取失败：{} {}",
        output.stderr.trim(),
        output.stdout.trim()
    )
}
