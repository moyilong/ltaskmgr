use super::{Node, Reader, Report, Tone, bytes, failure, tree};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

#[derive(Debug)]
struct Filesystem {
    uuid: String,
    label: String,
    summary: Vec<String>,
    devices: Vec<Device>,
}
#[derive(Debug)]
struct Device {
    id: String,
    size: String,
    used: String,
    path: String,
}

pub(super) fn read(path: &Path, reader: &Reader<'_>) -> Result<Report, String> {
    let output = reader.run(path, &["filesystem", "show", "--raw"])?;
    // filesystem show may return failure alongside information for a degraded FS.
    let mut filesystems = parse_show(&output.stdout)?;
    if !output.success && filesystems.is_empty() {
        return Err(failure("btrfs filesystem show", &output));
    }
    let mut report = Report::default();
    if !output.success {
        report.note(failure("btrfs filesystem show", &output));
    } else if !output.stderr.trim().is_empty() {
        report.note(output.stderr.trim());
    }
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo");
    let mut mounts = HashMap::new();
    match mountinfo {
        Ok(text) => {
            for mount in parse_mounts(&text).into_iter().take(128) {
                // Resolve by filesystem UUID, not mountpoint text or device aliases.
                match reader.run(path, &["filesystem", "show", "--raw", &mount]) {
                    Ok(output) => match parse_show(&output.stdout) {
                        Ok(found) if found.len() == 1 => {
                            let fs = found.into_iter().next().unwrap();
                            mounts.entry(fs.uuid.clone()).or_insert(mount);
                            if !filesystems.iter().any(|f| f.uuid == fs.uuid) {
                                filesystems.push(fs);
                            }
                            if !output.success {
                                report.note(failure("btrfs filesystem show 挂载点", &output));
                            }
                        }
                        _ => report.note(format!(
                            "无法识别挂载点 {mount} 的 Btrfs UUID：{} {}",
                            output.stdout.trim(),
                            output.stderr.trim()
                        )),
                    },
                    Err(error) => report.note(format!("{mount}：{error}")),
                }
            }
        }
        Err(error) => report.note(format!("挂载关系读取失败：{error}")),
    }
    if filesystems.is_empty() {
        report.push("没有检测到 Btrfs 文件系统", Tone::Normal);
        return Ok(report);
    }
    filesystems.sort_by(|a, b| a.uuid.cmp(&b.uuid));
    filesystems.dedup_by(|a, b| a.uuid == b.uuid);
    for fs in filesystems.into_iter().take(128) {
        report.push(
            format!("Btrfs · {}  UUID:{}", fs.label, fs.uuid),
            Tone::Heading,
        );
        for summary in &fs.summary {
            report.push(
                summary,
                if summary.to_ascii_lowercase().contains("missing") {
                    Tone::Warning
                } else {
                    Tone::Normal
                },
            );
        }
        let mut nodes = vec![Node {
            depth: 0,
            text: format!("文件系统 {}", fs.uuid),
            warning: false,
        }];
        nodes.extend(fs.devices.iter().map(|d| Node {
            depth: 1,
            text: format!(
                "devid {}  {}  容量:{}  已分配:{}",
                d.id,
                d.path,
                bytes(&d.size),
                bytes(&d.used)
            ),
            warning: d.path == "missing",
        }));
        tree(&mut report, &nodes);
        let Some(mount) = mounts.get(&fs.uuid) else {
            report.note("无可访问挂载点：RAID profile、设备错误计数、scrub 和子卷详情未读取");
            continue;
        };
        report.push(format!("查询挂载点：{mount}"), Tone::Normal);
        for (title, args, mode) in [
            (
                "RAID / 块组分配（Data、Metadata、System 可使用不同 profile）",
                vec!["filesystem", "usage", mount.as_str()],
                0,
            ),
            (
                "设备错误计数（累计值）",
                vec!["device", "stats", mount.as_str()],
                1,
            ),
            (
                "Scrub 状态 / 错误",
                vec!["scrub", "status", mount.as_str()],
                2,
            ),
            (
                "子卷关系（按 Parent ID，顶层子卷 ID 5）",
                vec!["subvolume", "list", "-a", "-p", "-u", mount.as_str()],
                3,
            ),
        ] {
            report.push(title, Tone::Heading);
            match reader.run(path, &args) {
                Ok(output) if output.success => {
                    if !output.stderr.trim().is_empty() {
                        report.note(output.stderr.trim());
                    }
                    if mode == 3 {
                        match subvolumes(&output.stdout) {
                            Ok(nodes) => tree(&mut report, &nodes),
                            Err(error) => report.note(error),
                        }
                    } else {
                        append_details(&mut report, &output.stdout, mode);
                    }
                }
                Ok(output) => {
                    report.note(failure(&format!("btrfs {}", args[..2].join(" ")), &output))
                }
                Err(error) => report.note(error),
            }
        }
    }
    Ok(report)
}

fn parse_show(input: &str) -> Result<Vec<Filesystem>, String> {
    let mut filesystems: Vec<Filesystem> = Vec::new();
    for line in input.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(label) = line.strip_prefix("Label:") {
            let Some((label, uuid)) = label.rsplit_once("uuid:") else {
                return Err(format!("Btrfs 缺少 UUID：{line}"));
            };
            let uuid = uuid.trim();
            if uuid.len() != 36 || !uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
                return Err(format!("Btrfs UUID 无效：{uuid}"));
            }
            filesystems.push(Filesystem {
                uuid: uuid.into(),
                label: label.trim().into(),
                summary: Vec::new(),
                devices: Vec::new(),
            });
        } else if let Some(fs) = filesystems.last_mut() {
            if line.starts_with("devid ") {
                let Some((head, path)) = line.split_once(" path ") else {
                    return Err(format!("Btrfs 设备路径缺失：{line}"));
                };
                let fields: Vec<_> = head.split_whitespace().collect();
                if fields.len() != 6 || fields[2] != "size" || fields[4] != "used" {
                    return Err(format!("Btrfs 设备行无法识别：{line}"));
                }
                fs.devices.push(Device {
                    id: fields[1].into(),
                    size: fields[3].into(),
                    used: fields[5].into(),
                    path: path.trim().into(),
                });
            } else {
                fs.summary.push(line.into());
            }
        } else {
            return Err(format!("无法识别 btrfs filesystem show 输出：{line}"));
        }
    }
    Ok(filesystems)
}

/// Select one accessible mount per major:minor, preferring a top-level mount.
fn parse_mounts(text: &str) -> Vec<String> {
    let mut devices: BTreeMap<&str, (&str, String)> = BTreeMap::new();
    for line in text.lines() {
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        if right.split_whitespace().next() != Some("btrfs") {
            continue;
        }
        let fields: Vec<_> = left.split_whitespace().collect();
        if fields.len() < 5 {
            continue;
        }
        let path = unescape_mount(fields[4]);
        devices
            .entry(fields[2])
            .and_modify(|value| {
                if fields[3] == "/" {
                    *value = (fields[3], path.clone());
                }
            })
            .or_insert((fields[3], path));
    }
    devices.into_values().map(|(_, path)| path).collect()
}

fn unescape_mount(path: &str) -> String {
    let input = path.as_bytes();
    let mut bytes = Vec::new();
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'\\'
            && i + 3 < input.len()
            && input[i + 1..i + 4]
                .iter()
                .all(|v| (b'0'..=b'7').contains(v))
        {
            let n = ((input[i + 1] - b'0') as u16) * 64
                + ((input[i + 2] - b'0') as u16) * 8
                + (input[i + 3] - b'0') as u16;
            if let Ok(n) = u8::try_from(n) {
                bytes.push(n);
                i += 4;
                continue;
            }
        }
        bytes.push(input[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn append_details(report: &mut Report, text: &str, mode: u8) {
    if text.trim().is_empty() {
        report.note("查询未返回记录，状态未知");
        return;
    }
    for line in text.lines() {
        let warning = if mode == 1 {
            line.split_whitespace()
                .last()
                .and_then(|n| n.parse::<u64>().ok())
                .is_none_or(|n| n != 0)
        } else if mode == 2 {
            let lower = line.to_ascii_lowercase();
            (lower.contains("error")
                && !lower.contains("no errors found")
                && line
                    .split(|c: char| !c.is_ascii_digit())
                    .filter_map(|n| n.parse::<u64>().ok())
                    .any(|n| n != 0))
                || lower.contains("aborted")
                || lower.contains("interrupted")
        } else {
            line.to_ascii_lowercase().contains("missing")
        };
        report.push(line, if warning { Tone::Warning } else { Tone::Normal });
    }
}

fn subvolumes(input: &str) -> Result<Vec<Node>, String> {
    let mut entries = BTreeMap::new();
    for line in input.lines().filter(|l| !l.trim().is_empty()) {
        let Some((head, path)) = line.split_once(" path ") else {
            return Err(format!("无法识别子卷路径：{line}"));
        };
        let fields: Vec<_> = head.split_whitespace().collect();
        let value = |key| {
            fields
                .iter()
                .position(|v| *v == key)
                .and_then(|i| fields.get(i + 1))
                .copied()
        };
        let id = value("ID")
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or_else(|| format!("子卷缺少 ID：{line}"))?;
        let parent = value("parent")
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or_else(|| format!("子卷缺少 Parent ID：{line}"))?;
        let uuid = value("uuid").unwrap_or("—");
        if entries
            .insert(
                id,
                (
                    parent,
                    format!("ID {id}  {path}  Parent:{parent}  UUID:{uuid}"),
                ),
            )
            .is_some()
        {
            return Err(format!("重复子卷 ID：{id}"));
        }
    }
    let mut nodes = vec![Node {
        depth: 0,
        text: "顶层子卷 ID 5".into(),
        warning: false,
    }];
    if entries.len() > 8192 {
        return Err("子卷超过 8192 条，本轮未展开层级".into());
    }
    let mut children: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for (id, (parent, _)) in &entries {
        children.entry(*parent).or_default().push(*id);
    }
    let mut seen = HashSet::new();
    let mut stack: Vec<_> = entries
        .iter()
        .rev()
        .filter(|(_, (parent, _))| *parent == 5 || !entries.contains_key(parent))
        .map(|(id, _)| (*id, 1))
        .collect();
    loop {
        while let Some((id, depth)) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let (parent, text) = &entries[&id];
            let missing = *parent != 5 && !entries.contains_key(parent);
            nodes.push(Node {
                depth,
                text: if missing {
                    format!("{text}  [父子卷不可见]")
                } else {
                    text.clone()
                },
                warning: missing,
            });
            if let Some(children) = children.get(&id) {
                stack.extend(children.iter().rev().map(|child| (*child, depth + 1)));
            }
        }
        let Some(id) = entries.keys().find(|id| !seen.contains(id)).copied() else {
            break;
        };
        nodes.push(Node {
            depth: 1,
            text: format!("子卷关系异常：ID {id} 的父链存在循环"),
            warning: true,
        });
        stack.push((id, 2));
    }
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;
    const SHOW: &str = "Label: 'data pool'  uuid: 01234567-89ab-cdef-0123-456789abcdef\n\tTotal devices 3 FS bytes used 1024\n\tdevid    1 size 1073741824 used 65536 path /dev/disk/a disk\n\tdevid    2 size 1073741824 used 65536 path missing\n\t*** Some devices missing\n";
    #[test]
    fn filesystem_identity_devices_and_missing_members() {
        let fs = parse_show(SHOW).unwrap();
        assert_eq!(fs.len(), 1);
        assert_eq!(fs[0].devices[0].path, "/dev/disk/a disk");
        assert_eq!(fs[0].devices[1].path, "missing");
        assert!(fs[0].summary.iter().any(|s| s.contains("missing")));
        assert!(parse_show("permission denied").is_err());
        assert!(parse_show("Label: none uuid: bad").is_err());
        assert!(parse_show("").unwrap().is_empty());
    }
    #[test]
    fn mounts_deduplicate_and_decode_spaces_once() {
        let mounts = parse_mounts(
            "1 0 0:42 /@ /home rw - btrfs /dev/sda rw\n2 0 0:42 / /mnt/my\\040pool rw - btrfs /dev/sdb rw\n3 0 0:43 / /mnt/other rw - btrfs /dev/sdc rw\n4 0 8:1 / /ext rw - ext4 /dev/sdd rw",
        );
        assert_eq!(mounts, ["/mnt/my pool", "/mnt/other"]);
        assert_eq!(unescape_mount(r"/mnt/\134040"), r"/mnt/\040");
    }
    #[test]
    fn subvolume_parent_ids_not_path_or_snapshot_origin_determine_tree() {
        let nodes = subvolumes("ID 258 gen 10 parent 256 top level 256 uuid c path @/nested name\nID 256 gen 12 parent 5 top level 5 uuid a path @\nID 257 gen 13 parent 5 top level 5 uuid b path snapshots/@backup\nID 260 gen 2 parent 999 top level 999 uuid d path orphan\n").unwrap();
        assert_eq!(
            nodes.iter().map(|n| n.depth).collect::<Vec<_>>(),
            [0, 1, 2, 1, 1]
        );
        assert!(nodes[2].text.contains("nested name"));
        assert!(nodes[4].warning);
        let cycle =
            subvolumes("ID 256 parent 257 uuid a path a\nID 257 parent 256 uuid b path b").unwrap();
        assert!(cycle.iter().any(|n| n.warning));
        assert_eq!(cycle.iter().filter(|n| n.text.contains("UUID:")).count(), 2);
        assert!(subvolumes("ID 256 gen 1 path broken").is_err());
    }
    #[test]
    fn profiles_and_errors_stay_distinct() {
        let mut report = Report::default();
        append_details(
            &mut report,
            "Data,RAID1: Size:2.00GiB, Used:1.00GiB\n   /dev/sda 2.00GiB\nMetadata,DUP: Size:256.00MiB\nSystem,RAID1C3: Size:32.00MiB",
            0,
        );
        append_details(
            &mut report,
            "[/dev/sda].read_io_errs 0\n[/dev/sdb].corruption_errs 12",
            1,
        );
        append_details(
            &mut report,
            "Error summary: no errors found\n  uncorrectable_errors: 2",
            2,
        );
        assert!(report.rows.iter().any(|r| r.text.contains("Metadata,DUP")));
        assert_eq!(
            report
                .rows
                .iter()
                .filter(|r| r.tone == Tone::Warning)
                .count(),
            2
        );
    }
}
