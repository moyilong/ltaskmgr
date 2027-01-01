//! Shared collection library and C ABI for LTaskMgr.
pub mod buses;
pub mod collector;
mod embedded_ids;
pub mod ffi;
#[cfg(any(target_os = "linux", test))]
mod gpu_dbus;
#[cfg(any(target_os = "linux", test))]
mod gpu_sysfs;
mod gpu_temperature;
mod hardware;
pub mod hardware_info;
pub mod json;
#[cfg(windows)]
mod libre_hardware_monitor;
#[cfg(any(target_os = "linux", test))]
mod linux_disks;
pub mod model;
mod oui;
pub mod smart;
// #[path = "tools/tpm.rs"]
pub mod tpm;
mod vcgencmd;

use std::time::{Duration, Instant};

/// A persistent sampler. Reuse it to obtain meaningful CPU and I/O deltas.
pub struct Monitor {
    collector: collector::Collector,
    interval: Duration,
    previous: Instant,
}

impl Monitor {
    /// Creates the collector without entering terminal mode.
    /// Supported intervals are 500, 1000, 2000 and 5000 milliseconds.
    pub fn new(interval: Duration) -> Result<Self, String> {
        if ![500, 1000, 2000, 5000]
            .map(Duration::from_millis)
            .contains(&interval)
        {
            return Err("刷新间隔必须为 500、1000、2000 或 5000 毫秒".into());
        }
        let collector = collector::Collector::new()?;
        Ok(Self {
            collector,
            interval,
            previous: Instant::now(),
        })
    }

    /// Blocks until the next sampling interval, then returns one compact JSON object.
    /// The string has no trailing newline; unavailable optional readings are JSON null.
    pub fn sample_json(&mut self) -> String {
        std::thread::sleep(self.interval.saturating_sub(self.previous.elapsed()));
        let snapshot = self.collector.sample();
        let elapsed = snapshot.at.saturating_duration_since(self.previous);
        self.previous = snapshot.at;
        json::snapshot(&snapshot, elapsed).to_string()
    }
}
