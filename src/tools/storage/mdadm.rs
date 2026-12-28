use super::{Node, Reader, Report, Tone, failure, tree};
use std::{collections::HashSet, path::Path};

#[derive(Debug)]
struct Array {
    name: String,
    status: String,
    members: Vec<Member>,
    details: Vec<String>,
}
#[derive(Debug)]
struct Member {
    name: String,
    slot: String,
    flags: String,
}

pub(super) fn read(path: &Path, reader: &Reader<'_>) -> Result<Report, String> {
    let text = std::fs::read_to_string("/proc/mdstat")
        .map_err(|e| format!("无法读取 /proc/mdstat：{e}"))?;
    let arrays = parse_mdstat(&text)?;
    let mut report = Report::default();
    if arrays.is_empty() {
        report.push("没有检测到 Linux MD 阵列", Tone::Normal);
        return Ok(report);
    }
    report.push("Linux MD / RAID / 成员关系", Tone::Heading);
    tree(&mut report, &topology(&arrays));
    for array in &arrays {
        report.push(
            format!("/dev/{} · 阵列状态与同步进度", array.name),
            Tone::Heading,
        );
        for detail in &array.details {
            report.push(
                detail,
                if detail.contains('_') || detail.contains("(F)") {
                    Tone::Warning
                } else {
                    Tone::Normal
                },
            );
        }
        let sysfs = Path::new("/sys/class/block").join(&array.name).join("md");
        for (attribute, label) in [
            ("level", "RAID 级别"),
            ("array_state", "阵列状态"),
            ("raid_disks", "配置成员数"),
            ("degraded", "缺失成员数"),
            ("metadata_version", "元数据格式 / 容器"),
            ("sync_action", "同步操作"),
            ("sync_completed", "同步扇区 已完成 / 总数"),
            ("mismatch_cnt", "上次校验不一致扇区数"),
        ] {
            match std::fs::read_to_string(sysfs.join(attribute)) {
                Ok(value) => {
                    let value = value.trim();
                    let warning = matches!(attribute, "degraded" | "mismatch_cnt")
                        && value.parse::<u64>().is_ok_and(|n| n > 0);
                    report.push(
                        format!("{label}：{value}"),
                        if warning { Tone::Warning } else { Tone::Normal },
                    );
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => report.note(format!("{label} 未读取：{error}")),
            }
        }
        for member in &array.members {
            let device = sysfs.join(format!("dev-{}", member.name));
            for attribute in ["state", "errors"] {
                match std::fs::read_to_string(device.join(attribute)) {
                    Ok(value) => {
                        let value = value.trim();
                        let warning = value.contains("faulty")
                            || value.contains("blocked")
                            || (attribute == "errors" && value.parse::<u64>().is_ok_and(|n| n > 0));
                        report.push(
                            format!("{} · {attribute}: {value}", member.name),
                            if warning { Tone::Warning } else { Tone::Normal },
                        );
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        report.note(format!("{} · {attribute} 未读取：{error}", member.name))
                    }
                }
            }
        }
        let device = format!("/dev/{}", array.name);
        report.push("mdadm 详情 / 成员槽位", Tone::Heading);
        match reader.run(path, &["--detail", &device]) {
            Ok(output) => {
                if !output.stdout.trim().is_empty() {
                    append_detail(&mut report, &output.stdout);
                }
                if !output.success {
                    report.note(failure("mdadm --detail", &output));
                } else if !output.stderr.trim().is_empty() {
                    report.note(output.stderr.trim());
                } else if output.stdout.trim().is_empty() {
                    report.note("mdadm 没有返回详情，状态未知");
                }
            }
            Err(error) => report.note(error),
        }
    }
    Ok(report)
}

fn parse_mdstat(input: &str) -> Result<Vec<Array>, String> {
    let mut arrays: Vec<Array> = Vec::new();
    let mut recognized = false;
    for line in input.lines() {
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if text.starts_with("Personalities :") || text.starts_with("unused devices:") {
            recognized = true;
            continue;
        }
        if !line.starts_with(char::is_whitespace) {
            let Some((name, rest)) = text.split_once(" : ") else {
                return Err(format!("无法识别 MD 阵列：{text}"));
            };
            if !name.starts_with("md")
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                return Err(format!("MD 阵列名称无效：{name}"));
            }
            let mut status = Vec::new();
            let mut members = Vec::new();
            for field in rest.split_whitespace() {
                if let Some((name, tail)) = field.split_once('[') {
                    let Some((slot, flags)) = tail.split_once(']') else {
                        return Err(format!("MD 成员槽位无效：{field}"));
                    };
                    if !name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                    {
                        return Err(format!("MD 成员名称无效：{name}"));
                    }
                    members.push(Member {
                        name: name.into(),
                        slot: slot.into(),
                        flags: flags.into(),
                    });
                } else {
                    status.push(field);
                }
            }
            arrays.push(Array {
                name: name.into(),
                status: status.join(" "),
                members,
                details: Vec::new(),
            });
            if arrays.len() > 128 {
                return Err("MD 阵列超过 128 个，本轮未展开".into());
            }
            recognized = true;
        } else if let Some(array) = arrays.last_mut() {
            array.details.push(text.into());
        } else {
            return Err(format!("MD 状态缺少阵列名称：{text}"));
        }
    }
    if !recognized {
        return Err("/proc/mdstat 未返回可识别的状态".into());
    }
    Ok(arrays)
}

fn topology(arrays: &[Array]) -> Vec<Node> {
    enum Task<'a> {
        Array(usize, usize, Option<&'a Member>),
        Device(&'a Member, usize),
    }
    let referenced: HashSet<_> = arrays
        .iter()
        .flat_map(|a| a.members.iter().map(|m| m.name.as_str()))
        .collect();
    let mut stack: Vec<_> = arrays
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, a)| !referenced.contains(a.name.as_str()))
        .map(|(i, _)| Task::Array(i, 0, None))
        .collect();
    let mut seen = HashSet::new();
    let mut nodes = Vec::new();
    loop {
        while let Some(task) = stack.pop() {
            let (index, depth, member) = match task {
                Task::Device(member, depth) => {
                    nodes.push(Node {
                        depth,
                        text: format!(
                            "/dev/{}  槽位:{} {}",
                            member.name, member.slot, member.flags
                        ),
                        warning: member.flags.contains("(F)"),
                    });
                    continue;
                }
                Task::Array(index, depth, member) => (index, depth, member),
            };
            let array = &arrays[index];
            if !seen.insert(index) {
                nodes.push(Node {
                    depth,
                    text: format!("/dev/{} [重复 / 循环引用]", array.name),
                    warning: true,
                });
                continue;
            }
            nodes.push(Node {
                depth,
                text: format!(
                    "/dev/{} [{}]{}",
                    array.name,
                    array.status,
                    member
                        .map(|m| format!(" 槽位:{} {}", m.slot, m.flags))
                        .unwrap_or_default()
                ),
                warning: array.status.contains("inactive")
                    || array.details.iter().any(|d| d.contains('_'))
                    || member.is_some_and(|m| m.flags.contains("(F)")),
            });
            for member in array.members.iter().rev() {
                if let Some(index) = arrays.iter().position(|a| a.name == member.name) {
                    stack.push(Task::Array(index, depth + 1, Some(member)));
                } else {
                    stack.push(Task::Device(member, depth + 1));
                }
            }
        }
        let Some(index) = (0..arrays.len()).find(|i| !seen.contains(i)) else {
            break;
        };
        stack.push(Task::Array(index, 0, None));
    }
    nodes
}

fn append_detail(report: &mut Report, input: &str) {
    for line in input.lines() {
        let lower = line.to_ascii_lowercase();
        let warning = lower.contains("degraded")
            || lower.contains("faulty")
            || lower.contains("removed")
            || (lower.contains("failed devices")
                && line
                    .rsplit(':')
                    .next()
                    .and_then(|n| n.trim().parse::<u64>().ok())
                    .is_some_and(|n| n > 0));
        report.push(line, if warning { Tone::Warning } else { Tone::Normal });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raid_degradation_members_and_rebuild_progress() {
        let arrays = parse_mdstat("Personalities : [raid1] [raid10]\nmd0 : active raid1 sda1[0] sdb1[1](F) sdc1[2](S)\n      976 blocks super 1.2 [2/1] [U_]\n      [==>..................]  recovery = 12.5% (122/976) finish=1.2min speed=10K/sec\nmd127 : inactive sdd[0](S)\n      100 blocks super external:imsm\nunused devices: <none>\n").unwrap();
        assert_eq!(arrays.len(), 2);
        assert_eq!(arrays[0].members[1].flags, "(F)");
        assert!(arrays[0].details[1].contains("recovery = 12.5%"));
        let nodes = topology(&arrays);
        assert!(nodes.iter().any(|n| n.text.contains("sdb1") && n.warning));
        assert!(nodes[0].warning);
        assert!(
            parse_mdstat("Personalities :\nunused devices: <none>\n")
                .unwrap()
                .is_empty()
        );
        assert!(parse_mdstat("md/../../x : active raid1 sda[0]").is_err());
        assert!(parse_mdstat("").is_err());
    }
    #[test]
    fn stacked_arrays_and_cycles_are_bounded() {
        let arrays = parse_mdstat("md0 : active raid0 md1[0] md2[1]\nmd1 : active raid1 sda[0] sdb[1]\nmd2 : active raid1 sdc[0] sdd[1]\n").unwrap();
        let nodes = topology(&arrays);
        assert_eq!(
            nodes.iter().find(|n| n.text.contains("sda")).unwrap().depth,
            2
        );
        let cyclic =
            parse_mdstat("md0 : active raid1 md1[0]\nmd1 : active raid1 md0[0]\n").unwrap();
        assert!(topology(&cyclic).iter().any(|n| n.text.contains("循环")));
        let mut report = Report::default();
        append_detail(
            &mut report,
            "State : clean, degraded\nFailed Devices : 1\n  1  0  0  1 removed\n",
        );
        assert!(report.rows.iter().all(|r| r.tone == Tone::Warning));
    }
}
