//! Optional, read-only LibreHardwareMonitor WMI sensor source on Windows.
use crate::model::Sensor;
use serde_json::Value;
use std::{
    collections::HashSet,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

const SCRIPT: &str = "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; @(Get-CimInstance -Namespace root/LibreHardwareMonitor -ClassName Sensor | Select-Object Identifier,Name,SensorType,Value) | ConvertTo-Json -Compress -Depth 3";

pub struct Monitor {
    receiver: Option<Receiver<Vec<Sensor>>>,
    last_start: Option<Instant>,
    sensors: Vec<Sensor>,
}

impl Monitor {
    pub fn new() -> Self {
        Self {
            receiver: None,
            last_start: None,
            sensors: Vec::new(),
        }
    }

    pub fn poll(&mut self) -> &[Sensor] {
        if let Some(receiver) = &self.receiver {
            match receiver.try_recv() {
                Ok(sensors) => {
                    self.sensors = sensors;
                    self.receiver = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.sensors.clear();
                    self.receiver = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.receiver.is_none()
            && self.last_start.is_none_or(|at| {
                at.elapsed()
                    >= if self.sensors.is_empty() {
                        Duration::from_secs(30)
                    } else {
                        Duration::from_secs(5)
                    }
            })
        {
            let (sender, receiver) = mpsc::channel();
            self.receiver = Some(receiver);
            self.last_start = Some(Instant::now());
            thread::spawn(move || {
                let _ = sender.send(read());
            });
        }
        &self.sensors
    }
}

fn read() -> Vec<Sensor> {
    use std::os::windows::process::CommandExt;
    let path = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    if !path.is_file() {
        return Vec::new();
    }
    let mut child = match Command::new(path)
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return Vec::new(),
    };
    let stdout = child.stdout.take();
    let reader = thread::spawn(move || {
        use std::io::Read;
        let mut bytes = Vec::new();
        if let Some(stdout) = stdout {
            let _ = stdout.take(1024 * 1024 + 1).read_to_end(&mut bytes);
        }
        bytes
    });
    let deadline = Instant::now() + Duration::from_secs(4);
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let bytes = reader.join().unwrap_or_default();
    if !success || bytes.len() > 1024 * 1024 {
        return Vec::new();
    }
    parse(&String::from_utf8_lossy(&bytes))
}

fn parse(text: &str) -> Vec<Sensor> {
    let Ok(data) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let items = match &data {
        Value::Array(items) => items.as_slice(),
        Value::Object(_) => std::slice::from_ref(&data),
        _ => return Vec::new(),
    };
    let mut seen = HashSet::new();
    let mut sensors = Vec::new();
    for item in items {
        let Some(id) = item
            .get("Identifier")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let Some(value) = item
            .get("Value")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
        else {
            continue;
        };
        let (kind, unit) = match item.get("SensorType").and_then(Value::as_str) {
            Some("Temperature") => ("温度", "°C"),
            Some("Fan") => ("风扇", "RPM"),
            Some("Voltage") => ("电压", "V"),
            Some("Current") => ("电流", "A"),
            Some("Power") => ("功率", "W"),
            Some("Clock") => ("频率", "MHz"),
            _ => continue,
        };
        let name = item
            .get("Name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        sensors.push(Sensor {
            name: format!("LibreHardwareMonitor · {id} · {name}"),
            kind,
            value,
            unit,
            limit: None,
        });
    }
    sensors
}

/// Only collapse readings when their identity is unambiguous.
pub fn merge(sensors: &mut Vec<Sensor>, extra: &[Sensor]) {
    for sensor in extra {
        let duplicate = sensors.iter().any(|native| {
            native.kind == sensor.kind
                && native.unit == sensor.unit
                && native.name.eq_ignore_ascii_case(
                    sensor.name.rsplit_once(" · ").map_or("", |(_, name)| name),
                )
        });
        if !duplicate {
            sensors.push(sensor.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_values_and_discards_missing_or_duplicate_ids() {
        let sensors = parse(
            r#"[{"Identifier":"/cpu/0/temperature/0","Name":"CPU Package","SensorType":"Temperature","Value":62.5},{"Identifier":"/cpu/0/temperature/0","Name":"CPU Package","SensorType":"Temperature","Value":63},{"Identifier":"/cpu/0/fan/0","Name":"Fan","SensorType":"Fan","Value":1200},{"Identifier":"/cpu/0/temperature/1","Name":"Missing","SensorType":"Temperature","Value":null}]"#,
        );
        assert_eq!(sensors.len(), 2);
        assert_eq!(sensors[0].value, 62.5);
        assert_eq!(sensors[1].unit, "RPM");
    }

    #[test]
    fn merge_keeps_distinct_sensors_and_prefers_exact_native_label() {
        let mut native = vec![Sensor {
            name: "CPU Package".into(),
            kind: "温度",
            value: 60.0,
            unit: "°C",
            limit: None,
        }];
        let extra = parse(
            r#"[{"Identifier":"/cpu/0/temperature/0","Name":"CPU Package","SensorType":"Temperature","Value":61},{"Identifier":"/cpu/0/temperature/1","Name":"CPU Core #1","SensorType":"Temperature","Value":55}]"#,
        );
        merge(&mut native, &extra);
        assert_eq!(native.len(), 2);
        assert_eq!(native[0].value, 60.0);
        assert!(native[1].name.contains("CPU Core #1"));
    }
}
