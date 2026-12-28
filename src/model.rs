use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub pid: u32,
    pub start: u64,
}

#[derive(Clone, Debug)]
pub struct Process {
    pub identity: Identity,
    pub name: String,
    pub user: String,
    pub status: String,
    pub command: String,
    pub cpu: f64,
    pub memory: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Disk {
    pub id: String,
    pub name: String,
    pub mount: String,
    pub total: u64,
    pub free: u64,
    pub read: Option<f64>,
    pub write: Option<f64>,
    pub busy: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Gpu {
    pub id: String,
    pub name: String,
    pub usage: Option<f64>,
    pub used: Option<u64>,
    pub total: Option<u64>,
    pub temperature: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct Sensor {
    pub name: String,
    pub kind: &'static str,
    pub value: f64,
    pub unit: &'static str,
    pub limit: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub at: Instant,
    pub cpu: f64,
    pub cores: Vec<f64>,
    pub memory_used: u64,
    pub memory_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub recv: Option<f64>,
    pub sent: Option<f64>,
    pub processes: Vec<Process>,
    pub disks: Vec<Disk>,
    pub gpus: Vec<Gpu>,
    pub sensors: Vec<Sensor>,
    pub notes: Vec<String>,
    pub smart: crate::smart::State,
}

pub fn percent(used: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (used as f64 / total as f64 * 100.0).clamp(0.0, 100.0)
    }
}

pub fn rate(now: u64, before: u64, elapsed: Duration) -> f64 {
    if elapsed.is_zero() {
        0.0
    } else {
        now.saturating_sub(before) as f64 / elapsed.as_secs_f64()
    }
}

pub fn bytes(value: f64) -> String {
    let mut value = value.max(0.0);
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < 1024.0 || unit == "TiB" {
            return format!("{value:.1} {unit}");
        }
        value /= 1024.0;
    }
    unreachable!()
}

pub fn speed(value: Option<f64>) -> String {
    value
        .map(|v| format!("{}/s", bytes(v)))
        .unwrap_or_else(|| "N/A".into())
}

#[derive(Default)]
pub struct History {
    series: HashMap<String, VecDeque<(Instant, Option<f64>)>>,
}

impl History {
    pub fn update(&mut self, snapshot: &Snapshot) {
        let mut values = vec![
            ("cpu".into(), Some(snapshot.cpu)),
            (
                "memory".into(),
                Some(percent(snapshot.memory_used, snapshot.memory_total)),
            ),
            ("recv".into(), snapshot.recv),
            ("sent".into(), snapshot.sent),
        ];
        values.extend(
            snapshot
                .gpus
                .iter()
                .map(|g| (format!("gpu:{}", g.id), g.usage)),
        );
        values.extend(snapshot.disks.iter().map(|d| {
            (
                format!("disk:{}", d.id),
                d.read.zip(d.write).map(|(r, w)| r + w),
            )
        }));
        self.series
            .retain(|key, _| values.iter().any(|(k, _)| k == key));
        for (key, value) in values {
            let points = self.series.entry(key).or_default();
            points.push_back((snapshot.at, value));
            while points
                .front()
                .is_some_and(|(at, _)| snapshot.at.duration_since(*at).as_secs_f64() > 60.0)
            {
                points.pop_front();
            }
        }
    }

    // Resample by elapsed time. Empty buckets remain blank, including pauses.
    pub fn buckets(&self, key: &str, end: Instant, width: usize) -> Vec<Option<f64>> {
        let mut result: Vec<Option<f64>> = vec![None; width];
        if width == 0 {
            return result;
        }
        if let Some(points) = self.series.get(key) {
            for &(at, value) in points {
                let age = end.saturating_duration_since(at).as_secs_f64();
                if age > 60.0 {
                    continue;
                }
                let position = ((1.0 - age / 60.0) * width as f64) as usize;
                let slot = &mut result[position.min(width - 1)];
                if let Some(value) = value {
                    *slot = Some(slot.map_or(value, |old| old.max(value)));
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reset_counters_do_not_underflow() {
        assert_eq!(rate(2, 10, Duration::from_secs(1)), 0.0);
        assert_eq!(rate(10, 2, Duration::ZERO), 0.0);
        assert_eq!(rate(1000, 0, Duration::from_secs(2)), 500.0);
    }
    #[test]
    fn history_uses_elapsed_time_and_keeps_gaps() {
        let now = Instant::now();
        let mut history = History::default();
        history.series.insert(
            "cpu".into(),
            VecDeque::from([
                (now - Duration::from_secs(59), Some(25.0)),
                (now, Some(75.0)),
            ]),
        );
        let columns = history.buckets("cpu", now, 60);
        assert_eq!(columns[59], Some(75.0));
        assert_eq!(columns[30], None);
        assert!(columns.iter().flatten().any(|v| *v == 25.0));
    }
}
