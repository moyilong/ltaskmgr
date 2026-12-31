#[cfg(target_os = "linux")]
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use crate::model::Sensor;

#[derive(Default)]
pub struct Report {
    pub sensors: Vec<Sensor>,
    pub details: Vec<String>,
}

pub struct Monitor {
    #[cfg(target_os = "linux")]
    path: Option<PathBuf>,
    #[cfg(target_os = "linux")]
    receiver: Option<Receiver<Report>>,
    #[cfg(target_os = "linux")]
    last_start: Option<Instant>,
    report: Report,
}

impl Monitor {
    pub fn new() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            path: find(),
            #[cfg(target_os = "linux")]
            receiver: None,
            #[cfg(target_os = "linux")]
            last_start: None,
            report: Report::default(),
        }
    }

    pub fn poll(&mut self) -> &Report {
        #[cfg(target_os = "linux")]
        {
            if let Some(receiver) = &self.receiver {
                match receiver.try_recv() {
                    Ok(report) => {
                        self.report = report;
                        self.receiver = None;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.receiver = None;
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            if self.receiver.is_none()
                && self
                    .last_start
                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(5))
                && let Some(path) = self.path.clone()
            {
                let (sender, receiver) = mpsc::channel();
                self.receiver = Some(receiver);
                self.last_start = Some(Instant::now());
                thread::spawn(move || {
                    let _ = sender.send(read(&path));
                });
            }
        }
        &self.report
    }
}

#[cfg(target_os = "linux")]
fn find() -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let dirs = std::env::var_os("PATH")
        .map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
        .unwrap_or_default();
    dirs.into_iter()
        .chain([PathBuf::from("/usr/bin"), PathBuf::from("/opt/vc/bin")])
        .map(|dir| dir.join("vcgencmd"))
        .find(|path| {
            path.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        })
}

#[cfg(target_os = "linux")]
fn query(path: &PathBuf, args: &[&str]) -> Result<String, String> {
    let mut child = Command::new(path)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < Duration::from_secs(2) => {}
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("查询超时".into());
            }
            Err(error) => return Err(error.to_string()),
        }
        thread::sleep(Duration::from_millis(20));
    }
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    let text = String::from_utf8_lossy(if output.status.success() {
        &output.stdout
    } else {
        &output.stderr
    });
    if output.status.success() {
        Ok(text.trim().to_owned())
    } else {
        Err(text.trim().to_owned())
    }
}

#[cfg(any(target_os = "linux", test))]
fn number(text: &str, prefix: &str, suffix: &str) -> Option<f64> {
    let value = text
        .trim()
        .strip_prefix(prefix)?
        .strip_suffix(suffix)?
        .parse::<f64>()
        .ok()?;
    value.is_finite().then_some(value)
}

#[cfg(target_os = "linux")]
fn read(path: &PathBuf) -> Report {
    let mut report = Report::default();
    let mut queries: Vec<Vec<&str>> = vec![
        // vec!["commands"],
        vec!["version"],
        vec!["get_throttled"],
        vec!["measure_temp"],
        vec!["get_config", "int"],
        vec!["get_config", "str"],
        vec!["get_mem", "arm"],
        vec!["get_mem", "gpu"],
    ];
    for clock in ["arm", "core", "h264", "isp", "v3d", "uart", "pwm", "emmc"] {
        queries.push(vec!["measure_clock", clock]);
    }
    for rail in ["core", "sdram_c", "sdram_i", "sdram_p"] {
        queries.push(vec!["measure_volts", rail]);
    }
    for codec in ["H264", "MPG2", "WVC1", "MPG4", "MJPG", "WMV9"] {
        queries.push(vec!["codec_enabled", codec]);
    }
    for args in queries {
        let name = args.join(" ");
        match query(path, &args) {
            Ok(value) => {
                let sensor = if args[0] == "measure_temp" {
                    number(&value, "temp=", "'C").map(|value| Sensor {
                        name: "树莓派固件 · 温度".into(),
                        kind: "温度",
                        value,
                        unit: "°C",
                        limit: None,
                    })
                } else if args[0] == "measure_clock" {
                    number(&value, &format!("frequency({})=", args[1]), "").map(|value| Sensor {
                        name: format!("树莓派固件 · {} 时钟", args[1]),
                        kind: "频率",
                        value: value / 1_000_000.0,
                        unit: "MHz",
                        limit: None,
                    })
                } else if args[0] == "measure_volts" {
                    number(&value, "volt=", "V").map(|value| Sensor {
                        name: format!("树莓派固件 · {} 电压", args[1]),
                        kind: "电压",
                        value,
                        unit: "V",
                        limit: None,
                    })
                } else {
                    None
                };
                if let Some(sensor) = sensor {
                    report.sensors.push(sensor);
                } else {
                    for line in value.lines() {
                        report.details.push(format!("树莓派: {name}: {line}"));
                    }
                }
            }
            Err(error) => report.details.push(format!(
                "树莓派: {name}: {}",
                if error.is_empty() {
                    "查询失败"
                } else {
                    &error
                }
            )),
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::number;
    #[test]
    fn parse_firmware_units() {
        assert_eq!(number("temp=47.2'C", "temp=", "'C"), Some(47.2));
        assert_eq!(number("volt=0.8625V", "volt=", "V"), Some(0.8625));
        assert_eq!(number("temp=bad'C", "temp=", "'C"), None);
    }
}
