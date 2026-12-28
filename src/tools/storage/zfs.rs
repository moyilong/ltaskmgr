use super::{Node, Reader, Report, Tone, bytes, failure, tree};
use std::path::Path;

pub(super) fn read(zpool: &Path, zfs: &Path, reader: &Reader<'_>) -> Result<Report, String> {
    let output = reader.run(zpool, &["status", "-P", "-v"])?;
    if !output.success {
        return Err(failure("zpool status", &output));
    }
    let mut report = parse_status(&format!("{}\n{}", output.stdout, output.stderr))?;
    report.push(
        "数据集 / 卷层级（使用池空间，不固定属于某个 vdev）",
        Tone::Heading,
    );
    match reader.run(
        zfs,
        &[
            "list",
            "-H",
            "-p",
            "-t",
            "filesystem,volume",
            "-o",
            "name,type,used,avail,refer,mountpoint",
        ],
    ) {
        Ok(output) if output.success => match parse_datasets(&output.stdout) {
            Ok(nodes) => tree(&mut report, &nodes),
            Err(error) => report.note(error),
        },
        Ok(output) => report.note(failure("zfs list", &output)),
        Err(error) => report.note(error),
    }
    Ok(report)
}

fn parse_status(input: &str) -> Result<Report, String> {
    if input.trim() == "no pools available" {
        let mut report = Report::default();
        report.push("没有已导入的 ZFS 池", Tone::Normal);
        return Ok(report);
    }
    let mut report = Report::default();
    let mut nodes = Vec::new();
    let mut indents: Vec<usize> = Vec::new();
    let mut config = false;
    let mut errors = false;
    let mut pools = 0;
    for line in input.lines() {
        let expanded = expand_tabs(line);
        let text = expanded.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(name) = text.strip_prefix("pool:") {
            pool_tree(&mut report, &nodes);
            nodes.clear();
            indents.clear();
            config = false;
            errors = false;
            if pools > 0 {
                report.push("", Tone::Normal);
            }
            pools += 1;
            report.push(format!("ZFS 池 · {}", name.trim()), Tone::Heading);
        } else if text == "config:" {
            config = true;
            report.push(
                "vdev / RAID / 设备关系 · READ / WRITE / CKSUM 为错误计数",
                Tone::Heading,
            );
        } else if text.starts_with("errors:") {
            pool_tree(&mut report, &nodes);
            nodes.clear();
            config = false;
            errors = !text.contains("No known data errors");
            report.push(text, if errors { Tone::Warning } else { Tone::Normal });
        } else if config {
            if text.starts_with("NAME") && text.contains("STATE") {
                continue;
            }
            let indent = expanded.len() - expanded.trim_start().len();
            while indents.last().is_some_and(|i| *i > indent) {
                indents.pop();
            }
            if indents.last() != Some(&indent) {
                indents.push(indent);
            }
            let fields: Vec<_> = text.split_whitespace().collect();
            let state = fields.iter().position(|s| {
                matches!(
                    *s,
                    "ONLINE"
                        | "DEGRADED"
                        | "FAULTED"
                        | "OFFLINE"
                        | "UNAVAIL"
                        | "REMOVED"
                        | "AVAIL"
                        | "INUSE"
                        | "SUSPENDED"
                )
            });
            let (label, warning) = if let Some(index) = state {
                let name = fields[..index].join(" ");
                let status = fields[index];
                let counters = &fields[index + 1..];
                let has_counters = counters.len() >= 3
                    && counters[..3]
                        .iter()
                        .all(|v| v.starts_with(|c: char| c.is_ascii_digit()) || *v == "-");
                let mut label = format!("{name}  [{status}]");
                let mut warning = !matches!(status, "ONLINE" | "AVAIL" | "INUSE");
                if has_counters {
                    label.push_str(&format!(
                        "  READ:{}  WRITE:{}  CKSUM:{}",
                        counters[0], counters[1], counters[2]
                    ));
                    warning |= counters[..3].iter().any(|v| !matches!(*v, "0" | "-"));
                    if counters.len() > 3 {
                        label.push_str(&format!("  {}", counters[3..].join(" ")));
                    }
                } else if !counters.is_empty() {
                    label.push_str(&format!("  {}", counters.join(" ")));
                }
                (label, warning)
            } else {
                (text.into(), false)
            };
            nodes.push(Node {
                depth: indents.len() - 1,
                text: label,
                warning,
            });
        } else {
            let warning = errors
                || text.starts_with("status:")
                || text.starts_with("action:")
                || (text.starts_with("state:") && !text.ends_with("ONLINE"));
            report.push(text, if warning { Tone::Warning } else { Tone::Normal });
        }
    }
    pool_tree(&mut report, &nodes);
    if pools == 0 {
        return Err(format!("无法识别 zpool status 输出：{}", input.trim()));
    }
    Ok(report)
}

fn pool_tree(report: &mut Report, nodes: &[Node]) {
    // zpool prints allocation classes at the same indentation as the pool;
    // they still belong to that pool, not to a separate root.
    let mut in_class = false;
    let nodes: Vec<_> = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            if index > 0 && node.depth == 0 {
                in_class = true;
            }
            Node {
                depth: node.depth + usize::from(in_class),
                text: node.text.clone(),
                warning: node.warning,
            }
        })
        .collect();
    tree(report, &nodes);
}

fn expand_tabs(line: &str) -> String {
    let mut out = String::new();
    let mut column = 0;
    for c in line.chars() {
        if c == '\t' {
            let n = 8 - column % 8;
            out.push_str(&" ".repeat(n));
            column += n;
        } else {
            out.push(c);
            column += 1;
        }
    }
    out
}

fn parse_datasets(input: &str) -> Result<Vec<Node>, String> {
    let mut rows = Vec::new();
    for line in input.lines().filter(|l| !l.trim().is_empty()) {
        let parts: Vec<_> = line.split('\t').collect();
        if parts.len() != 6 {
            return Err(format!("无法识别 zfs list 行：{line}"));
        }
        rows.push(parts);
    }
    if rows.len() > 8192 {
        return Err("数据集超过 8192 条，本轮未展开层级".into());
    }
    rows.sort_by(|a, b| a[0].split('/').cmp(b[0].split('/')));
    let names: std::collections::HashSet<_> = rows.iter().map(|r| r[0]).collect();
    Ok(rows
        .iter()
        .map(|r| {
            let depth = r[0]
                .match_indices('/')
                .filter(|(index, _)| names.contains(&r[0][..*index]))
                .count();
            Node {
                depth,
                text: format!(
                    "{} [{}]  已用:{}  可用:{}  引用:{}  挂载:{}",
                    r[0],
                    r[1],
                    bytes(r[2]),
                    bytes(r[3]),
                    bytes(r[4]),
                    r[5]
                ),
                warning: false,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn backend_only_issues_read_only_status_and_list_commands() {
        use std::{
            os::unix::fs::PermissionsExt,
            sync::atomic::AtomicBool,
            time::{Instant, SystemTime, UNIX_EPOCH},
        };
        let dir = std::env::temp_dir().join(format!(
            "ltaskmgr-zfs-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let zpool = dir.join("zpool fixture");
        let zfs = dir.join("zfs fixture");
        struct Cleanup(std::path::PathBuf, std::path::PathBuf, std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
                let _ = std::fs::remove_file(&self.1);
                let _ = std::fs::remove_dir(&self.2);
            }
        }
        let _cleanup = Cleanup(zpool.clone(), zfs.clone(), dir);
        std::fs::write(&zpool, "#!/bin/sh\n[ \"$*\" = 'status -P -v' ] || exit 99\nprintf '  pool: tank\\n state: ONLINE\\nconfig:\\n NAME STATE READ WRITE CKSUM\\n tank ONLINE 0 0 0\\n   /dev/a ONLINE 0 0 0\\nerrors: No known data errors\\n'\n").unwrap();
        std::fs::write(&zfs, "#!/bin/sh\n[ \"$*\" = 'list -H -p -t filesystem,volume -o name,type,used,avail,refer,mountpoint' ] || exit 99\nprintf 'tank\\tfilesystem\\t1024\\t2048\\t1024\\t/tank\\n'\n").unwrap();
        for path in [&zpool, &zfs] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let stop = AtomicBool::new(false);
        let reader = Reader {
            stop: &stop,
            started: Instant::now(),
        };
        let report = read(&zpool, &zfs, &reader).unwrap();
        assert!(report.rows.iter().any(|r| r.text.contains("/dev/a")));
        assert!(report.rows.iter().any(|r| r.text.contains("1.00 KiB")));
        assert!(report.rows.iter().all(|r| r.tone != Tone::Warning));
    }
    #[test]
    fn pool_topology_preserves_raid_classes_and_faults() {
        let input = "  pool: tank\n state: DEGRADED\nstatus: One device is unavailable.\n  scan: scrub repaired 0B with 1 errors\nconfig:\n\n\tNAME STATE READ WRITE CKSUM\n\ttank DEGRADED 0 0 0\n\t  raidz2-0 DEGRADED 0 0 0\n\t    /dev/disk/by-id/a ONLINE 0 0 2\n\t    /dev/disk/by-id/b UNAVAIL 0 0 0 was /dev/sdb\n\tlogs\n\t  mirror-1 ONLINE 0 0 0\n\t    /dev/sdc ONLINE 0 0 0\n\tspares\n\t  /dev/sdd AVAIL\n\nerrors: Permanent errors have been detected in the following files:\n        tank/data:<0x123>\n\n  pool: backup\n state: ONLINE\nconfig:\n\tNAME STATE READ WRITE CKSUM\n\tbackup ONLINE 0 0 0\n\t  /dev/sde ONLINE 0 0 0\nerrors: No known data errors\n";
        let report = parse_status(input).unwrap();
        let text: Vec<_> = report.rows.iter().map(|r| r.text.as_str()).collect();
        assert!(text.iter().any(|l| l.contains("├─ raidz2-0")));
        assert!(
            text.iter()
                .any(|l| l.contains("├─ /dev/disk/by-id/a") && l.contains("CKSUM:2"))
        );
        assert!(text.iter().any(|l| l.starts_with("├─ logs")));
        assert!(text.iter().any(|l| l.starts_with("└─ spares")));
        assert!(text.iter().any(|l| l.contains("└─ /dev/sdd")));
        assert!(
            report
                .rows
                .iter()
                .any(|r| r.text.contains("tank/data:<0x123>") && r.tone == Tone::Warning)
        );
        assert!(
            report
                .rows
                .iter()
                .any(|r| r.text.contains("CKSUM:2") && r.tone == Tone::Warning)
        );
        assert!(parse_status("permission denied").is_err());
        assert!(parse_status("no pools available").is_ok());
    }
    #[test]
    fn datasets_have_their_own_hierarchy_and_scaled_sizes() {
        let nodes = parse_datasets("tank/vol\tvolume\t1073741824\t2048\t1024\t-\ntank\tfilesystem\t4096\t8192\t1024\t/tank\ntank/data\tfilesystem\t1024\t8192\t1024\t/mnt/my data\n").unwrap();
        assert_eq!(nodes.iter().map(|n| n.depth).collect::<Vec<_>>(), [0, 1, 1]);
        assert!(nodes[1].text.contains("/mnt/my data"));
        assert!(nodes[2].text.contains("1.00 GiB"));
        assert!(parse_datasets("tank filesystem").is_err());
        let nodes = parse_datasets("tank\tfilesystem\t0\t0\t0\t/tank\ntank/a\tfilesystem\t0\t0\t0\t-\ntank/a-b\tfilesystem\t0\t0\t0\t-\ntank/a/x\tfilesystem\t0\t0\t0\t-\n").unwrap();
        assert!(nodes[2].text.starts_with("tank/a/x "));
        assert_eq!(nodes[2].depth, 2);
    }
}
