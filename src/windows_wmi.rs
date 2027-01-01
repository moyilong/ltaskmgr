//! Read-only Windows ACPI thermal zones exposed through the system WMI provider.
use crate::model::Sensor;
use serde_json::Value;
use std::{
    collections::HashSet,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

const SCRIPT: &str = "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; @(Get-CimInstance -Namespace root/wmi -ClassName MSAcpi_ThermalZoneTemperature -ErrorAction SilentlyContinue | Select-Object InstanceName,CurrentTemperature,CriticalTripPoint) | ConvertTo-Json -Compress -Depth 3";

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

fn celsius(raw: &Value) -> Option<f64> {
    let raw = raw.as_f64()?;
    let value = raw / 10.0 - 273.15;
    (value.is_finite() && (-40.0..=150.0).contains(&value)).then_some(value)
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
            .get("InstanceName")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let Some(value) = item.get("CurrentTemperature").and_then(celsius) else {
            continue;
        };
        let limit = item.get("CriticalTripPoint").and_then(celsius);
        let clean_id: String = id.chars().filter(|c| !c.is_control()).collect();
        sensors.push(Sensor {
            name: format!("WMI ACPI 热区 · {clean_id}"),
            kind: "温度",
            value,
            unit: "°C",
            limit,
        });
    }
    sensors
}

pub fn merge(sensors: &mut Vec<Sensor>, extra: &[Sensor]) {
    for sensor in extra {
        if !sensors
            .iter()
            .any(|existing| existing.kind == sensor.kind && existing.name == sensor.name)
        {
            sensors.push(sensor.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_acpi_units_and_ignores_invalid_readings() {
        let sensors = parse(
            r#"[{"InstanceName":"ACPI\\ThermalZone\\TZ00","CurrentTemperature":3032,"CriticalTripPoint":3732},{"InstanceName":"ACPI\\ThermalZone\\TZ00","CurrentTemperature":3042},{"InstanceName":"ACPI\\ThermalZone\\TZ01","CurrentTemperature":0},{"InstanceName":"ACPI\\ThermalZone\\TZ02","CurrentTemperature":null}]"#,
        );
        assert_eq!(sensors.len(), 1);
        assert!((sensors[0].value - 30.05).abs() < 0.001);
        assert!((sensors[0].limit.unwrap() - 100.05).abs() < 0.001);
    }

    #[test]
    fn preserves_distinct_thermal_zones() {
        let extra = parse(
            r#"[{"InstanceName":"TZ00","CurrentTemperature":3032},{"InstanceName":"TZ01","CurrentTemperature":3042}]"#,
        );
        let mut sensors = Vec::new();
        merge(&mut sensors, &extra);
        merge(&mut sensors, &extra);
        assert_eq!(sensors.len(), 2);
    }
}
