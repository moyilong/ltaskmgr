use serde_json::Value;
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Passed,
    Warning,
    Failed,
    Unknown,
}
impl Health {
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => "正常",
            Self::Warning => "注意",
            Self::Failed => "故障",
            Self::Unknown => "未知",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Attribute {
    pub id: u64,
    pub name: String,
    pub value: String,
    pub worst: String,
    pub threshold: String,
    pub raw: String,
    pub failed: bool,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub path: String,
    pub model: String,
    pub serial: String,
    pub protocol: String,
    pub health: Health,
    pub values: Vec<(String, String)>,
    pub attributes: Vec<Attribute>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub devices: Vec<Device>,
    pub message: Option<String>,
    pub loading: bool,
}

pub struct Monitor {
    state: Arc<Mutex<State>>,
    refresh: SyncSender<()>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}
impl Monitor {
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(State {
            loading: true,
            ..State::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (refresh, inbox) = mpsc::sync_channel(1);
        let shared = Arc::clone(&state);
        let cancelled = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            loop {
                if cancelled.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(mut state) = shared.lock() {
                    state.loading = true;
                }
                let result = read_all(&cancelled);
                if let Ok(mut state) = shared.lock() {
                    *state = result;
                }
                match inbox.recv_timeout(Duration::from_secs(60)) {
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    _ => continue,
                }
            }
        });
        Self {
            state,
            refresh,
            stop,
            worker: Some(worker),
        }
    }
    pub fn state(&self) -> State {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
    pub fn refresh(&self) {
        let _ = self.refresh.try_send(());
    }
    pub fn wait(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while self.state().loading && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.refresh.try_send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn find_tool() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("LTASKMGR_SMARTCTL") {
        return Some(path.into());
    }
    let filename = if cfg!(windows) {
        "smartctl.exe"
    } else {
        "smartctl"
    };
    let mut folders: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).collect())
        .unwrap_or_default();
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        folders.push(parent.into());
    }
    if cfg!(windows) {
        for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(root) = std::env::var_os(variable) {
                folders.push(PathBuf::from(root).join("smartmontools/bin"));
            }
        }
    } else {
        folders.extend(
            [
                "/usr/sbin",
                "/usr/local/sbin",
                "/opt/homebrew/sbin",
                "/opt/local/sbin",
            ]
            .map(PathBuf::from),
        );
    }
    folders
        .into_iter()
        .map(|folder| folder.join(filename))
        .find(|path| path.is_file())
}

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run(tool: &Path, args: &[&str], stop: &AtomicBool) -> Result<(Value, u8), String> {
    let mut command = Command::new(tool);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = Running(
        command
            .spawn()
            .map_err(|e| format!("无法启动 smartctl：{e}"))?,
    );
    let stdout = child.0.stdout.take().ok_or("无法读取 smartctl 输出")?;
    // Drain concurrently so large attribute/error logs cannot fill the pipe and deadlock.
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        stdout
            .take(4 * 1024 * 1024)
            .read_to_end(&mut output)
            .map(|_| output)
    });
    let deadline = Instant::now() + Duration::from_secs(8);
    let status = loop {
        match child.0.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                drop(child);
                let _ = reader.join();
                return Err(error.to_string());
            }
        }
        if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
            drop(child);
            let _ = reader.join();
            return Err("SMART 读取超时或已取消".into());
        }
        thread::sleep(Duration::from_millis(25));
    };
    let output = reader
        .join()
        .map_err(|_| "SMART 输出读取失败")?
        .map_err(|e| e.to_string())?;
    let json = serde_json::from_slice(&output)
        .map_err(|_| "smartctl 未返回有效 JSON；需要 smartmontools 7.0 或更新版本".to_string())?;
    Ok((json, status.code().unwrap_or(1).clamp(0, 255) as u8))
}

fn read_all(stop: &AtomicBool) -> State {
    let Some(tool) = find_tool() else {
        return State {
            message: Some("SMART 不可用：请安装 smartmontools（smartctl）。".into()),
            ..State::default()
        };
    };
    let (scan, status) = match run(&tool, &["--scan-open", "--json"], stop) {
        Ok(value) => value,
        Err(message) => {
            return State {
                message: Some(message),
                ..State::default()
            };
        }
    };
    let devices = match scan_devices(&scan) {
        Ok(devices) => devices,
        Err(message) => {
            return State {
                message: Some(message),
                ..State::default()
            };
        }
    };
    if devices.is_empty() {
        let message = if status & 7 != 0 {
            tool_messages(&scan).unwrap_or_else(|| "SMART 扫描失败，请检查设备访问权限".into())
        } else {
            "未发现可读取 SMART 的物理磁盘；请检查权限或连接方式".into()
        };
        return State {
            message: Some(message),
            ..State::default()
        };
    }
    let mut state = State::default();
    for (path, kind) in devices {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let mut args = vec!["--xall", "--json"];
        if !kind.is_empty() {
            args.extend(["--device", &kind]);
        }
        args.extend(["--", &path]);
        let report = match run(&tool, &args, stop) {
            Ok((json, code)) => parse_device(&path, &kind, &json, code),
            Err(error) => Device {
                path: path.clone(),
                model: "未知磁盘".into(),
                serial: String::new(),
                protocol: kind,
                health: Health::Unknown,
                values: Vec::new(),
                attributes: Vec::new(),
                error: Some(error),
            },
        };
        state.devices.push(report);
    }
    state
}

fn scan_devices(scan: &Value) -> Result<Vec<(String, String)>, String> {
    let Some(devices) = scan.get("devices").and_then(Value::as_array) else {
        return Err(tool_messages(scan)
            .unwrap_or_else(|| "SMART 扫描未返回设备列表，请检查访问权限".into()));
    };
    let mut result = Vec::new();
    for device in devices {
        if let Some(name) = device["name"].as_str().filter(|v| !v.is_empty()) {
            let kind = device["type"].as_str().unwrap_or("");
            let identity = (name.to_string(), kind.to_string());
            if !result.contains(&identity) {
                result.push(identity);
            }
        }
    }
    Ok(result)
}

fn tool_messages(json: &Value) -> Option<String> {
    let messages = json.pointer("/smartctl/messages")?.as_array()?;
    let errors: Vec<_> = messages
        .iter()
        .filter(|m| m["severity"].as_str() == Some("error"))
        .filter_map(|m| m["string"].as_str())
        .collect();
    (!errors.is_empty()).then(|| errors.join("；"))
}

fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}
fn field(json: &Value, path: &str) -> Option<String> {
    value_text(json.pointer(path)?)
}
fn count(json: &Value, path: &str) -> Option<u128> {
    field(json, path)?.parse().ok()
}

fn data_size(count: u128, unit_bytes: u64) -> String {
    // Convert before multiplying so even a 128-bit NVMe counter cannot overflow.
    let mut value = count as f64 * unit_bytes as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if value < 999.995 || unit == "TB" {
            return format!("{value:.2} {unit}");
        }
        value /= 1000.0;
    }
    unreachable!()
}

fn ata_data_totals(json: &Value) -> Vec<(String, String)> {
    let mut values = Vec::new();
    // ACS device statistics define these as logical sectors. SMART attribute
    // IDs 241/242 alone do not define a byte unit across all manufacturers.
    if let Some(sector_bytes) = json["logical_block_size"].as_u64().filter(|n| *n > 0)
        && let Some(pages) = json
            .pointer("/ata_device_statistics/pages")
            .and_then(Value::as_array)
    {
        for entry in pages
            .iter()
            .filter_map(|page| page["table"].as_array())
            .flatten()
        {
            if entry.pointer("/flags/valid") != Some(&Value::Bool(true))
                || entry.pointer("/flags/normalized") == Some(&Value::Bool(true))
            {
                continue;
            }
            let label = match entry["name"].as_str() {
                Some("Logical Sectors Read") => "累计读取",
                Some("Logical Sectors Written") => "累计写入",
                _ => continue,
            };
            if let Some(value) = count(entry, "/value") {
                values.push((label.into(), data_size(value, sector_bytes)));
            }
        }
    }
    // Some SSDs export explicitly named byte units in vendor attributes.
    if let Some(table) = json
        .pointer("/ata_smart_attributes/table")
        .and_then(Value::as_array)
    {
        for attribute in table {
            let (label, unit) = match attribute["name"].as_str() {
                Some("Host_Reads_32MiB") => ("累计读取", 32 * 1024 * 1024),
                Some("Host_Writes_32MiB") => ("累计写入", 32 * 1024 * 1024),
                Some("Host_Reads_GiB") => ("累计读取", 1024 * 1024 * 1024),
                Some("Host_Writes_GiB") => ("累计写入", 1024 * 1024 * 1024),
                _ => continue,
            };
            if !values.iter().any(|(key, _)| key == label)
                && let Some(value) = count(attribute, "/raw/value")
            {
                values.push((label.into(), data_size(value, unit)));
            }
        }
    }
    values
}

fn parse_device(path: &str, kind: &str, json: &Value, status: u8) -> Device {
    let nvme = json.get("nvme_smart_health_information_log");
    let mut health = match json
        .pointer("/smart_status/passed")
        .and_then(Value::as_bool)
    {
        Some(true) => Health::Passed,
        Some(false) => Health::Failed,
        None => Health::Unknown,
    };
    let mut values = Vec::new();
    let mut add = |label: &str, paths: &[&str], suffix: &str| {
        if let Some(value) = paths.iter().find_map(|path| field(json, path)) {
            values.push((label.into(), format!("{value}{suffix}")));
        }
    };
    add(
        "温度",
        &[
            "/temperature/current",
            "/nvme_smart_health_information_log/temperature",
        ],
        " °C",
    );
    add(
        "通电时间",
        &[
            "/power_on_time/hours",
            "/nvme_smart_health_information_log/power_on_hours",
        ],
        " 小时",
    );
    add(
        "通电次数",
        &[
            "/power_cycle_count",
            "/nvme_smart_health_information_log/power_cycles",
        ],
        "",
    );
    add("固件", &["/firmware_version"], "");
    add(
        "ATA 错误日志",
        &[
            "/ata_smart_error_log/summary/count",
            "/ata_smart_error_log/extended/count",
        ],
        "",
    );
    add(
        "最近自检",
        &["/ata_smart_self_test_log/standard/table/0/status/string"],
        "",
    );
    if let Some(capacity) = count(json, "/user_capacity/bytes") {
        values.push(("容量".into(), data_size(capacity, 1)));
    }
    if nvme.is_none() {
        values.extend(ata_data_totals(json));
    }
    let mut attributes = Vec::new();
    if let Some(table) = json
        .pointer("/ata_smart_attributes/table")
        .and_then(Value::as_array)
    {
        for attribute in table {
            let id = attribute["id"].as_u64().unwrap_or(0);
            let failure = attribute["when_failed"].as_str().unwrap_or("-");
            let failed = !matches!(failure, "" | "-");
            if failure == "now" {
                health = Health::Failed;
            } else if health != Health::Failed
                && (failed
                    || (matches!(id, 5 | 187 | 197 | 198 | 199)
                        && count(attribute, "/raw/value").is_some_and(|n| n > 0)))
            {
                health = Health::Warning;
            }
            let display = |key: &str| value_text(&attribute[key]).unwrap_or_else(|| "—".into());
            attributes.push(Attribute {
                id,
                name: display("name"),
                value: display("value"),
                worst: display("worst"),
                threshold: display("thresh"),
                raw: field(attribute, "/raw/string")
                    .or_else(|| field(attribute, "/raw/value"))
                    .unwrap_or_else(|| "—".into()),
                failed,
            });
        }
    }
    if let Some(log) = nvme {
        if let Some(warning) = count(log, "/critical_warning") {
            values.push(("关键警告".into(), format!("0x{warning:02X}")));
            if warning != 0 && health != Health::Failed {
                health = Health::Warning;
            }
        }
        for (key, label, suffix) in [
            ("available_spare", "可用备用空间", "%"),
            ("available_spare_threshold", "备用空间阈值", "%"),
            ("percentage_used", "已用寿命", "%"),
            ("unsafe_shutdowns", "非正常关机", ""),
            ("media_errors", "介质 / 数据完整性错误", ""),
            ("num_err_log_entries", "错误日志条目", ""),
            ("host_reads", "主机读取命令", ""),
            ("host_writes", "主机写入命令", ""),
            ("controller_busy_time", "控制器忙碌时间", " 分钟"),
            ("warning_temp_time", "温度警告时间", " 分钟"),
            ("critical_comp_time", "临界温度时间", " 分钟"),
        ] {
            if let Some(value) = value_text(&log[key]) {
                values.push((label.into(), format!("{value}{suffix}")));
            }
        }
        for (key, label) in [
            ("/data_units_read", "累计读取"),
            ("/data_units_written", "累计写入"),
        ] {
            if let Some(value) = count(log, key) {
                values.push((label.into(), data_size(value, 512_000)));
            }
        }
        if health != Health::Failed
            && (count(log, "/percentage_used").is_some_and(|n| n >= 100)
                || count(log, "/media_errors").is_some_and(|n| n > 0))
        {
            health = Health::Warning;
        }
    }
    if status & (8 | 16) != 0 {
        health = Health::Failed;
    } else if status & 0xe0 != 0 && health != Health::Failed {
        health = Health::Warning;
    }
    // smartctl uses a bit mask: health/error-log flags are data, not command failures.
    let error = if status & 3 != 0 {
        health = Health::Unknown;
        Some(
            tool_messages(json)
                .unwrap_or_else(|| "无法打开磁盘；请使用管理员/root 权限读取 SMART".into()),
        )
    } else if status & 4 != 0 {
        Some(tool_messages(json).unwrap_or_else(|| "部分 SMART 信息无法读取".into()))
    } else if json.pointer("/smart_support/available") == Some(&Value::Bool(false)) {
        health = Health::Unknown;
        Some("此设备未提供 SMART".into())
    } else {
        None
    };
    Device {
        path: path.into(),
        model: field(json, "/model_name")
            .or_else(|| field(json, "/scsi_model_name"))
            .unwrap_or_else(|| "未知磁盘".into()),
        serial: field(json, "/serial_number").unwrap_or_default(),
        protocol: if nvme.is_some() {
            "NVMe".into()
        } else if json.get("sata_version").is_some() {
            "SATA".into()
        } else {
            field(json, "/device/protocol").unwrap_or_else(|| kind.into())
        },
        health,
        values,
        attributes,
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn subprocess_health_exit_code_keeps_json() {
        #[cfg(windows)]
        let (tool, args) = (
            Path::new("powershell.exe"),
            vec![
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Write-Output '{\"smart_status\":{\"passed\":false}}'; exit 8",
            ],
        );
        #[cfg(unix)]
        let (tool, args) = (
            Path::new("sh"),
            vec![
                "-c",
                "printf '%s' '{\"smart_status\":{\"passed\":false}}'; exit 8",
            ],
        );
        let (json, status) = run(tool, &args, &AtomicBool::new(false)).unwrap();
        assert_eq!(status, 8);
        assert_eq!(
            parse_device("/dev/test", "ata", &json, status).health,
            Health::Failed
        );
    }
    #[test]
    fn current_failing_attributes_and_historical_errors_are_distinct() {
        assert_eq!(
            parse_device("/dev/test", "ata", &json!({}), 16).health,
            Health::Failed
        );
        assert_eq!(
            parse_device("/dev/test", "ata", &json!({}), 64).health,
            Health::Warning
        );
        let healthy = parse_device(
            "/dev/test",
            "nvme",
            &json!({"smart_status":{"passed":true},
            "nvme_smart_health_information_log":{"critical_warning":0,"percentage_used":0,"media_errors":0}}),
            0,
        );
        assert_eq!(healthy.health, Health::Passed);
        assert!(healthy.values.contains(&("已用寿命".into(), "0%".into())));
    }

    #[test]
    fn ata_attributes_and_nonzero_health_status_are_preserved() {
        let data = json!({"model_name":"SATA SSD", "sata_version":{"string":"SATA 3.3"}, "smart_status":{"passed":false},
        "temperature":{"current":38}, "power_on_time":{"hours":900}, "ata_smart_attributes":{"table":[
            {"id":5,"name":"Reallocated_Sector_Ct","value":99,"worst":99,"thresh":10,"when_failed":"-","raw":{"value":3,"string":"3"}},
            {"id":197,"name":"Current_Pending_Sector","value":1,"worst":1,"thresh":5,"when_failed":"now","raw":{"value":2}}
        ]}});
        let device = parse_device("/dev/sda", "sat", &data, 24);
        assert_eq!(device.health, Health::Failed);
        assert_eq!(device.protocol, "SATA");
        assert_eq!(device.attributes.len(), 2);
        assert!(device.attributes[1].failed);
        assert!(device.error.is_none());
        assert!(device.values.contains(&("温度".into(), "38 °C".into())));
    }
    #[test]
    fn nvme_endurance_errors_and_large_counters() {
        let json: Value = serde_json::from_str(r#"{"model_name":"NVMe SSD","smart_status":{"passed":true},
          "nvme_smart_health_information_log":{"temperature":42,"critical_warning":0,"percentage_used":105,
          "available_spare":99,"media_errors":2,"data_units_written":184467440737095516160}}"#).unwrap();
        let device = parse_device("/dev/nvme0", "nvme", &json, 0);
        assert_eq!(device.protocol, "NVMe");
        assert_eq!(device.health, Health::Warning);
        assert!(
            device
                .values
                .contains(&("累计写入".into(), data_size(184467440737095516160, 512_000)))
        );
    }
    #[test]
    fn smart_read_write_units_are_scaled_without_scaling_command_counts() {
        for (bytes, expected) in [
            (0, "0.00 B"),
            (1000, "1.00 KB"),
            (1_000_000, "1.00 MB"),
            (1_000_000_000, "1.00 GB"),
            (1_000_000_000_000, "1.00 TB"),
        ] {
            assert_eq!(data_size(bytes, 1), expected);
        }
        assert!(data_size(u128::MAX, 512_000).ends_with(" TB"));
        let device = parse_device(
            "/dev/nvme0",
            "nvme",
            &json!({
                "nvme_smart_health_information_log": {
                    "data_units_read": 2000, "data_units_written": 2000000,
                    "host_reads": 123, "host_writes": 456
                }
            }),
            0,
        );
        assert!(
            device
                .values
                .contains(&("累计读取".into(), "1.02 GB".into()))
        );
        assert!(
            device
                .values
                .contains(&("累计写入".into(), "1.02 TB".into()))
        );
        assert!(
            device
                .values
                .contains(&("主机读取命令".into(), "123".into()))
        );
        assert!(
            device
                .values
                .contains(&("主机写入命令".into(), "456".into()))
        );
    }

    #[test]
    fn sata_totals_use_valid_sector_statistics_or_explicit_vendor_units() {
        let json = json!({
            "logical_block_size": 4096,
            "ata_device_statistics": {"pages": [{"table": [
                {"name":"Logical Sectors Read","value":1000,"flags":{"valid":true,"normalized":false}},
                {"name":"Logical Sectors Written","value":999999999,"flags":{"valid":false}},
                {"name":"Logical Sectors Written","value":100,"flags":{"valid":true,"normalized":true}}
            ]}]},
            "ata_smart_attributes": {"table": [
                {"id":242,"name":"Host_Reads_32MiB","raw":{"value":32000}},
                {"id":241,"name":"Host_Writes_GiB","raw":{"value":2048}}
            ]}
        });
        let device = parse_device("/dev/sda", "sat", &json, 0);
        assert!(
            device
                .values
                .contains(&("累计读取".into(), "4.10 MB".into()))
        );
        assert!(
            device
                .values
                .contains(&("累计写入".into(), "2.20 TB".into()))
        );
        assert_eq!(
            device
                .values
                .iter()
                .filter(|(label, _)| label == "累计读取")
                .count(),
            1
        );
        assert_eq!(device.attributes[0].raw, "32000");
        let ambiguous = parse_device(
            "/dev/sdb",
            "sat",
            &json!({
                "ata_smart_attributes":{"table":[
                    {"id":241,"name":"Total_LBAs_Written","raw":{"value":2000}}
                ]}
            }),
            0,
        );
        assert!(ambiguous.values.is_empty());
        assert_eq!(ambiguous.attributes[0].raw, "2000");
    }

    #[test]
    fn missing_data_is_not_healthy_or_zero() {
        let device = parse_device("/dev/sda", "ata", &json!({}), 0);
        assert_eq!(device.health, Health::Unknown);
        assert!(device.values.is_empty());
        let denied = parse_device(
            "/dev/sda",
            "ata",
            &json!({"smartctl":{"messages":[{"severity":"error","string":"Permission denied"}]}}),
            2,
        );
        assert_eq!(denied.health, Health::Unknown);
        assert!(denied.error.unwrap().contains("Permission denied"));
    }
    #[test]
    fn scan_preserves_transport_and_deduplicates() {
        let scan = json!({"devices":[{"name":"/dev/sda","type":"sat"},{"name":"/dev/nvme0","type":"nvme"},{"name":"/dev/sda","type":"sat"}]});
        assert_eq!(
            scan_devices(&scan).unwrap(),
            vec![
                ("/dev/sda".into(), "sat".into()),
                ("/dev/nvme0".into(), "nvme".into())
            ]
        );
    }
}
