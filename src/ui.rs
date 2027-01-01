use crate::{
    collector::{Action, Command},
    model::{Disk, History, Identity, Process, Snapshot, bytes, percent, speed},
    terminal::Key,
};
use std::{
    cmp::Ordering,
    collections::HashSet,
    io::{self, Write},
    time::Duration,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Copy, Debug)]
pub enum ProcessColor {
    Running,
    Sleeping,
    Idle,
    Stopped,
    Blocked,
    Tracing,
    Defunct,
    Unknown,
}

impl ProcessColor {
    fn ansi(self, selected: bool) -> &'static str {
        // Selection adds a blue background and bold text while retaining the
        // status foreground, including for zombie/stopped processes.
        let colors = match self {
            Self::Running => ["\x1b[0;92m", "\x1b[0;1;44;92m"],
            Self::Sleeping => ["\x1b[0;94m", "\x1b[0;1;44;94m"],
            Self::Idle => ["\x1b[0;90m", "\x1b[0;1;44;90m"],
            Self::Stopped => ["\x1b[0;93m", "\x1b[0;1;44;93m"],
            Self::Blocked => ["\x1b[0;96m", "\x1b[0;1;44;96m"],
            Self::Tracing => ["\x1b[0;95m", "\x1b[0;1;44;95m"],
            Self::Defunct => ["\x1b[0;91m", "\x1b[0;1;44;91m"],
            Self::Unknown => ["\x1b[0;37m", "\x1b[0;1;44;37m"],
        };
        colors[usize::from(selected)]
    }
}

fn process_style(status: &str, selected: bool) -> Style {
    let color = match status {
        "Runnable" | "Running" | "Waking" => ProcessColor::Running,
        "Sleeping" => ProcessColor::Sleeping,
        "Idle" => ProcessColor::Idle,
        "Stopped" | "Parked" => ProcessColor::Stopped,
        "UninterruptibleDiskSleep" | "LockBlocked" => ProcessColor::Blocked,
        "Tracing" => ProcessColor::Tracing,
        "Zombie" | "Dead" | "Wakekill" => ProcessColor::Defunct,
        _ => ProcessColor::Unknown,
    };
    Style::Process { color, selected }
}

#[derive(Clone, Copy, Debug)]
pub enum Style {
    Normal,
    Muted,
    Accent,
    Purple,
    Header,
    Selected,
    Warning,
    Critical,
    Time { start: usize, len: usize },
    Tabs { start: usize, len: usize },
    Process { color: ProcessColor, selected: bool },
}
impl Style {
    fn ansi(self) -> &'static str {
        match self {
            Self::Normal => "\x1b[0;97m",
            Self::Muted => "\x1b[0;97m",
            Self::Accent => "\x1b[0;97m",
            Self::Purple => "\x1b[0;95m",
            Self::Header => "\x1b[1;96m",
            Self::Selected => "\x1b[30;106m",
            Self::Warning => "\x1b[0;93m",
            Self::Critical => "\x1b[1;97;41m",
            Self::Time { .. } => "\x1b[0;97m",
            Self::Tabs { .. } => "\x1b[0;97;40m",
            Self::Process { color, selected } => color.ansi(selected),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    pub style: Style,
}
fn line(text: impl Into<String>, style: Style) -> Line {
    Line {
        text: text.into(),
        style,
    }
}

fn nvme_parent_name(name: &str) -> Option<&str> {
    let (parent, partition) = name.rsplit_once('p')?;
    let rest = parent.strip_prefix("/dev/nvme")?;
    let (controller, namespace) = rest.split_once('n')?;
    if [controller, namespace, partition]
        .iter()
        .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        Some(parent)
    } else {
        None
    }
}

fn disk_display_order(disks: &[Disk]) -> Vec<(usize, &'static str)> {
    let mut order = Vec::with_capacity(disks.len());
    for (index, disk) in disks.iter().enumerate() {
        if nvme_parent_name(&disk.name)
            .is_some_and(|parent| disks.iter().any(|candidate| candidate.name == parent))
        {
            continue;
        }
        order.push((index, ""));
        let children: Vec<_> = disks
            .iter()
            .enumerate()
            .filter_map(|(child_index, child)| {
                (nvme_parent_name(&child.name) == Some(disk.name.as_str())).then_some(child_index)
            })
            .collect();
        for (position, child_index) in children.iter().enumerate() {
            order.push((
                *child_index,
                if position + 1 == children.len() {
                    "  └─ "
                } else {
                    "  ├─ "
                },
            ));
        }
    }
    order
}

fn disk_is_partition(disk: &Disk, disks: &[Disk]) -> bool {
    nvme_parent_name(&disk.name).is_some()
        || disks.iter().any(|parent| {
            let Some(suffix) = disk.name.strip_prefix(&parent.name) else {
                return false;
            };
            let suffix = suffix.strip_prefix('p').unwrap_or(suffix);
            !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn smart_matches_disk(smart_path: &str, disk_name: &str) -> bool {
    if smart_path == disk_name {
        return true;
    }
    smart_path.starts_with("/dev/nvme")
        && disk_name
            .strip_prefix(smart_path)
            .and_then(|suffix| suffix.strip_prefix('n'))
            .is_some_and(|namespace| {
                !namespace.is_empty() && namespace.bytes().all(|byte| byte.is_ascii_digit())
            })
}

fn disk_choices(data: &Snapshot) -> Vec<String> {
    let mut choices: Vec<_> = data
        .disks
        .iter()
        .filter(|disk| !disk_is_partition(disk, &data.disks))
        .map(|disk| disk.name.clone())
        .collect();
    for smart in &data.smart.devices {
        if !data
            .disks
            .iter()
            .any(|disk| smart_matches_disk(&smart.path, &disk.name))
            && !choices.contains(&smart.path)
        {
            choices.push(smart.path.clone());
        }
    }
    choices
}

pub fn fit(text: &str, width: usize) -> String {
    let mut output = String::new();
    let mut used = 0;
    for c in text.chars().filter(|c| !c.is_control()) {
        let size = c.width().unwrap_or(0);
        if used + size > width {
            break;
        }
        output.push(c);
        used += size;
    }
    output.extend(std::iter::repeat_n(' ', width - used));
    output
}

fn styled_text(row: &Line, width: usize) -> String {
    let fitted = fit(&row.text, width);
    if let Style::Time { start, len } | Style::Tabs { start, len } = row.style {
        let mut output = String::new();
        let end = start.saturating_add(len);
        let (base, highlight) = if matches!(row.style, Style::Tabs { .. }) {
            ("\x1b[0;97;40m", "\x1b[0;30;107m")
        } else {
            (Style::Normal.ansi(), Style::Warning.ansi())
        };
        output.push_str(base);
        for (index, character) in fitted.chars().enumerate() {
            if index == start {
                output.push_str(highlight);
            }
            if index == end {
                output.push_str(base);
            }
            output.push(character);
        }
        if end >= fitted.chars().count() {
            output.push_str(base);
        }
        output
    } else {
        format!("{}{}", row.style.ansi(), fitted)
    }
}

fn smart_field(label: &str, value: &str, label_width: usize, width: usize) -> String {
    if width <= 2 {
        return fit(value, width);
    }
    let label_width = label_width.min(width - 3);
    format!(
        "{}  {}",
        fit(label, label_width),
        fit(value, width - label_width - 2)
    )
}

fn smart_attribute_count(disk: &crate::smart::Device, id: u64) -> Option<u128> {
    disk.attributes
        .iter()
        .find(|attribute| attribute.id == id)?
        .raw
        .parse()
        .ok()
}

fn smart_value<'a>(disk: &'a crate::smart::Device, label: &str) -> Option<&'a str> {
    disk.values
        .iter()
        .find(|(name, _)| name == label)
        .map(|(_, value)| value.as_str())
}

fn smart_temperature(disk: &crate::smart::Device) -> Option<f64> {
    smart_value(disk, "温度")?
        .strip_suffix(" °C")?
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && (-40.0..=125.0).contains(value))
}

fn smart_remaining_life(disk: &crate::smart::Device) -> Option<u64> {
    let used = smart_value(disk, "已用寿命")?
        .strip_suffix('%')?
        .parse::<u64>()
        .ok()?;
    Some(100u64.saturating_sub(used))
}

fn smart_alerts(disk: &crate::smart::Device) -> Vec<String> {
    let mut alerts = Vec::new();
    if let Some(count) = smart_attribute_count(disk, 198).filter(|count| *count > 0) {
        alerts.push(format!("无法纠正坏块：{count}（ATA 离线扫描）"));
    }
    if let Some(remaining) = smart_remaining_life(disk).filter(|value| *value < 20) {
        alerts.push(format!("剩余寿命：{remaining}%（低于 20%）"));
    }
    if let Some(temp) = smart_temperature(disk).filter(|value| *value >= 60.0) {
        alerts.push(format!("温度过高：{temp:.1} °C（达到 60 °C）"));
    }
    if disk.protocol == "NVMe"
        && let Some(count) = smart_value(disk, "介质 / 数据完整性错误")
            .and_then(|value| value.parse::<u128>().ok())
            .filter(|count| *count > 0)
    {
        alerts.push(format!("NVMe 介质 / 数据完整性错误：{count}"));
    }
    alerts
}

fn smart_reliability_rows(
    disk: &crate::smart::Device,
    label_width: usize,
    width: usize,
) -> Vec<Line> {
    let bad_blocks = smart_attribute_count(disk, 5);
    let uncorrectable = smart_attribute_count(disk, 198);
    [
        (
            "坏块数量",
            bad_blocks
                .map(|count| format!("{count}（已重映射扇区）"))
                .unwrap_or_else(|| "N/A".into()),
        ),
        ("纠正坏块数量", "N/A（未提供独立计数）".into()),
        (
            "无法纠正坏块数量",
            uncorrectable
                .map(|count| format!("{count}（ATA 离线扫描）"))
                .unwrap_or_else(|| "N/A".into()),
        ),
    ]
    .into_iter()
    .map(|(label, value)| {
        line(
            smart_field(label, &value, label_width, width),
            if (label == "坏块数量" && bad_blocks.is_some_and(|count| count > 0))
                || (label == "无法纠正坏块数量" && uncorrectable.is_some_and(|count| count > 0))
            {
                Style::Critical
            } else {
                Style::Normal
            },
        )
    })
    .collect()
}

fn bar(value: f64, width: usize) -> String {
    let filled = (value.clamp(0.0, 100.0) * width as f64 / 100.0).round() as usize;
    format!(
        "{}{}",
        "█".repeat(filled),
        "░".repeat(width.saturating_sub(filled))
    )
}

fn chart(values: &[Option<f64>], maximum: f64, height: usize) -> Vec<String> {
    let width = values.len();
    if height == 0 {
        return Vec::new();
    }
    let mut cells = vec![vec![0u8; width]; height];
    let mut previous = None;
    for (column, value) in values.iter().enumerate() {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            previous = None;
            continue;
        };
        let point = (
            (column * 2) as i32,
            ((1.0 - (value / maximum.max(1.0)).clamp(0.0, 1.0)) * (height * 4 - 1) as f64).round()
                as i32,
        );
        let (mut x, mut y) = previous.unwrap_or(point);
        let dx = (point.0 - x).abs();
        let dy = -(point.1 - y).abs();
        let sx = if x < point.0 { 1 } else { -1 };
        let sy = if y < point.1 { 1 } else { -1 };
        let mut error = dx + dy;
        loop {
            // Each Braille cell contains 2 × 4 addressable dots.
            const BITS: [[u8; 4]; 2] = [[1, 2, 4, 64], [8, 16, 32, 128]];
            cells[y as usize / 4][x as usize / 2] |= BITS[x as usize % 2][y as usize % 4];
            if (x, y) == point {
                break;
            }
            let twice = 2 * error;
            if twice >= dy {
                error += dy;
                x += sx;
            }
            if twice <= dx {
                error += dx;
                y += sy;
            }
        }
        previous = Some(point);
    }
    cells
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|bits| {
                    if bits == 0 {
                        ' '
                    } else {
                        char::from_u32(0x2800 + bits as u32).unwrap()
                    }
                })
                .collect()
        })
        .collect()
}

fn panel(title: &str, content: &[Line], width: usize) -> Vec<Line> {
    let width = width.max(4);
    let caption = fit(&format!(" {title} "), width - 2);
    let caption = caption.trim_end();
    let mut result = vec![line(
        format!("╭{}{}╮", caption, "─".repeat(width - 2 - caption.width())),
        Style::Header,
    )];
    result.extend(content.iter().map(|row| {
        let style = match row.style {
            Style::Time { start, len } => Style::Time {
                start: start + 2,
                len,
            },
            other => other,
        };
        line(format!("│ {} │", fit(&row.text, width - 4)), style)
    }));
    result.push(line(format!("╰{}╯", "─".repeat(width - 2)), Style::Header));
    result
}

fn wrapped_rows(text: &str, width: usize, style: Style, rows: &mut Vec<Line>) {
    let width = width.max(1);
    let mut part = String::new();
    let mut used = 0;
    for c in text.chars() {
        if c == '\n' {
            rows.push(line(std::mem::take(&mut part), style));
            used = 0;
            continue;
        }
        if c.is_control() && c != '\t' {
            continue;
        }
        let c = if c == '\t' { ' ' } else { c };
        let cells = c.width().unwrap_or(0);
        if used + cells > width && !part.is_empty() {
            rows.push(line(std::mem::take(&mut part), style));
            used = 0;
        }
        part.push(c);
        used += cells;
    }
    rows.push(line(part, style));
}

fn frame_resources(
    rows: Vec<Line>,
    sections: Vec<(usize, &str)>,
    anchors: Vec<(char, usize)>,
    width: usize,
) -> (Vec<Line>, Vec<(char, usize)>) {
    let mut framed = Vec::new();
    let mut mapped = Vec::new();
    for (index, &(start, title)) in sections.iter().enumerate() {
        let end = sections.get(index + 1).map(|s| s.0).unwrap_or(rows.len());
        let mut trimmed = end;
        while trimmed > start && rows[trimmed - 1].text.is_empty() {
            trimmed -= 1;
        }
        mapped.extend(
            anchors
                .iter()
                .filter(|(_, position)| *position >= start && *position < end)
                .map(|(key, _)| (*key, framed.len())),
        );
        framed.extend(panel(title, &rows[start..trimmed], width));
        framed.push(line("", Style::Normal));
    }
    (framed, mapped)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sort {
    Cpu,
    Memory,
    Name,
    Pid,
}
impl Sort {
    fn name(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Memory => "内存",
            Self::Name => "名称",
            Self::Pid => "PID",
        }
    }
}

#[derive(Clone)]
pub struct Pending {
    pub target: Identity,
    pub name: String,
    pub action: Action,
}

pub enum Effect {
    None,
    Quit,
    Worker(Command),
}

pub struct App {
    pub snapshot: Option<Snapshot>,
    pub history: History,
    pub tab: usize,
    pub query: String,
    pub searching: bool,
    pub sort: Sort,
    pub descending: bool,
    pub selected: Option<Identity>,
    pub process_scroll: usize,
    pub resource_scroll: usize,
    pub sensor_scroll: usize,
    pub network_scroll: usize,
    pub disk_scroll: usize,
    disk_selected: Option<String>,
    disk_detail: Option<String>,
    disk_focus_pending: bool,
    pub system_scroll: usize,
    pub bus_scroll: usize,
    tools: crate::tools::Tools,
    bus_selected: Option<String>,
    bus_filter: BusFilter,
    bus_filter_selections: [Option<String>; 3],
    bus_collapsed: HashSet<String>,
    bus_query: String,
    bus_searching: bool,
    bus_focus_pending: bool,
    pub paused: bool,
    pub interval: Duration,
    pub pending: Option<Pending>,
    pub message: String,
    pub help: bool,
}

#[derive(Default)]
struct BusTree {
    rows: Vec<Line>,
    // Device IDs and their title row offsets, including the panel's top border.
    nodes: Vec<(String, usize)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BusFilter {
    All,
    Pci,
    Usb,
}
impl BusFilter {
    fn index(self) -> usize {
        match self {
            Self::All => 0,
            Self::Pci => 1,
            Self::Usb => 2,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Pci => "PCI/PCIe",
            Self::Usb => "USB",
        }
    }
}

fn bus_tree(
    state: &ltaskmgr_monitor::buses::State,
    width: usize,
    collapsed: &HashSet<String>,
    query: &str,
    selected: Option<&str>,
    filter: BusFilter,
) -> BusTree {
    use std::collections::{HashMap, HashSet};
    fn append(rows: &mut Vec<Line>, prefix: &str, text: &str, width: usize, style: Style) {
        let prefix = if prefix.width() > width / 2 {
            format!("{}… ", fit(prefix, width / 2))
        } else {
            prefix.into()
        };
        let mut row = prefix.clone();
        let mut used = prefix.width();
        for c in text.chars().filter(|c| !c.is_control()) {
            let size = c.width().unwrap_or(0);
            if used + size > width && used > prefix.width() {
                rows.push(line(std::mem::replace(&mut row, prefix.clone()), style));
                used = prefix.width();
            }
            row.push(c);
            used += size;
        }
        rows.push(line(row, style));
    }
    let mut rows = Vec::new();
    let mut visible_nodes = Vec::new();
    if let Some(error) = &state.error {
        append(&mut rows, "", error, width, Style::Warning);
    }
    if state.devices.is_empty() {
        rows.push(line("暂无总线设备", Style::Muted));
        return BusTree {
            rows,
            nodes: visible_nodes,
        };
    }
    rows.push(line("设备", Style::Header));
    let indexes: HashMap<_, _> = state
        .devices
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.as_str(), i))
        .collect();
    let families: Vec<_> = (0..state.devices.len())
        .map(|start| {
            let mut current = Some(start);
            let mut seen = HashSet::new();
            while let Some(i) = current {
                if !seen.insert(i) {
                    break;
                }
                let device = &state.devices[i];
                let bus = device.bus.to_ascii_uppercase();
                if bus == "PCI" || bus == "PCIE" {
                    return BusFilter::Pci;
                }
                if bus.starts_with("USB") {
                    return BusFilter::Usb;
                }
                current = device
                    .parent_id
                    .as_deref()
                    .and_then(|id| indexes.get(id).copied());
            }
            BusFilter::All
        })
        .collect();
    let query = query.trim().to_lowercase();
    let mut allowed = HashSet::new();
    let mut matches = 0;
    for (i, device) in state.devices.iter().enumerate() {
        if filter != BusFilter::All && families[i] != filter {
            continue;
        }
        let haystack = format!(
            "{} {} {} {} {} {} {} {} {}",
            device.name,
            device.id,
            device.model.as_deref().unwrap_or_default(),
            device.hardware_id.as_deref().unwrap_or_default(),
            device.driver.as_deref().unwrap_or_default(),
            device.bus,
            device.device_type.as_deref().unwrap_or_default(),
            device
                .pcie_current
                .as_ref()
                .map(|l| l.label())
                .unwrap_or_default(),
            device
                .pcie_maximum
                .as_ref()
                .map(|l| l.label())
                .unwrap_or_default()
        );
        if query.is_empty() || haystack.to_lowercase().contains(&query) {
            matches += 1;
            let mut ancestor = Some(i);
            while let Some(index) = ancestor {
                if !allowed.insert(index) {
                    break;
                }
                ancestor = state.devices[index]
                    .parent_id
                    .as_deref()
                    .and_then(|id| indexes.get(id).copied())
                    .filter(|parent| filter == BusFilter::All || families[*parent] == filter);
            }
        }
    }
    if !query.is_empty() {
        if let Some(header) = rows.last_mut() {
            *header = line(format!("设备 · 匹配 {matches} 项"), Style::Header);
        }
        if matches == 0 {
            rows.push(line("未找到匹配设备", Style::Muted));
            return BusTree {
                rows,
                nodes: visible_nodes,
            };
        }
    }
    if filter != BusFilter::All && matches == 0 && query.is_empty() {
        rows.push(line(format!("暂无 {} 设备", filter.label()), Style::Muted));
        return BusTree {
            rows,
            nodes: visible_nodes,
        };
    }
    let mut children: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
    for (i, device) in state.devices.iter().enumerate() {
        if !allowed.contains(&i) {
            continue;
        }
        let parent = device
            .parent_id
            .as_deref()
            .and_then(|id| indexes.get(id).copied())
            .filter(|p| *p != i && allowed.contains(p));
        children.entry(parent).or_default().push(i);
    }
    for nodes in children.values_mut() {
        nodes.sort_by(|a, b| state.devices[*a].id.cmp(&state.devices[*b].id));
    }
    let mut visited = HashSet::new();
    let mut stack = Vec::new();
    let roots = children.get(&None).cloned().unwrap_or_default();
    for (position, i) in roots.iter().enumerate().rev() {
        stack.push((*i, String::new(), position + 1 == roots.len(), true));
    }
    while let Some((i, prefix, last, visible)) = stack.pop().or_else(|| {
        // Orphans/cycles must not lose devices or cause unbounded recursion.
        (0..state.devices.len())
            .find(|i| allowed.contains(i) && !visited.contains(i))
            .map(|i| (i, String::new(), true, true))
    }) {
        if !visited.insert(i) {
            continue;
        }
        let device = &state.devices[i];
        let folded = query.is_empty() && collapsed.contains(&device.id);
        let detail = format!("{prefix}{}", if last { "   " } else { "│  " });
        if let Some(nodes) = children.get(&Some(i)) {
            for (position, child) in nodes.iter().enumerate().rev() {
                stack.push((
                    *child,
                    detail.clone(),
                    position + 1 == nodes.len(),
                    visible && !folded,
                ));
            }
        }
        if !visible {
            continue;
        }
        visible_nodes.push((device.id.clone(), rows.len() + 1));
        append(
            &mut rows,
            &format!("{prefix}{}", if last { "└─ " } else { "├─ " }),
            &format!("{} {}", if folded { "▸" } else { "▾" }, device.name),
            width,
            if selected == Some(device.id.as_str()) {
                Style::Selected
            } else {
                Style::Purple
            },
        );
        if folded {
            continue;
        }
        append(
            &mut rows,
            &detail,
            &format!(
                "型号：{}   类型：{} / {}",
                device.model.as_deref().unwrap_or("N/A"),
                device.bus,
                device.device_type.as_deref().unwrap_or("N/A")
            ),
            width,
            Style::Normal,
        );
        append(
            &mut rows,
            &detail,
            &format!(
                "ID：{}",
                device.hardware_id.as_deref().unwrap_or(&device.id)
            ),
            width,
            Style::Normal,
        );
        if device.hardware_id.is_some() {
            append(
                &mut rows,
                &detail,
                &format!("地址：{}", device.id),
                width,
                Style::Muted,
            );
        }
        append(
            &mut rows,
            &detail,
            &format!("驱动：{}", device.driver.as_deref().unwrap_or("N/A")),
            width,
            Style::Normal,
        );
        if device.pcie_current.is_some() || device.pcie_maximum.is_some() {
            append(
                &mut rows,
                &detail,
                &format!(
                    "当前：{}   最大：{}",
                    device
                        .pcie_current
                        .as_ref()
                        .map(|l| l.label())
                        .unwrap_or_else(|| "N/A".into()),
                    device
                        .pcie_maximum
                        .as_ref()
                        .map(|l| l.label())
                        .unwrap_or_else(|| "N/A".into())
                ),
                width,
                Style::Accent,
            );
        }
    }
    BusTree {
        rows,
        nodes: visible_nodes,
    }
}

impl App {
    pub fn new(interval: Duration) -> Self {
        Self {
            snapshot: None,
            history: History::new(interval),
            tab: 0,
            query: String::new(),
            searching: false,
            sort: Sort::Cpu,
            descending: true,
            selected: None,
            process_scroll: 0,
            resource_scroll: 0,
            sensor_scroll: 0,
            network_scroll: 0,
            disk_scroll: 0,
            disk_selected: None,
            disk_detail: None,
            disk_focus_pending: false,
            system_scroll: 0,
            bus_scroll: 0,
            tools: crate::tools::Tools::new(),
            bus_selected: None,
            bus_filter: BusFilter::All,
            bus_filter_selections: [None, None, None],
            bus_collapsed: HashSet::new(),
            bus_query: String::new(),
            bus_searching: false,
            bus_focus_pending: false,
            paused: false,
            interval,
            pending: None,
            message: "正在建立采样基线…".into(),
            help: false,
        }
    }
    pub fn update(&mut self, snapshot: Snapshot) {
        if self.paused {
            return;
        }
        self.history.update(&snapshot);
        self.snapshot = Some(snapshot);
        self.reconcile_selection();
        self.reconcile_disk_selection();
        if let Some(data) = &self.snapshot {
            self.bus_collapsed
                .retain(|id| data.buses.devices.iter().any(|d| &d.id == id));
        }
        self.reconcile_bus_selection(100);
    }
    pub fn poll_tools(&mut self) {
        self.tools.poll(self.tab == 7 && !self.help && !self.paused);
    }
    pub fn processes(&self) -> Vec<&Process> {
        let Some(snapshot) = &self.snapshot else {
            return Vec::new();
        };
        let query = self.query.to_lowercase();
        let mut rows: Vec<_> = snapshot
            .processes
            .iter()
            .filter(|p| {
                query.is_empty()
                    || p.name.to_lowercase().contains(&query)
                    || p.command.to_lowercase().contains(&query)
                    || p.user.to_lowercase().contains(&query)
                    || p.identity.pid.to_string().contains(&query)
            })
            .collect();
        rows.sort_by(|a, b| {
            let ordering = match self.sort {
                Sort::Cpu => a.cpu.partial_cmp(&b.cpu).unwrap_or(Ordering::Equal),
                Sort::Memory => a.memory.cmp(&b.memory),
                Sort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                Sort::Pid => a.identity.pid.cmp(&b.identity.pid),
            };
            let ordering = if self.descending {
                ordering.reverse()
            } else {
                ordering
            };
            ordering.then_with(|| a.identity.pid.cmp(&b.identity.pid))
        });
        rows
    }
    fn reconcile_selection(&mut self) {
        let rows = self.processes();
        if !rows
            .iter()
            .any(|p| Some(&p.identity) == self.selected.as_ref())
        {
            self.selected = rows.first().map(|p| p.identity.clone());
        }
    }
    fn reconcile_disk_selection(&mut self) {
        let choices = self.snapshot.as_ref().map(disk_choices).unwrap_or_default();
        if !self
            .disk_selected
            .as_ref()
            .is_some_and(|selected| choices.contains(selected))
        {
            self.disk_selected = choices.first().cloned();
            self.disk_focus_pending = true;
        }
        if self
            .disk_detail
            .as_ref()
            .is_some_and(|detail| !choices.contains(detail))
        {
            self.disk_detail = None;
            self.disk_scroll = 0;
        }
    }
    fn disk_input(&mut self, key: Key) -> bool {
        if self.disk_detail.is_some() {
            if matches!(key, Key::Escape | Key::Backspace | Key::Enter) {
                self.disk_detail = None;
                self.disk_scroll = 0;
                self.disk_focus_pending = true;
                return true;
            }
            return false;
        }
        let choices = self.snapshot.as_ref().map(disk_choices).unwrap_or_default();
        let index = choices
            .iter()
            .position(|name| Some(name) == self.disk_selected.as_ref())
            .unwrap_or(0);
        match key {
            Key::Up | Key::Char('j') | Key::Down | Key::Char('l') | Key::Home | Key::End => {
                let next = match key {
                    Key::Up | Key::Char('j') => index.saturating_sub(1),
                    Key::Down | Key::Char('l') => (index + 1).min(choices.len().saturating_sub(1)),
                    Key::Home => 0,
                    _ => choices.len().saturating_sub(1),
                };
                self.disk_selected = choices.get(next).cloned();
                self.disk_focus_pending = true;
            }
            Key::Enter => {
                if let Some(selected) = &self.disk_selected {
                    self.disk_detail = Some(selected.clone());
                    self.disk_scroll = 0;
                }
            }
            _ => return false,
        }
        true
    }
    fn page_scroll(&mut self) -> &mut usize {
        match self.tab {
            1 => &mut self.resource_scroll,
            2 => &mut self.sensor_scroll,
            3 => &mut self.network_scroll,
            4 => &mut self.disk_scroll,
            6 => &mut self.bus_scroll,
            _ => &mut self.system_scroll,
        }
    }

    fn bus_view(&self, width: usize) -> BusTree {
        let Some(data) = &self.snapshot else {
            return BusTree {
                rows: vec![line("正在读取总线设备…", Style::Muted)],
                nodes: Vec::new(),
            };
        };
        let mut view = bus_tree(
            &data.buses,
            width.saturating_sub(4),
            &self.bus_collapsed,
            &self.bus_query,
            self.bus_selected.as_deref(),
            self.bus_filter,
        );
        view.rows.insert(
            0,
            line(
                format!(
                    "总线类型：{}   [a 全部 / p PCI/PCIe / u USB]",
                    self.bus_filter.label()
                ),
                Style::Header,
            ),
        );
        for (_, row) in &mut view.nodes {
            *row += 1;
        }
        if self.bus_searching || !self.bus_query.is_empty() {
            view.rows.insert(
                0,
                line(
                    format!(
                        "/ {}{}",
                        self.bus_query,
                        if self.bus_searching {
                            "▏"
                        } else {
                            "  (Esc 清除)"
                        }
                    ),
                    Style::Header,
                ),
            );
            for (_, row) in &mut view.nodes {
                *row += 1;
            }
        }
        view
    }

    fn reconcile_bus_selection(&mut self, width: usize) {
        let nodes = self.bus_view(width).nodes;
        let mut candidate = self.bus_selected.clone();
        let mut seen = HashSet::new();
        while let Some(id) = &candidate {
            if nodes.iter().any(|(visible, _)| visible == id) {
                break;
            }
            if !seen.insert(id.clone()) {
                candidate = None;
                break;
            }
            candidate = self
                .snapshot
                .as_ref()
                .and_then(|s| s.buses.devices.iter().find(|d| &d.id == id))
                .and_then(|d| d.parent_id.clone());
        }
        let selected = candidate.or_else(|| nodes.first().map(|(id, _)| id.clone()));
        if self.bus_selected != selected {
            self.bus_selected = selected;
            self.bus_focus_pending = true;
        }
    }

    fn bus_input(&mut self, key: Key, width: usize, height: usize) -> bool {
        self.reconcile_bus_selection(width);
        let nodes = self.bus_view(width).nodes;
        let index = nodes
            .iter()
            .position(|(id, _)| Some(id) == self.bus_selected.as_ref())
            .unwrap_or(0);
        match key {
            Key::Char('a' | 'p' | 'u') => {
                let next = match key {
                    Key::Char('p') => BusFilter::Pci,
                    Key::Char('u') => BusFilter::Usb,
                    _ => BusFilter::All,
                };
                self.bus_filter_selections[self.bus_filter.index()] = self.bus_selected.clone();
                self.bus_filter = next;
                self.bus_selected = self.bus_filter_selections[next.index()].clone();
                self.bus_scroll = 0;
                self.reconcile_bus_selection(width);
                self.bus_focus_pending = true;
            }
            Key::Char('/') => {
                self.bus_searching = true;
                self.bus_focus_pending = true;
            }
            Key::Escape => {
                self.bus_query.clear();
                self.reconcile_bus_selection(width);
                self.bus_focus_pending = true;
            }
            Key::Up | Key::Down | Key::Char('j' | 'l') | Key::Home | Key::End => {
                let next = match key {
                    Key::Up | Key::Char('j') => index.saturating_sub(1),
                    Key::Down | Key::Char('l') => (index + 1).min(nodes.len().saturating_sub(1)),
                    Key::Home => 0,
                    _ => nodes.len().saturating_sub(1),
                };
                self.bus_selected = nodes.get(next).map(|(id, _)| id.clone());
                self.bus_focus_pending = true;
            }
            Key::PageUp | Key::PageDown => {
                let amount = height.saturating_sub(6).max(1);
                self.bus_scroll = if key == Key::PageUp {
                    self.bus_scroll.saturating_sub(amount)
                } else {
                    self.bus_scroll.saturating_add(amount)
                };
                self.bus_focus_pending = false;
            }
            Key::Left | Key::Right | Key::Enter => {
                let Some(id) = self.bus_selected.clone() else {
                    return true;
                };
                let searching = !self.bus_query.trim().is_empty();
                if key == Key::Right {
                    if (searching || !self.bus_collapsed.remove(&id))
                        && let Some(child) = self.snapshot.as_ref().and_then(|s| {
                            s.buses
                                .devices
                                .iter()
                                .filter(|d| d.parent_id.as_deref() == Some(&id))
                                .find(|d| nodes.iter().any(|(visible, _)| visible == &d.id))
                        })
                    {
                        self.bus_selected = Some(child.id.clone());
                    }
                } else if key == Key::Left && (searching || self.bus_collapsed.contains(&id)) {
                    self.bus_selected = self
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.buses.devices.iter().find(|d| d.id == id))
                        .and_then(|d| d.parent_id.clone())
                        .filter(|parent| nodes.iter().any(|(visible, _)| visible == parent))
                        .or(Some(id));
                } else if searching {
                    self.message = "搜索结果保持展开；Esc 清除搜索后可折叠".into();
                } else if key == Key::Left || !self.bus_collapsed.remove(&id) {
                    self.bus_collapsed.insert(id);
                }
                self.bus_focus_pending = true;
            }
            Key::Char('c' | 'e') => {
                if !self.bus_query.trim().is_empty() {
                    self.message = "搜索结果保持展开；Esc 清除搜索后可折叠".into();
                } else if key == Key::Char('e') {
                    self.bus_collapsed.clear();
                } else if let Some(data) = &self.snapshot {
                    self.bus_collapsed
                        .extend(data.buses.devices.iter().map(|d| d.id.clone()));
                }
                self.reconcile_bus_selection(width);
                self.bus_focus_pending = true;
            }
            _ => return false,
        }
        true
    }

    fn navigate(&mut self, delta: isize) {
        if self.tab != 0 {
            let scroll = self.page_scroll();
            *scroll = scroll.saturating_add_signed(delta);
            return;
        }
        let rows = self.processes();
        let index = rows
            .iter()
            .position(|p| Some(&p.identity) == self.selected.as_ref())
            .unwrap_or(0);
        let next = index
            .saturating_add_signed(delta)
            .min(rows.len().saturating_sub(1));
        self.selected = rows.get(next).map(|p| p.identity.clone());
    }
    fn ask_action(&mut self, action: Action) {
        if !action.supported() {
            self.message = format!("当前平台不支持{}；Windows 可用 k 强制结束", action.title());
            return;
        }
        if let Some(p) = self
            .processes()
            .into_iter()
            .find(|p| Some(&p.identity) == self.selected.as_ref())
        {
            if p.identity.pid <= 1 || p.identity.pid == std::process::id() || p.identity.start == 0
            {
                self.message = "不能操作关键进程、本程序或身份未知的进程".into();
                return;
            }
            self.pending = Some(Pending {
                target: p.identity.clone(),
                name: p.name.clone(),
                action,
            });
        }
    }
    fn set_tab(&mut self, index: usize) {
        self.tab = index.min(7);
    }
    pub fn input(&mut self, key: Key, width: usize, height: usize) -> Effect {
        if key == Key::Quit {
            return Effect::Quit;
        }
        if let Some(pending) = self.pending.clone() {
            match key {
                Key::Char('y' | 'Y') => {
                    self.pending = None;
                    return Effect::Worker(Command::Act(pending.target, pending.action));
                }
                Key::Escape | Key::Enter | Key::Char('n' | 'N') => {
                    self.pending = None;
                    self.message = "已取消操作".into();
                }
                _ => {}
            }
            return Effect::None;
        }
        if self.help {
            self.help = false;
            return Effect::None;
        }
        if self.tab == 7 && self.tools.input(key, height) {
            return Effect::None;
        }
        if self.bus_searching {
            match key {
                Key::Escape => {
                    self.bus_searching = false;
                    self.bus_query.clear();
                }
                Key::Enter => self.bus_searching = false,
                Key::Backspace => {
                    self.bus_query.pop();
                }
                Key::Char(c) if !c.is_control() && self.bus_query.len() < 256 => {
                    self.bus_query.push(c)
                }
                _ => {}
            }
            self.reconcile_bus_selection(width);
            self.bus_focus_pending = true;
            return Effect::None;
        }
        if self.searching {
            match key {
                Key::Escape => {
                    self.searching = false;
                    self.query.clear();
                }
                Key::Enter => self.searching = false,
                Key::Backspace => {
                    self.query.pop();
                }
                Key::Char(c) if !c.is_control() && self.query.len() < 256 => self.query.push(c),
                _ => {}
            }
            self.reconcile_selection();
            return Effect::None;
        }
        if self.tab == 6 && self.bus_input(key, width, height) {
            return Effect::None;
        }
        if self.tab == 4 && self.disk_input(key) {
            return Effect::None;
        }
        let page = height
            .saturating_sub(if self.tab == 0 { 10 } else { 6 })
            .max(1) as isize;
        match key {
            Key::Char('q') => return Effect::Quit,
            Key::Tab => self.tab = (self.tab + 1) % 8,
            Key::Char('1') | Key::Function(1) => self.set_tab(0),
            Key::Char('2') | Key::Function(2) => self.set_tab(1),
            Key::Char('3') | Key::Function(3) => self.set_tab(2),
            Key::Char('4') | Key::Function(4) => self.set_tab(3),
            Key::Char('5') | Key::Function(5) => self.set_tab(4),
            Key::Char('6') | Key::Function(6) => self.set_tab(5),
            Key::Char('7') | Key::Function(7) => self.set_tab(6),
            Key::Char('8') | Key::Function(8) => self.set_tab(7),
            Key::Char('?') => self.help = true,
            Key::Char(' ') => {
                self.paused = !self.paused;
                self.history.interrupt();
                return Effect::Worker(Command::Pause(self.paused));
            }
            Key::Char('+') | Key::Char('-') => {
                let intervals = [500, 1000, 2000, 5000];
                let current = intervals
                    .iter()
                    .position(|&ms| ms == self.interval.as_millis())
                    .unwrap_or(1);
                let next = if key == Key::Char('+') {
                    current.saturating_sub(1)
                } else {
                    (current + 1).min(3)
                };
                self.interval = Duration::from_millis(intervals[next] as u64);
                self.history.set_interval(self.interval);
                return Effect::Worker(Command::Interval(self.interval));
            }
            Key::Up | Key::Char('j') => self.navigate(-1),
            Key::Down | Key::Char('l') => self.navigate(1),
            Key::PageUp => self.navigate(-page),
            Key::PageDown => self.navigate(page),
            Key::Home => {
                if self.tab != 0 {
                    *self.page_scroll() = 0;
                } else {
                    self.selected = self.processes().first().map(|p| p.identity.clone());
                }
            }
            Key::End => {
                if self.tab != 0 {
                    *self.page_scroll() = usize::MAX;
                } else {
                    self.selected = self.processes().last().map(|p| p.identity.clone());
                }
            }
            Key::Char('/') if self.tab == 0 => self.searching = true,
            Key::Escape => {
                self.query.clear();
                self.reconcile_selection();
            }
            Key::Char('c' | 'm' | 'n' | 'i') if self.tab == 0 => {
                self.sort = match key {
                    Key::Char('m') => Sort::Memory,
                    Key::Char('n') => Sort::Name,
                    Key::Char('i') => Sort::Pid,
                    _ => Sort::Cpu,
                };
                self.descending = matches!(self.sort, Sort::Cpu | Sort::Memory);
            }
            Key::Char('o') if self.tab == 0 => self.descending = !self.descending,
            Key::Char('t') if self.tab == 0 => self.ask_action(Action::Terminate),
            Key::Char('k') if self.tab == 0 => self.ask_action(Action::Kill),
            Key::Char('p') if self.tab == 0 => self.ask_action(Action::Suspend),
            Key::Char('r') if self.tab == 0 => self.ask_action(Action::Resume),
            Key::Char('R') if self.tab == 4 => {
                self.message = "正在刷新 SMART…".into();
                return Effect::Worker(Command::RefreshSmart);
            }
            Key::Char(c @ ('c' | 'm' | 'g')) if self.tab == 1 => {
                let (_, anchors) = self.resources(width);
                if let Some((_, offset)) = anchors.iter().find(|(key, _)| *key == c) {
                    self.resource_scroll = *offset;
                }
            }
            Key::Char('d') if self.tab == 4 => self.disk_scroll = 0,
            _ => {}
        }
        Effect::None
    }

    pub fn resources(&self, width: usize) -> (Vec<Line>, Vec<(char, usize)>) {
        let Some(data) = &self.snapshot else {
            return (
                vec![line("正在读取 CPU、内存和 GPU…", Style::Muted)],
                Vec::new(),
            );
        };
        let outer_width = width;
        let width = width.saturating_sub(4);
        let mut rows = Vec::new();
        let mut anchors = vec![('c', 0)];
        let mut sections = vec![(0, "CPU · 总览与核心")];
        let mem = percent(data.memory_used, data.memory_total);
        rows.push(line(
            format!(
                "总使用率  {:.1}%  {}    {} 个逻辑处理器",
                data.cpu,
                bar(data.cpu, 24),
                data.cores.len()
            ),
            Style::Header,
        ));
        rows.push(line("0–100%", Style::Muted));
        rows.extend(
            chart(&self.history.buckets("cpu", data.at, width), 100.0, 5)
                .into_iter()
                .map(|text| line(text, Style::Accent)),
        );
        rows.push(line(
            format!("{}现在", fit("← 最近 60 秒", width.saturating_sub(4))),
            Style::Muted,
        ));
        rows.push(line("逻辑处理器", Style::Header));
        let columns = (width / 24).max(1);
        for (chunk_index, chunk) in data.cores.chunks(columns).enumerate() {
            let base = chunk_index * columns;
            let text = chunk
                .iter()
                .enumerate()
                .map(|(i, value)| {
                    fit(
                        &format!("#{:<3} {} {:>5.1}%", base + i, bar(*value, 9), value),
                        width / columns,
                    )
                })
                .collect::<String>();
            rows.push(line(text, Style::Accent));
        }
        rows.push(line("", Style::Normal));
        anchors.push(('m', rows.len()));
        sections.push((rows.len(), "内存 · RAM"));
        rows.push(line(
            format!("使用率  {mem:.1}%  {}", bar(mem, 24)),
            Style::Purple,
        ));
        rows.push(line(
            format!(
                "已用 {} / {}    可用 {}",
                bytes(data.memory_used as f64),
                bytes(data.memory_total as f64),
                bytes(data.memory_total.saturating_sub(data.memory_used) as f64)
            ),
            Style::Normal,
        ));
        rows.push(line("0–100%", Style::Muted));
        rows.extend(
            chart(&self.history.buckets("memory", data.at, width), 100.0, 4)
                .into_iter()
                .map(|text| line(text, Style::Purple)),
        );
        rows.push(line(
            format!("{}现在", fit("← 最近 60 秒", width.saturating_sub(4))),
            Style::Muted,
        ));
        rows.push(line(
            format!(
                "交换空间  {} / {}   {}",
                bytes(data.swap_used as f64),
                bytes(data.swap_total as f64),
                bar(percent(data.swap_used, data.swap_total), 18)
            ),
            Style::Normal,
        ));
        if !data.gpus.is_empty() {
            rows.push(line("", Style::Normal));
            anchors.push(('g', rows.len()));
            sections.push((rows.len(), "GPU · 图形处理器"));
            for gpu in &data.gpus {
                rows.push(line(format!("{}  [{}]", gpu.name, gpu.id), Style::Purple));
                if gpu.default_adapter == Some(true) || gpu.discrete.is_some() {
                    rows.push(line(
                        format!(
                            "{}{}",
                            if gpu.default_adapter == Some(true) {
                                "默认 GPU  "
                            } else {
                                ""
                            },
                            gpu.discrete
                                .map(|d| if d { "独立 GPU" } else { "集成 GPU" })
                                .unwrap_or("")
                        ),
                        Style::Normal,
                    ));
                }
                rows.push(line(
                    format!(
                        "温度 {}",
                        gpu.temperature
                            .map(|value| format!("{value:.1} °C"))
                            .unwrap_or_else(|| "N/A".into())
                    ),
                    Style::Normal,
                ));
                rows.push(line(
                    format!(
                        "使用率 {}   显存 {} / {}",
                        gpu.usage
                            .map(|v| format!("{v:.1}% {}", bar(v, 18)))
                            .unwrap_or_else(|| "N/A".into()),
                        gpu.used
                            .map(|v| bytes(v as f64))
                            .unwrap_or_else(|| "N/A".into()),
                        gpu.total
                            .map(|v| bytes(v as f64))
                            .unwrap_or_else(|| "N/A".into())
                    ),
                    Style::Normal,
                ));
                for text in chart(
                    &self
                        .history
                        .buckets(&format!("gpu:{}", gpu.id), data.at, width),
                    100.0,
                    3,
                ) {
                    rows.push(line(text, Style::Purple));
                }
            }
        }
        let notes: Vec<_> = data
            .notes
            .iter()
            .filter(|note| {
                !["温度传感器:", "网络:", "磁盘:", "树莓派:"]
                    .iter()
                    .any(|prefix| note.starts_with(prefix))
            })
            .collect();
        if !notes.is_empty() {
            rows.push(line("", Style::Normal));
            sections.push((rows.len(), "采集状态"));
            rows.extend(notes.into_iter().map(|note| line(note, Style::Warning)));
        }
        frame_resources(rows, sections, anchors, outer_width)
    }

    pub fn networks(&self, width: usize) -> Vec<Line> {
        let Some(data) = &self.snapshot else {
            return vec![line("正在读取网卡…", Style::Muted)];
        };
        let outer_width = width;
        let width = width.saturating_sub(4);
        let half = width.saturating_sub(3) / 2;
        let mut rows = Vec::new();
        if data.networks.is_empty() {
            rows.push(line("暂无网卡数据", Style::Muted));
        }
        for (index, network) in data.networks.iter().enumerate() {
            if index > 0 {
                rows.push(line("─".repeat(width), Style::Normal));
            }
            rows.push(line(&network.name, Style::Purple));
            let link_speed = |value: Option<u64>| {
                let Some(value) = value else {
                    return "N/A".into();
                };
                let mut value = value as f64;
                for unit in ["bit/s", "Kbit/s", "Mbit/s", "Gbit/s", "Tbit/s"] {
                    if value < 1000.0 || unit == "Tbit/s" {
                        return format!("{value:.1} {unit}");
                    }
                    value /= 1000.0;
                }
                unreachable!()
            };
            rows.push(line(
                format!(
                    "MAC {}   厂商（OUI）{}   连接速率 RX {}   TX {}",
                    network.mac,
                    network.vendor,
                    link_speed(network.receive_link),
                    link_speed(network.transmit_link)
                ),
                Style::Normal,
            ));
            if network.ips.is_empty() {
                rows.push(line("IP N/A", Style::Muted));
            } else {
                // for ip in &network.ips {
                //     rows.push(line(format!("IP {ip}"), Style::Normal));
                // }
                let mut ips: Vec<_> = network.ips.iter().collect();
                ips.sort();

                for ip in ips {
                    rows.push(line(format!("IP {ip}"), Style::Normal));
                }
            }
            rows.push(line(
                format!(
                    "RX 接收 ↓ {}   TX 发送 ↑ {}",
                    speed(network.recv),
                    speed(network.sent)
                ),
                Style::Header,
            ));
            let rx = self
                .history
                .buckets(&format!("network:{}:recv", network.name), data.at, half);
            let tx = self
                .history
                .buckets(&format!("network:{}:sent", network.name), data.at, half);
            let maximum = rx
                .iter()
                .chain(&tx)
                .flatten()
                .copied()
                .fold(1024.0f64, f64::max);
            rows.push(line(
                format!("{} │ {}", fit("RX · 接收", half), fit("TX · 发送", half)),
                Style::Header,
            ));
            for (rx, tx) in chart(&rx, maximum, 3)
                .into_iter()
                .zip(chart(&tx, maximum, 3))
            {
                rows.push(line(format!("{rx} │ {tx}"), Style::Accent));
            }
            rows.push(line(
                format!("网络图纵轴自动缩放：0–{}/s", bytes(maximum)),
                Style::Muted,
            ));
        }
        rows.push(line("", Style::Normal));
        rows.extend(
            data.notes
                .iter()
                .filter(|note| note.starts_with("网络:"))
                .map(|note| line(note, Style::Warning)),
        );
        panel("网卡 · RX / TX", &rows, outer_width)
    }

    pub fn disks(&self, width: usize) -> (Vec<Line>, Vec<(char, usize)>) {
        let Some(data) = &self.snapshot else {
            return (vec![line("正在读取硬盘…", Style::Muted)], Vec::new());
        };
        let outer_width = width;
        let width = width.saturating_sub(4);
        let mut rows = Vec::new();
        let mut anchors = Vec::new();
        let mut sections = Vec::new();
        let label_width = data
            .smart
            .devices
            .iter()
            .flat_map(|disk| &disk.values)
            .map(|(label, _)| label.width())
            .max()
            .unwrap_or(0)
            .max("序列号".width())
            .max("无法纠正坏块数量".width());
        if self.disk_detail.is_none() {
            anchors.push(('d', rows.len()));
            sections.push((rows.len(), "磁盘 · 容量与 I/O"));
            if data.disks.is_empty() {
                rows.push(line("未发现可读取的磁盘设备", Style::Muted));
            }
            let mut seen_disk = false;
            for (disk_index, branch) in disk_display_order(&data.disks) {
                if branch.is_empty() {
                    if seen_disk {
                        rows.push(line("─".repeat(width), Style::Muted));
                    }
                    seen_disk = true;
                }
                let disk = &data.disks[disk_index];
                let detail_indent = if branch.is_empty() { "" } else { "    " };
                let smart = (!disk_is_partition(disk, &data.disks))
                    .then(|| {
                        data.smart
                            .devices
                            .iter()
                            .find(|smart| smart_matches_disk(&smart.path, &disk.name))
                    })
                    .flatten();
                let model = smart
                    .map(|device| device.model.trim())
                    .filter(|model| !model.is_empty())
                    .unwrap_or("N/A");
                rows.push(line(
                    format!(
                        "{branch}{}  容量 {}  型号 {}",
                        disk.name,
                        disk.capacity
                            .map(|size| bytes(size as f64))
                            .unwrap_or_else(|| "N/A".into()),
                        model
                    ),
                    if self.disk_selected.as_deref() == Some(&disk.name) {
                        Style::Selected
                    } else {
                        Style::Purple
                    },
                ));
                wrapped_rows(
                    &format!(
                        "{detail_indent}读 {}  写 {}  IOPS 读 {} / 写 {}  空闲 {}",
                        speed(disk.read),
                        speed(disk.write),
                        disk.read_iops
                            .map(|value| format!("{value:.1}"))
                            .unwrap_or_else(|| "N/A".into()),
                        disk.write_iops
                            .map(|value| format!("{value:.1}"))
                            .unwrap_or_else(|| "N/A".into()),
                        disk.busy
                            .map(|value| format!("{:.1}%", 100.0 - value))
                            .unwrap_or_else(|| "N/A".into())
                    ),
                    width,
                    Style::Normal,
                    &mut rows,
                );
                if let Some(smart) = smart {
                    if matches!(
                        smart.health,
                        crate::smart::Health::Warning | crate::smart::Health::Failed
                    ) {
                        wrapped_rows(
                            &format!("{detail_indent}SMART ⚠ 健康状态：{}", smart.health.label()),
                            width,
                            Style::Critical,
                            &mut rows,
                        );
                    }
                    for alert in smart_alerts(smart) {
                        wrapped_rows(
                            &format!("{detail_indent}SMART ⚠ {alert}"),
                            width,
                            Style::Critical,
                            &mut rows,
                        );
                    }
                    if let Some(error) = &smart.error {
                        wrapped_rows(
                            &format!("{detail_indent}SMART 查询失败：{error}"),
                            width,
                            Style::Warning,
                            &mut rows,
                        );
                    }
                }
                if !disk.mount.is_empty() {
                    rows.push(line(
                        format!("{detail_indent}挂载 {}", disk.mount),
                        Style::Muted,
                    ));
                }
                if let Some((total, free)) = disk.filesystem {
                    let used = percent(total.saturating_sub(free), total);
                    rows.push(line(
                        format!(
                            "{detail_indent}文件系统已用 {used:.1}% {}  可用 {} / {}",
                            bar(used, 24),
                            bytes(free as f64),
                            bytes(total as f64)
                        ),
                        Style::Normal,
                    ));
                } else if !disk.mount.is_empty() {
                    rows.push(line(
                        format!("{detail_indent}文件系统容量 N/A"),
                        Style::Muted,
                    ));
                }
                let points = self.history.buckets(
                    &format!("disk:{}", disk.id),
                    data.at,
                    width.saturating_sub(detail_indent.len()),
                );
                let max = points.iter().flatten().copied().fold(1024.0, f64::max);
                for text in chart(&points, max, 3) {
                    rows.push(line(format!("{detail_indent}{text}"), Style::Accent));
                }
                rows.push(line(
                    format!("{detail_indent}读写合计 · 图纵轴 0–{}/s", bytes(max)),
                    Style::Muted,
                ));
            }
            for smart in &data.smart.devices {
                if !data
                    .disks
                    .iter()
                    .any(|disk| smart_matches_disk(&smart.path, &disk.name))
                {
                    if seen_disk {
                        rows.push(line("─".repeat(width), Style::Muted));
                    }
                    seen_disk = true;
                    rows.push(line(
                        format!("SMART 设备 · {} · {}", smart.model, smart.path),
                        if self.disk_selected.as_deref() == Some(&smart.path) {
                            Style::Selected
                        } else {
                            Style::Purple
                        },
                    ));
                }
            }
            rows.push(line("", Style::Normal));
            return frame_resources(rows, sections, anchors, outer_width);
        }
        let selected = self.disk_detail.as_deref().unwrap_or_default();
        sections.push((rows.len(), "SMART · 物理磁盘详情"));
        if data.smart.loading {
            rows.push(line("正在读取 SMART…", Style::Muted));
        }
        if let Some(message) = &data.smart.message {
            rows.push(line(message, Style::Warning));
        }
        let mut matched = false;
        for disk in data
            .smart
            .devices
            .iter()
            .filter(|disk| smart_matches_disk(&disk.path, selected) || disk.path == selected)
        {
            matched = true;
            let status_style = match disk.health {
                crate::smart::Health::Passed => Style::Accent,
                crate::smart::Health::Unknown => Style::Muted,
                _ => Style::Critical,
            };
            rows.push(line(
                format!("{} · {} · {}", disk.model, disk.protocol, disk.path),
                Style::Purple,
            ));
            for alert in smart_alerts(disk) {
                rows.push(line(format!("⚠ {alert}"), Style::Critical));
            }
            rows.push(line(
                smart_field("健康", disk.health.label(), label_width, width),
                status_style,
            ));
            rows.push(line(
                smart_field("序列号", &disk.serial, label_width, width),
                Style::Normal,
            ));
            if let Some(error) = &disk.error {
                rows.push(line(error, Style::Warning));
            }
            rows.extend(smart_reliability_rows(disk, label_width, width));
            rows.push(line(
                smart_field(
                    "累计写入",
                    smart_value(disk, "累计写入").unwrap_or("N/A"),
                    label_width,
                    width,
                ),
                Style::Normal,
            ));
            let other_values: Vec<_> = disk
                .values
                .iter()
                .filter(|(label, _)| label != "累计写入")
                .collect();
            let half_width = width.saturating_sub(4) / 2;
            let value_width = other_values
                .iter()
                .map(|(_, value)| value.width())
                .max()
                .unwrap_or(0);
            let columns = if label_width + 2 + value_width <= half_width {
                2
            } else {
                1
            };
            let cell_width = if columns == 2 { half_width } else { width };
            for fields in other_values.chunks(columns) {
                rows.push(line(
                    fields
                        .iter()
                        .map(|(label, value)| smart_field(label, value, label_width, cell_width))
                        .collect::<Vec<_>>()
                        .join("    "),
                    Style::Normal,
                ));
            }
            if !disk.attributes.is_empty() {
                let name_width = width.saturating_sub(34).clamp(12, 34);
                rows.push(line(
                    format!(
                        "{} {} {} {} {} {}",
                        fit("ID", 3),
                        fit("属性", name_width),
                        fit("当前", 5),
                        fit("最差", 5),
                        fit("阈值", 5),
                        "原始值"
                    ),
                    Style::Header,
                ));
                for attribute in &disk.attributes {
                    rows.push(line(
                        format!(
                            "{} {} {} {} {} {}{}",
                            fit(&attribute.id.to_string(), 3),
                            fit(&attribute.name, name_width),
                            fit(&attribute.value, 5),
                            fit(&attribute.worst, 5),
                            fit(&attribute.threshold, 5),
                            attribute.raw,
                            if attribute.failed { " !" } else { "" }
                        ),
                        if attribute.failed
                            || (matches!(attribute.id, 5 | 187 | 197 | 198 | 199)
                                && attribute.raw.parse::<u128>().is_ok_and(|count| count > 0))
                        {
                            Style::Critical
                        } else {
                            Style::Normal
                        },
                    ));
                }
            }
            rows.push(line("", Style::Normal));
        }
        if !matched && !data.smart.loading {
            rows.push(line("该磁盘没有可用的 SMART 详细信息", Style::Muted));
        }
        let notes: Vec<_> = data
            .notes
            .iter()
            .filter(|note| note.starts_with("磁盘:"))
            .collect();
        if !notes.is_empty() {
            sections.push((rows.len(), "采集状态"));
            rows.extend(notes.into_iter().map(|note| line(note, Style::Warning)));
        }
        frame_resources(rows, sections, anchors, outer_width)
    }

    pub fn system_info(&self, width: usize) -> Vec<Line> {
        let Some(data) = &self.snapshot else {
            return vec![line("正在读取系统信息…", Style::Muted)];
        };
        let cpu = &data.cpu_info;
        let mut rows = Vec::new();
        let mut sections = vec![(0, "CPU · 硬件信息")];
        rows.push(line(
            if cpu.brand.is_empty() {
                "CPU 型号 N/A"
            } else {
                &cpu.brand
            },
            Style::Header,
        ));
        rows.push(line(
            format!(
                "架构 {}   厂商 {}",
                cpu.architecture,
                if cpu.vendor.is_empty() {
                    "N/A"
                } else {
                    &cpu.vendor
                }
            ),
            Style::Normal,
        ));
        rows.push(line(
            format!(
                "物理核心 {}   逻辑处理器 {}",
                cpu.physical_cores
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "N/A".into()),
                cpu.logical_cores
            ),
            Style::Normal,
        ));
        if let Some(signature) = &cpu.signature {
            rows.push(line(signature, Style::Muted));
        }
        for (label, mhz) in [
            ("基准频率", cpu.base_mhz),
            ("最大标称频率", cpu.maximum_mhz),
        ] {
            if let Some(mhz) = mhz {
                rows.push(line(
                    format!("{label} {:.3} GHz", mhz as f64 / 1000.0),
                    Style::Normal,
                ));
            }
        }
        if !data.memory_modules.is_empty() {
            sections.push((rows.len(), "内存 · 速率、型号与容量"));
            let inner_width = width.saturating_sub(4);
            if inner_width >= 53 {
                let (name_width, speed_width, capacity_width) = (12, 14, 10);
                let model_width = inner_width - name_width - speed_width - capacity_width - 9;
                rows.push(line(
                    format!(
                        "{} │ {} │ {} │ {}",
                        fit("内存条", name_width),
                        fit("速率", speed_width),
                        fit("型号", model_width),
                        fit("容量", capacity_width)
                    ),
                    Style::Header,
                ));
                for module in &data.memory_modules {
                    let capacity = module
                        .capacity
                        .map(|size| bytes(size as f64))
                        .unwrap_or_else(|| "N/A".into());
                    rows.push(line(
                        format!(
                            "{} │ {} │ {} │ {}",
                            fit(&module.name, name_width),
                            fit(
                                if module.speed.is_empty() {
                                    "N/A"
                                } else {
                                    &module.speed
                                },
                                speed_width
                            ),
                            fit(module.part_number.as_deref().unwrap_or("N/A"), model_width),
                            fit(&capacity, capacity_width)
                        ),
                        Style::Normal,
                    ));
                }
            } else {
                for module in &data.memory_modules {
                    rows.push(line(&module.name, Style::Header));
                    for (label, value) in [
                        (
                            "速率",
                            if module.speed.is_empty() {
                                "N/A"
                            } else {
                                &module.speed
                            },
                        ),
                        ("型号", module.part_number.as_deref().unwrap_or("N/A")),
                    ] {
                        rows.push(line(format!("{label} │ {value}"), Style::Normal));
                    }
                    rows.push(line(
                        format!(
                            "容量 │ {}",
                            module
                                .capacity
                                .map(|size| bytes(size as f64))
                                .unwrap_or_else(|| "N/A".into())
                        ),
                        Style::Normal,
                    ));
                }
            }
        }
        sections.push((rows.len(), "频率 · 系统报告"));
        for chunk in cpu
            .frequencies
            .chunks((width.saturating_sub(4) / 26).max(1))
        {
            rows.push(line(
                chunk
                    .iter()
                    .map(|(name, mhz)| {
                        fit(
                            &format!(
                                "{name}: {}",
                                if *mhz > 0 {
                                    format!("{:.3} GHz", *mhz as f64 / 1000.0)
                                } else {
                                    "N/A".into()
                                }
                            ),
                            26,
                        )
                    })
                    .collect::<String>(),
                Style::Accent,
            ));
        }
        if cpu.frequencies.is_empty() {
            rows.push(line("频率 N/A", Style::Muted));
        }
        sections.push((rows.len(), "指令集 · 当前进程支持情况"));
        if cpu.features.is_empty() {
            rows.push(line("指令集 N/A", Style::Muted));
        } else {
            for supported in [true, false] {
                if !supported {
                    rows.push(line("", Style::Normal));
                }
                let count = cpu
                    .features
                    .iter()
                    .filter(|(_, value)| *value == supported)
                    .count();
                rows.push(line(
                    format!("{} · {count} 项", if supported { "支持" } else { "不支持" }),
                    Style::Header,
                ));
                let style = if supported {
                    Style::Normal
                } else {
                    Style::Muted
                };
                let mut text = String::new();
                for (name, _) in cpu.features.iter().filter(|(_, value)| *value == supported) {
                    let feature = if supported {
                        format!("✔ {name}")
                    } else {
                        name.clone()
                    };
                    if !text.is_empty()
                        && text.width() + feature.width() + 2 > width.saturating_sub(4)
                    {
                        rows.push(line(std::mem::take(&mut text), style));
                    }
                    if !text.is_empty() {
                        text.push_str("  ");
                    }
                    text.push_str(&feature);
                }
                if !text.is_empty() {
                    rows.push(line(text, style));
                }
            }
        }
        if !cpu.vulnerabilities.is_empty() {
            sections.push((rows.len(), "漏洞与缓解 · 操作系统报告"));
            let name_width = width.saturating_sub(32).clamp(16, 30);
            rows.push(line(
                format!("{} 状态 / 缓解措施", fit("漏洞", name_width)),
                Style::Header,
            ));
            for (name, status) in &cpu.vulnerabilities {
                let style = if status.starts_with("Vulnerable")
                    || status.contains("未启用")
                    || status == "未知"
                {
                    Style::Warning
                } else {
                    Style::Normal
                };
                let status_width = width.saturating_sub(name_width + 5).max(1);
                let mut status_rows = Vec::new();
                wrapped_rows(status, status_width, style, &mut status_rows);
                for (index, status_row) in status_rows.into_iter().enumerate() {
                    rows.push(line(
                        format!(
                            "{} {}",
                            fit(if index == 0 { name } else { "" }, name_width),
                            status_row.text
                        ),
                        style,
                    ));
                }
            }
        }
        let no_tpm =
            data.tpm.notes.iter().any(|note| {
                note == "未发现系统导出的 TPM 设备" || note.contains("未检测到可用 TPM")
            });
        let show_tpm = if no_tpm {
            data.tpm
                .devices
                .iter()
                .any(|device| !device.name.contains("仅 SMBIOS 固件记录"))
        } else {
            !data.tpm.devices.is_empty() || !data.tpm.notes.is_empty()
        };
        if show_tpm {
            sections.push((rows.len(), "TPM · 设备与固件"));
            for (index, device) in data.tpm.devices.iter().enumerate() {
                if index > 0 {
                    rows.push(line("", Style::Normal));
                }
                rows.push(line(&device.name, Style::Purple));
                for (label, value) in &device.fields {
                    wrapped_rows(
                        &format!("{label}：{value}"),
                        width.saturating_sub(4),
                        Style::Normal,
                        &mut rows,
                    );
                }
                if !device.fields.iter().any(|(label, _)| {
                    matches!(
                        label.as_str(),
                        "型号描述（SMBIOS）" | "厂商描述" | "设备描述"
                    )
                }) {
                    rows.push(line("型号描述：N/A", Style::Muted));
                }
                for note in &device.notes {
                    wrapped_rows(note, width.saturating_sub(4), Style::Warning, &mut rows);
                }
            }
            for note in &data.tpm.notes {
                wrapped_rows(note, width.saturating_sub(4), Style::Muted, &mut rows);
            }
        }
        frame_resources(rows, sections, Vec::new(), width).0
    }

    pub fn buses(&self, width: usize) -> Vec<Line> {
        panel("总线 · 设备树", &self.bus_view(width).rows, width)
    }

    pub fn sensors(&self, width: usize) -> Vec<Line> {
        let Some(data) = &self.snapshot else {
            return vec![line("正在读取传感器…", Style::Muted)];
        };
        let outer_width = width;
        let width = width.saturating_sub(4);
        let mut rows = Vec::new();
        if data.sensors.is_empty() {
            rows.push(line("暂无传感器数据", Style::Muted));
        } else {
            let name_width = width.saturating_sub(36).clamp(12, 32);
            rows.push(line(
                format!(
                    "{} {} {} 上限 / 状态",
                    fit("类型", 6),
                    fit("名称", name_width),
                    fit("当前值", 12)
                ),
                Style::Header,
            ));
            for sensor in &data.sensors {
                let exceeded = sensor.limit.is_some_and(|limit| sensor.value >= limit);
                let gauge = sensor
                    .limit
                    .filter(|v| *v > 0.0)
                    .map(|limit| {
                        let limit_text = format!("上限 {limit:.1} {}", sensor.unit);
                        if width >= 80 {
                            format!("{} {limit_text}", bar(sensor.value / limit * 100.0, 12))
                        } else {
                            limit_text
                        }
                    })
                    .unwrap_or_else(|| "N/A".into());
                let detail_width = width.saturating_sub(6 + name_width + 12 + 3);
                let detail = format!("{}{}", if exceeded { "! 超限 " } else { "" }, gauge);
                rows.push(line(
                    format!(
                        "{} {} {} {}",
                        fit(sensor.kind, 6),
                        fit(&sensor.name, name_width),
                        fit(&format!("{:.2} {}", sensor.value, sensor.unit), 12),
                        fit(&detail, detail_width)
                    ),
                    if exceeded {
                        Style::Warning
                    } else {
                        Style::Normal
                    },
                ));
            }
        }
        for note in data
            .notes
            .iter()
            .filter(|note| note.starts_with("温度传感器:"))
        {
            wrapped_rows(
                note,
                width,
                if note.contains("查询失败") || note.contains("超时") {
                    Style::Warning
                } else {
                    Style::Normal
                },
                &mut rows,
            );
        }
        panel(
            "传感器 · 温度 / 电压 / 电流 / 功率 / 风扇 / 频率",
            &rows,
            outer_width,
        )
    }

    pub fn render(&mut self, width: usize, height: usize) -> Vec<Line> {
        if width < 60 || height < 16 {
            return vec![line(
                "终端太小，请至少调整到 60 列 × 16 行。q / Ctrl+C 退出",
                Style::Warning,
            )];
        }
        let tab_titles = if width < 80 {
            [
                "进程",
                "资源",
                "传感器",
                "网卡",
                "硬盘",
                "系统",
                "总线",
                "工具",
            ]
        } else {
            [
                "进程管理",
                "系统资源",
                "传感器",
                "网卡",
                "硬盘",
                "系统信息",
                "总线",
                "工具",
            ]
        };
        let separator = if width < 100 { " " } else { "  " };
        let tabs = tab_titles
            .iter()
            .enumerate()
            .map(|(index, title)| {
                if width < 80 {
                    format!("{}{title}", index + 1)
                } else {
                    format!("{} {title}", index + 1)
                }
            })
            .collect::<Vec<_>>();
        let tab_start = tabs
            .iter()
            .take(self.tab)
            .map(|title| title.chars().count() + separator.chars().count())
            .sum();
        let mut rows = vec![
            line(
                format!(
                    "LTaskMgr  任务管理器   {}   {}",
                    std::env::consts::OS,
                    if self.paused { "已暂停" } else { "实时" },
                ),
                Style::Header,
            ),
            line(
                tabs.join(separator),
                Style::Tabs {
                    start: tab_start,
                    len: tabs[self.tab].chars().count(),
                },
            ),
            line("", Style::Normal),
        ];
        let body_height = height - 6;
        if self.help {
            rows.extend([
                line("快捷键 · 按任意键返回", Style::Header),
                line(
                    "Tab / 1–8 / F1–F8 切换 Tab   Space 暂停/恢复刷新",
                    Style::Normal,
                ),
                line(
                    "+ / -         加快/减慢刷新  q / Ctrl+C 退出",
                    Style::Normal,
                ),
                line(
                    "↑ / ↓         选择或滚动     PgUp / PgDn 翻页",
                    Style::Normal,
                ),
                line("Home / End    跳到开头/结尾", Style::Normal),
                line("进程: / 搜索  Enter 完成搜索  Esc 清除", Style::Normal),
                line(
                    "进程: c CPU / m 内存 / n 名称 / i PID 排序; o 反转",
                    Style::Normal,
                ),
                line(
                    "进程: t 请求结束 / k 强制结束 / p 暂停 / r 恢复",
                    Style::Normal,
                ),
                line("操作确认: y 确认; n / Esc / Enter 取消", Style::Warning),
                line("资源: c CPU / m 内存 / g GPU", Style::Normal),
                line(
                    "3 传感器 / 4 网卡 / 5 硬盘 / 6 系统信息 / 7 总线 / 8 工具",
                    Style::Normal,
                ),
                line(
                    "硬盘: ↑↓选择整盘 / Enter查看 SMART / Esc返回 / R刷新",
                    Style::Normal,
                ),
                line(
                    "总线: ↑↓选择 ←折叠/父节点 →展开 Enter切换 /搜索",
                    Style::Normal,
                ),
                line(
                    "总线: a 全部 / p PCI/PCIe / u USB；c 折叠 / e 展开 / Esc 清除搜索",
                    Style::Normal,
                ),
                line("CPU 按整机百分比计量；内存为驻留集。", Style::Muted),
                line("N/A 表示系统/驱动未提供该指标，不代表零。", Style::Muted),
            ]);
        } else if self.tab == 7 {
            let body = self
                .tools
                .rows(width.saturating_sub(4), body_height.saturating_sub(2));
            rows.extend(panel("工具", &body, width));
        } else if self.tab == 6 {
            self.reconcile_bus_selection(width);
            let view = self.bus_view(width);
            if self.bus_focus_pending {
                if let Some((_, row)) = view
                    .nodes
                    .iter()
                    .find(|(id, _)| Some(id) == self.bus_selected.as_ref())
                {
                    if *row < self.bus_scroll {
                        self.bus_scroll = *row;
                    } else if *row >= self.bus_scroll + body_height {
                        self.bus_scroll = row.saturating_sub(body_height / 3);
                    }
                }
                self.bus_focus_pending = false;
            }
            let body = panel("总线 · 设备树", &view.rows, width);
            self.bus_scroll = self.bus_scroll.min(body.len().saturating_sub(body_height));
            rows.extend(body.into_iter().skip(self.bus_scroll).take(body_height));
        } else if self.tab == 4 {
            let body = self.disks(width).0;
            if self.disk_focus_pending && self.disk_detail.is_none() {
                if let Some(row) = body
                    .iter()
                    .position(|row| matches!(row.style, Style::Selected))
                {
                    if row < self.disk_scroll {
                        self.disk_scroll = row;
                    } else if row >= self.disk_scroll + body_height {
                        self.disk_scroll = row.saturating_sub(body_height / 3);
                    }
                }
                self.disk_focus_pending = false;
            }
            self.disk_scroll = self.disk_scroll.min(body.len().saturating_sub(body_height));
            rows.extend(body.into_iter().skip(self.disk_scroll).take(body_height));
        } else if self.tab != 0 {
            let body = match self.tab {
                1 => self.resources(width).0,
                2 => self.sensors(width),
                3 => self.networks(width),
                _ => self.system_info(width),
            };
            let scroll = self.page_scroll();
            *scroll = (*scroll).min(body.len().saturating_sub(body_height));
            rows.extend(body.into_iter().skip(*scroll).take(body_height));
        } else {
            rows.push(line(
                format!(
                    "{}{}{}   排序: {} {}",
                    if self.searching {
                        "/ 编辑搜索: "
                    } else {
                        "搜索: "
                    },
                    self.query,
                    if self.searching {
                        "▏"
                    } else {
                        "  (/ 输入)"
                    },
                    self.sort.name(),
                    if self.descending { "↓" } else { "↑" }
                ),
                Style::Muted,
            ));
            let name_width = width.saturating_sub(57).clamp(12, 42);
            rows.push(line(
                format!(
                    " {} {} {} {} {} {}",
                    fit("PID", 7),
                    fit("进程名称", name_width),
                    fit("CPU", 15),
                    fit("内存", 12),
                    fit("用户", 10),
                    "状态"
                ),
                Style::Header,
            ));
            let visible = body_height.saturating_sub(4);
            let processes = self.processes();
            let selected = processes
                .iter()
                .position(|p| Some(&p.identity) == self.selected.as_ref())
                .unwrap_or(0);
            let mut offset = self.process_scroll;
            if selected < offset {
                offset = selected;
            }
            if selected >= offset + visible {
                offset = selected.saturating_sub(visible.saturating_sub(1));
            }
            for p in processes.iter().skip(offset).take(visible) {
                let is_selected = Some(&p.identity) == self.selected.as_ref();
                rows.push(line(
                    format!(
                        "{}{} {} {} {} {} {}",
                        if is_selected { "›" } else { " " },
                        fit(&p.identity.pid.to_string(), 7),
                        fit(&p.name, name_width),
                        fit(&format!("{:>5.1}% {}", p.cpu, bar(p.cpu, 7)), 15),
                        fit(&bytes(p.memory as f64), 12),
                        fit(&p.user, 10),
                        p.status
                    ),
                    process_style(&p.status, is_selected),
                ));
            }
            let selected_command = processes
                .get(selected)
                .map(|p| p.command.clone())
                .unwrap_or_default();
            let count = processes.len();
            self.process_scroll = offset;
            while rows.len() < height - 5 {
                rows.push(line("", Style::Normal));
            }
            rows.push(line(
                format!("{count} 个匹配进程 · CPU 为整机占比 · RSS 可能重复计算共享页"),
                Style::Muted,
            ));
            rows.push(line(format!("命令: {selected_command}"), Style::Muted));
        }
        rows.truncate(height - 3);
        while rows.len() < height - 3 {
            rows.push(line("", Style::Normal));
        }
        if let Some(pending) = &self.pending {
            rows.push(line(
                format!(
                    "确认{} {} (PID {})？未保存数据可能丢失。",
                    pending.action.title(),
                    pending.name,
                    pending.target.pid
                ),
                Style::Warning,
            ));
            rows.push(line("", Style::Normal));
            rows.push(line("[y 确认] [n / Esc / Enter 取消]", Style::Warning));
        } else {
            let status = if self.paused {
                "已暂停刷新，显示暂停前的数据".to_string()
            } else if let Some(s) = &self.snapshot {
                if self.message == "正在建立采样基线…" {
                    format!(
                        "CPU {:.1}% · 内存 {:.1}% · {} 进程",
                        s.cpu,
                        percent(s.memory_used, s.memory_total),
                        s.processes.len(),
                    )
                } else {
                    self.message.clone()
                }
            } else {
                self.message.clone()
            };
            rows.push(line(status, Style::Muted));
            rows.push(line("", Style::Normal));
            rows.push(line(
                match self.tab {
                    0 => "/搜索 c/m/n/i排序 o反转 t结束 k强杀 p暂停 r恢复 | ?帮助 q退出",
                    1 => "↑↓滚动 c/m/g跳转 Tab切换页面 | ?帮助 q退出",
                    4 if self.disk_detail.is_some() => {
                        "↑↓滚动 Esc返回磁盘列表 R刷新SMART | ?帮助 q退出"
                    }
                    4 => "↑↓选择整盘 Enter查看SMART PgUp/PgDn滚动 R刷新 | ?帮助 q退出",
                    6 => "↑↓选择 ←→折叠展开 /搜索 a全部 p PCI/PCIe u USB c收起 e展开",
                    7 => self.tools.footer(),
                    _ => "↑↓滚动 PgUp/PgDn翻页 Home/End首尾 | ?帮助 q退出",
                },
                Style::Accent,
            ));
        }
        rows
    }
}

pub fn paint(
    rows: &[Line],
    width: usize,
    height: usize,
    previous: &mut Vec<String>,
) -> io::Result<()> {
    let mut frame = String::new();
    if previous.len() != height {
        frame.push_str("\x1b[2J");
        previous.clear();
        previous.resize(height, String::new());
    }
    for (index, old) in previous.iter_mut().enumerate() {
        let content = rows
            .get(index)
            .map(|row| styled_text(row, width))
            .unwrap_or_else(|| fit("", width));
        if *old != content {
            frame.push_str(&format!("\x1b[{};1H\x1b[0m\x1b[2K{}", index + 1, content));
            *old = content;
        }
    }
    if frame.is_empty() {
        return Ok(());
    }
    frame.push_str("\x1b[0m");
    let mut stdout = io::stdout().lock();
    stdout.write_all(frame.as_bytes())?;
    stdout.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_reliability_highlights_reported_risks_without_inventing_counts() {
        let mut disk = crate::smart::Device {
            path: "/dev/sda".into(),
            model: "test".into(),
            serial: String::new(),
            protocol: "ATA".into(),
            health: crate::smart::Health::Unknown,
            values: vec![("温度".into(), "60 °C".into())],
            attributes: vec![crate::smart::Attribute {
                id: 198,
                name: "Offline_Uncorrectable".into(),
                value: "100".into(),
                worst: "100".into(),
                threshold: "0".into(),
                raw: "2".into(),
                failed: false,
            }],
            error: None,
        };
        let rows = smart_reliability_rows(&disk, 18, 80);
        assert!(rows[0].text.contains("N/A"));
        assert!(rows[1].text.contains("N/A"));
        assert!(rows[2].text.contains("2（ATA 离线扫描）"));
        assert!(styled_text(&rows[2], 80).starts_with("\x1b[1;97;41m"));
        assert_eq!(smart_alerts(&disk).len(), 2);

        disk.attributes.push(crate::smart::Attribute {
            id: 5,
            name: "Reallocated_Sector_Ct".into(),
            value: "100".into(),
            worst: "100".into(),
            threshold: "0".into(),
            raw: "1".into(),
            failed: false,
        });
        let rows = smart_reliability_rows(&disk, 18, 80);
        assert!(rows[0].text.contains("1（已重映射扇区）"));
        assert!(styled_text(&rows[0], 80).starts_with("\x1b[1;97;41m"));

        disk.values.push(("已用寿命".into(), "81%".into()));
        assert!(
            smart_alerts(&disk)
                .iter()
                .any(|alert| alert.contains("19%"))
        );
        disk.values[0].1 = "59 °C".into();
        disk.values[1].1 = "80%".into();
        disk.attributes[0].raw = "0".into();
        disk.attributes[1].raw = "0".into();
        assert!(smart_alerts(&disk).is_empty());
        disk.values
            .push(("介质 / 数据完整性错误".into(), "1".into()));
        disk.protocol = "NVMe".into();
        assert!(
            smart_alerts(&disk)
                .iter()
                .any(|alert| alert.contains("NVMe"))
        );
    }

    #[test]
    fn disk_page_shows_compact_metrics_and_opens_detail_on_enter() {
        let mut app = App::new(Duration::from_secs(1));
        app.update(Snapshot {
            at: std::time::Instant::now(),
            cpu: 0.0,
            cores: vec![],
            cpu_info: Default::default(),
            memory_modules: vec![],
            memory_used: 0,
            memory_total: 0,
            swap_used: 0,
            swap_total: 0,
            networks: vec![],
            processes: vec![],
            disks: vec![Disk {
                name: "/dev/sda".into(),
                capacity: Some(1_000_000_000),
                read: Some(1_024.0),
                write: Some(2_048.0),
                read_iops: Some(12.5),
                write_iops: Some(3.0),
                busy: Some(25.0),
                ..Default::default()
            }],
            gpus: vec![],
            sensors: vec![],
            notes: vec![],
            smart: crate::smart::State {
                devices: vec![crate::smart::Device {
                    path: "/dev/sda".into(),
                    model: "test".into(),
                    serial: String::new(),
                    protocol: "ATA".into(),
                    health: crate::smart::Health::Unknown,
                    values: vec![
                        ("温度".into(), "65 °C".into()),
                        ("累计写入".into(), "2.20 TB".into()),
                    ],
                    attributes: vec![],
                    error: None,
                }],
                ..Default::default()
            },
            tpm: Default::default(),
            buses: Default::default(),
        });
        let (rows, _) = app.disks(80);
        let header = rows
            .iter()
            .position(|row| row.text.contains("/dev/sda") && row.text.contains("型号 test"))
            .unwrap();
        let metrics = rows
            .iter()
            .position(|row| row.text.contains("IOPS 读 12.5 / 写 3.0"))
            .unwrap();
        let alert = rows
            .iter()
            .position(|row| row.text.contains("SMART ⚠ 温度过高"))
            .unwrap();
        let chart = rows
            .iter()
            .position(|row| row.text.contains("读写合计 · 图纵轴"))
            .unwrap();
        assert!(rows[header].text.contains("容量"));
        assert!(rows[metrics].text.contains("空闲 75.0%"));
        assert!(header < metrics && metrics < alert && alert < chart);
        assert!(!rows.iter().any(|row| row.text.contains("坏块与寿命")));
        assert!(!rows.iter().any(|row| row.text.contains("物理磁盘详情")));
        app.input(Key::Char('5'), 80, 30);
        app.input(Key::Enter, 80, 30);
        let detail = app.disks(80).0;
        assert!(detail.iter().any(|row| row.text.contains("物理磁盘详情")));
        assert!(detail.iter().any(|row| row.text.contains("健康")));
        assert!(detail.iter().any(|row| row.text.contains("纠正坏块数量")));
        assert_eq!(
            detail
                .iter()
                .filter(|row| row.text.contains("累计写入"))
                .count(),
            1
        );
        assert!(
            detail
                .iter()
                .any(|row| row.text.contains("累计写入") && row.text.contains("2.20 TB"))
        );
        app.input(Key::Escape, 80, 30);
        assert!(app.disk_detail.is_none());
    }

    #[test]
    fn nvme_controller_alert_appears_only_under_whole_disk() {
        let mut app = App::new(Duration::from_secs(1));
        app.update(Snapshot {
            at: std::time::Instant::now(),
            cpu: 0.0,
            cores: vec![],
            cpu_info: Default::default(),
            memory_modules: vec![],
            memory_used: 0,
            memory_total: 0,
            swap_used: 0,
            swap_total: 0,
            networks: vec![],
            processes: vec![],
            disks: ["/dev/nvme1n1", "/dev/nvme1n1p1", "/dev/nvme2n1"]
                .map(|name| Disk {
                    name: name.into(),
                    ..Default::default()
                })
                .into(),
            smart: crate::smart::State {
                devices: vec![crate::smart::Device {
                    path: "/dev/nvme1".into(),
                    model: "test".into(),
                    serial: String::new(),
                    protocol: "NVMe".into(),
                    health: crate::smart::Health::Unknown,
                    values: vec![("温度".into(), "65 °C".into())],
                    attributes: vec![],
                    error: None,
                }],
                ..Default::default()
            },
            gpus: vec![],
            sensors: vec![],
            notes: vec![],
            tpm: Default::default(),
            buses: Default::default(),
        });
        let rows = app.disks(80).0;
        let whole = rows
            .iter()
            .position(|row| row.text.contains("/dev/nvme1n1") && !row.text.contains('p'))
            .unwrap();
        let partition = rows
            .iter()
            .position(|row| row.text.contains("/dev/nvme1n1p1"))
            .unwrap();
        let next = rows
            .iter()
            .position(|row| row.text.contains("/dev/nvme2n1"))
            .unwrap();
        let alert = rows
            .iter()
            .position(|row| row.text.contains("温度过高"))
            .unwrap();
        assert!(whole < alert && alert < partition && partition < next);
        assert!(
            !rows[whole..partition]
                .iter()
                .any(|row| row.text.contains("────"))
        );
        assert!(
            rows[partition..next]
                .iter()
                .any(|row| row.text.contains("────"))
        );
        assert!(
            !rows[partition..next]
                .iter()
                .any(|row| row.text.contains("SMART ⚠") || row.text.contains("温度过高"))
        );
        app.input(Key::Char('5'), 80, 30);
        assert_eq!(app.disk_selected.as_deref(), Some("/dev/nvme1n1"));
        app.input(Key::Down, 80, 30);
        assert_eq!(app.disk_selected.as_deref(), Some("/dev/nvme2n1"));
        app.input(Key::Enter, 80, 30);
        assert!(
            !app.disks(80)
                .0
                .iter()
                .any(|row| row.text.contains("温度过高"))
        );
    }

    #[test]
    fn nvme_partitions_follow_their_device() {
        let names = [
            "/dev/nvme0n1p2",
            "/dev/sda",
            "/dev/nvme0n1",
            "/dev/nvme0n1p1",
            "/dev/nvme1n1p1",
        ];
        let disks: Vec<_> = names
            .iter()
            .map(|name| Disk {
                name: (*name).into(),
                ..Default::default()
            })
            .collect();
        assert_eq!(
            disk_display_order(&disks),
            vec![(1, ""), (2, ""), (0, "  ├─ "), (3, "  └─ "), (4, "")]
        );
        assert_eq!(nvme_parent_name("/dev/nvme0n1p1"), Some("/dev/nvme0n1"));
        assert_eq!(nvme_parent_name("/dev/nvme0n1"), None);
        assert_eq!(nvme_parent_name("/dev/nvme0n1pfoo"), None);
    }

    #[test]
    fn unicode_clipping_and_terminal_injection() {
        assert_eq!(fit("中文abc", 5), "中文a");
        assert_eq!(fit("中", 1), " ");
        assert!(!fit("bad\x1b[31m\r\n", 20).contains('\x1b'));
    }

    #[test]
    fn dmesg_time_is_yellow_and_message_remains_normal() {
        let content = [line("[12.3] message", Style::Time { start: 0, len: 6 })];
        let row = &panel("日志", &content, 30)[1];
        let rendered = styled_text(row, 30);
        assert!(rendered.contains("\x1b[0;93m[12.3]\x1b[0;97m message"));
    }

    #[test]
    fn tab_selection_uses_black_on_white() {
        let row = line("1 进程  2 资源", Style::Tabs { start: 6, len: 4 });
        let rendered = styled_text(&row, 20);
        assert!(rendered.contains("\x1b[0;97;40m1 进程  \x1b[0;30;107m2 资源"));
    }

    #[test]
    fn bus_tree_keeps_hierarchy_orphans_and_cycles_and_wraps_details() {
        use ltaskmgr_monitor::buses::{Device, PcieLink, State};
        let node = |id: &str, parent: Option<&str>| Device {
            id: id.into(),
            parent_id: parent.map(str::to_owned),
            name: format!("node-{id}"),
            model: Some("测试设备".into()),
            bus: "PCI".into(),
            driver: Some("driver".into()),
            ..Device::default()
        };
        let state = State {
            devices: vec![
                node("root", None),
                Device {
                    pcie_current: PcieLink::from_speed(Some(16.0), Some(8)),
                    ..node("child", Some("root"))
                },
                node("orphan", Some("missing")),
                node("cycle-a", Some("cycle-b")),
                node("cycle-b", Some("cycle-a")),
            ],
            error: None,
        };
        let rows = bus_tree(&state, 56, &HashSet::new(), "", None, BusFilter::All).rows;
        let names: Vec<_> = rows.iter().filter(|r| r.text.contains("node-")).collect();
        assert_eq!(names.len(), 5);
        let root = names
            .iter()
            .position(|r| r.text.contains("node-root"))
            .unwrap();
        assert!(names[root + 1].text.contains("node-child"));
        assert!(
            names[root + 1].text.starts_with("│  └─ ")
                || names[root + 1].text.starts_with("   └─ ")
        );
        assert!(rows.iter().all(|r| r.text.width() <= 56));
        assert!(rows.iter().any(|r| r.text.contains("PCIe 4.0 ×8")));
        let mut app = App::new(Duration::from_secs(1));
        app.input(Key::Char('7'), 100, 30);
        assert_eq!(app.tab, 6);
        app.input(Key::Down, 100, 30);
        assert_eq!(app.bus_scroll, 0);
        assert_eq!(app.system_scroll, 0);
        app.input(Key::Tab, 100, 30);
        assert_eq!(app.tab, 7);
        app.input(Key::Tab, 100, 30);
        assert_eq!(app.tab, 0);
        app.input(Key::Function(8), 100, 30);
        assert_eq!(app.tab, 7);
        app.input(Key::Function(1), 100, 30);
        assert_eq!(app.tab, 0);
    }

    #[test]
    fn network_cards_are_separated_by_a_rule() {
        let mut app = App::new(Duration::from_secs(1));
        app.update(Snapshot {
            at: std::time::Instant::now(),
            cpu: 0.0,
            cores: vec![],
            cpu_info: Default::default(),
            memory_modules: vec![],
            memory_used: 0,
            memory_total: 0,
            swap_used: 0,
            swap_total: 0,
            networks: vec![
                crate::model::Network {
                    name: "eth0".into(),
                    mac: "N/A".into(),
                    ips: vec!["192.168.1.2/24".into()],
                    vendor: "未知".into(),
                    ..Default::default()
                },
                crate::model::Network {
                    name: "wlan0".into(),
                    mac: "N/A".into(),
                    ips: vec!["10.0.0.2/24".into()],
                    vendor: "未知".into(),
                    ..Default::default()
                },
            ],
            processes: vec![],
            disks: vec![],
            gpus: vec![],
            sensors: vec![],
            notes: vec![],
            smart: Default::default(),
            tpm: Default::default(),
            buses: Default::default(),
        });
        let rows = app.networks(60);
        let second = rows
            .iter()
            .position(|row| row.text.contains("wlan0"))
            .unwrap();
        assert!(rows[second - 1].text.contains("────────"));
    }

    #[test]
    fn system_info_renders_tpm_report() {
        let mut app = App::new(Duration::from_secs(1));
        app.update(Snapshot {
            at: std::time::Instant::now(),
            cpu: 0.0,
            cores: vec![],
            cpu_info: Default::default(),
            memory_modules: vec![],
            memory_used: 0,
            memory_total: 0,
            swap_used: 0,
            swap_total: 0,
            networks: vec![],
            processes: vec![],
            disks: vec![],
            gpus: vec![],
            sensors: vec![],
            notes: vec![],
            smart: Default::default(),
            tpm: ltaskmgr_monitor::tpm::Report {
                devices: vec![ltaskmgr_monitor::tpm::Device {
                    name: "tpm0".into(),
                    fields: vec![("TPM 版本".into(), "2.0".into())],
                    notes: vec!["权限不足，固件版本未读取".into()],
                }],
                notes: Vec::new(),
            },
            buses: Default::default(),
        });
        let text = app
            .system_info(80)
            .iter()
            .map(|row| row.text.as_str())
            .collect::<String>();
        assert!(text.contains("TPM · 设备与固件"));
        assert!(text.contains("TPM 版本：2.0"));
        assert!(text.contains("型号描述：N/A"));
        assert!(text.contains("权限不足"));
        assert!(!text.contains("漏洞与缓解"));

        app.snapshot.as_mut().unwrap().memory_modules =
            vec![ltaskmgr_monitor::hardware_info::MemoryModule {
                name: "DIMM 0".into(),
                speed: "3200 MT/s".into(),
                part_number: Some("TEST-32G".into()),
                capacity: Some(32 * 1024 * 1024 * 1024),
            }];
        let wide = app.system_info(80);
        assert!(wide.iter().any(|row| row.text.contains("内存条")
            && row.text.contains("速率")
            && row.text.contains("型号")
            && row.text.contains("容量")));
        assert!(wide.iter().any(|row| row.text.contains("DIMM 0")
            && row.text.contains("3200 MT/s")
            && row.text.contains("TEST-32G")));
        let narrow = app.system_info(40);
        assert!(
            narrow
                .iter()
                .any(|row| row.text.contains("速率 │ 3200 MT/s"))
        );
        assert!(
            narrow
                .iter()
                .any(|row| row.text.contains("型号 │ TEST-32G"))
        );

        app.snapshot.as_mut().unwrap().cpu_info.vulnerabilities =
            vec![("Spectre v2".into(), "Mitigation: enabled".into())];
        let text = app
            .system_info(80)
            .iter()
            .map(|row| row.text.as_str())
            .collect::<String>();
        assert!(text.contains("漏洞与缓解"));
        assert!(text.contains("Spectre v2"));

        for notes in [
            vec![],
            vec!["未发现系统导出的 TPM 设备".into()],
            vec!["TPM 设备信息读取：未检测到可用 TPM（TBS 0x8028400F）".into()],
        ] {
            app.snapshot.as_mut().unwrap().tpm = ltaskmgr_monitor::tpm::Report {
                devices: vec![],
                notes,
            };
            let text = app
                .system_info(80)
                .iter()
                .map(|row| row.text.as_str())
                .collect::<String>();
            assert!(!text.contains("TPM · 设备与固件"));
        }

        app.snapshot.as_mut().unwrap().tpm.devices = vec![ltaskmgr_monitor::tpm::Device {
            name: "TPM 1 · 仅 SMBIOS 固件记录".into(),
            ..Default::default()
        }];
        let text = app
            .system_info(80)
            .iter()
            .map(|row| row.text.as_str())
            .collect::<String>();
        assert!(!text.contains("TPM · 设备与固件"));

        app.snapshot.as_mut().unwrap().tpm.devices.clear();
        app.snapshot.as_mut().unwrap().tpm.notes = vec!["TPM 读取失败：访问权限不足".into()];
        let text = app
            .system_info(80)
            .iter()
            .map(|row| row.text.as_str())
            .collect::<String>();
        assert!(text.contains("TPM 读取失败：访问权限不足"));
    }

    #[test]
    fn resources_hide_absent_gpu_but_keep_collection_error() {
        let mut app = App::new(Duration::from_secs(1));
        app.update(Snapshot {
            at: std::time::Instant::now(),
            cpu: 0.0,
            cores: vec![],
            cpu_info: Default::default(),
            memory_modules: vec![],
            memory_used: 0,
            memory_total: 0,
            swap_used: 0,
            swap_total: 0,
            networks: vec![],
            processes: vec![],
            disks: vec![],
            gpus: vec![],
            sensors: vec![],
            notes: vec!["GPU: 设备枚举失败".into(), "树莓派: 固件查询失败".into()],
            smart: Default::default(),
            tpm: Default::default(),
            buses: Default::default(),
        });
        let (rows, anchors) = app.resources(80);
        let text = rows.iter().map(|row| row.text.as_str()).collect::<String>();
        assert!(!text.contains("GPU · 图形处理器"));
        assert!(!anchors.iter().any(|(key, _)| *key == 'g'));
        assert!(text.contains("GPU: 设备枚举失败"));
        assert!(!text.contains("树莓派:"));

        app.snapshot.as_mut().unwrap().gpus.push(crate::model::Gpu {
            id: "gpu0".into(),
            name: "测试 GPU".into(),
            ..Default::default()
        });
        let (rows, anchors) = app.resources(80);
        let text = rows.iter().map(|row| row.text.as_str()).collect::<String>();
        assert!(text.contains("GPU · 图形处理器"));
        assert!(anchors.iter().any(|(key, _)| *key == 'g'));
    }

    #[test]
    fn bus_collapse_and_search_preserve_paths_and_state_after_refresh() {
        use ltaskmgr_monitor::buses::{Device, State};
        let node = |id: &str, parent: Option<&str>| Device {
            id: id.into(),
            parent_id: parent.map(str::to_owned),
            name: format!("node-{id}"),
            bus: "PCI".into(),
            ..Device::default()
        };
        let state = State {
            devices: vec![
                node("root", None),
                node("bridge", Some("root")),
                Device {
                    model: Some("中文显卡".into()),
                    driver: Some("i915".into()),
                    ..node("gpu", Some("bridge"))
                },
                node("other", Some("root")),
            ],
            error: None,
        };
        let mut app = App::new(Duration::from_secs(1));
        app.update(Snapshot {
            at: std::time::Instant::now(),
            cpu: 0.0,
            cores: vec![],
            cpu_info: Default::default(),
            memory_modules: vec![],
            memory_used: 0,
            memory_total: 0,
            swap_used: 0,
            swap_total: 0,
            networks: vec![],
            processes: vec![],
            disks: vec![],
            gpus: vec![],
            sensors: vec![],
            notes: vec![],
            smart: Default::default(),
            tpm: Default::default(),
            buses: state,
        });
        app.input(Key::Char('7'), 100, 30);
        app.input(Key::Char('c'), 100, 30);
        assert_eq!(app.bus_view(100).nodes.len(), 1);
        assert_eq!(app.bus_selected.as_deref(), Some("root"));
        app.input(Key::Right, 100, 30);
        assert_eq!(app.bus_view(100).nodes.len(), 3);
        app.input(Key::Right, 100, 30);
        assert_eq!(app.bus_selected.as_deref(), Some("bridge"));
        app.input(Key::Enter, 100, 30);
        assert_eq!(app.bus_view(100).nodes.len(), 4);
        app.input(Key::Left, 100, 30);
        assert_eq!(app.bus_view(100).nodes.len(), 3);
        let collapsed = app.bus_collapsed.clone();
        app.input(Key::Char('/'), 100, 30);
        for c in "中文".chars() {
            app.input(Key::Char(c), 100, 30);
        }
        let filtered: Vec<_> = app
            .bus_view(100)
            .nodes
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(filtered, ["root", "bridge", "gpu"]);
        assert_eq!(app.bus_collapsed, collapsed);
        app.input(Key::Enter, 100, 30);
        app.input(Key::End, 100, 30);
        assert_eq!(app.bus_selected.as_deref(), Some("gpu"));
        app.render(100, 20);
        app.input(Key::Escape, 100, 30);
        assert_eq!(app.bus_selected.as_deref(), Some("bridge"));
        assert_eq!(app.bus_collapsed, collapsed);
        assert_eq!(app.bus_view(100).nodes.len(), 3);
        let mut refreshed = app.snapshot.clone().unwrap();
        refreshed.buses.devices.reverse();
        app.update(refreshed);
        assert_eq!(app.bus_selected.as_deref(), Some("bridge"));
        assert_eq!(app.bus_collapsed, collapsed);
        app.input(Key::Char('/'), 100, 30);
        for c in "I915".chars() {
            app.input(Key::Char(c), 100, 30);
        }
        assert_eq!(app.bus_view(100).nodes.len(), 3);
        app.input(Key::Char('x'), 100, 30);
        assert!(app.bus_view(100).nodes.is_empty());
        assert!(
            app.bus_view(100)
                .rows
                .iter()
                .any(|r| r.text.contains("未找到"))
        );
        app.input(Key::Backspace, 100, 30);
        assert_eq!(app.bus_view(100).nodes.len(), 3);
        app.input(Key::Escape, 100, 30);
        app.input(Key::Char('e'), 100, 30);
        assert_eq!(app.bus_view(100).nodes.len(), 4);
        assert!(app.bus_collapsed.is_empty());
        let mut mixed = app.snapshot.clone().unwrap();
        mixed.buses.devices.push(Device {
            bus: "USB".into(),
            ..node("usb", Some("root"))
        });
        mixed.buses.devices.push(Device {
            bus: "HID".into(),
            ..node("hid", Some("usb"))
        });
        app.update(mixed);
        assert_eq!(app.bus_view(100).nodes.len(), 6);
        app.input(Key::Char('p'), 100, 30);
        assert_eq!(app.bus_view(100).nodes.len(), 4);
        app.input(Key::End, 100, 30);
        let pci_selection = app.bus_selected.clone();
        app.input(Key::Char('u'), 100, 30);
        assert_eq!(
            app.bus_view(100)
                .nodes
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            ["usb", "hid"]
        );
        app.input(Key::End, 100, 30);
        assert_eq!(app.bus_selected.as_deref(), Some("hid"));
        app.input(Key::Char('p'), 100, 30);
        assert_eq!(app.bus_selected, pci_selection);
        app.input(Key::Char('u'), 100, 30);
        assert_eq!(app.bus_selected.as_deref(), Some("hid"));
        app.input(Key::Char('a'), 100, 30);
        assert_eq!(app.bus_view(100).nodes.len(), 6);
    }

    #[test]
    fn small_terminal_and_search_accept_unicode() {
        let mut app = App::new(Duration::from_secs(1));
        assert!(app.render(20, 8)[0].text.contains("终端太小"));
        app.input(Key::Char('/'), 100, 30);
        app.input(Key::Char('中'), 100, 30);
        app.input(Key::Char('文'), 100, 30);
        app.input(Key::Backspace, 100, 30);
        assert_eq!(app.query, "中");
        app.input(Key::Escape, 100, 30);
        assert!(app.query.is_empty());
    }
    #[test]
    fn confirmation_captures_identity_and_defaults_to_cancel() {
        let mut app = App::new(Duration::from_secs(1));
        app.pending = Some(Pending {
            target: Identity {
                pid: 123,
                start: 45,
            },
            name: "fixture".into(),
            action: Action::Kill,
        });
        assert!(matches!(app.input(Key::Enter, 100, 30), Effect::None));
        assert!(app.pending.is_none());
        app.pending = Some(Pending {
            target: Identity {
                pid: 123,
                start: 45,
            },
            name: "fixture".into(),
            action: Action::Kill,
        });
        assert!(matches!(
            app.input(Key::Char('y'), 100, 30),
            Effect::Worker(Command::Act(
                Identity {
                    pid: 123,
                    start: 45
                },
                Action::Kill
            ))
        ));
    }
    #[test]
    fn chart_distinguishes_zero_and_unavailable() {
        let rows = chart(&[None, Some(0.0), Some(100.0)], 100.0, 2);
        assert!(rows.iter().all(|row| row.starts_with(' ')));
        assert_ne!(rows[1].chars().nth(1), Some(' '));
        assert_ne!(rows[0].chars().nth(2), Some(' '));
    }

    #[test]
    fn steep_lines_are_connected_but_missing_columns_stay_blank() {
        let slope = chart(&[Some(0.0), Some(100.0)], 100.0, 5);
        assert!(slope.iter().all(|row| !row.trim().is_empty()));
        let gap = chart(&[Some(0.0), None, Some(100.0)], 100.0, 5);
        assert!(gap.iter().all(|row| row.chars().nth(1) == Some(' ')));
    }
}
