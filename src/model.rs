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
    pub capacity: Option<u64>,
    pub filesystem: Option<(u64, u64)>,
    pub read: Option<f64>,
    pub write: Option<f64>,
    pub read_iops: Option<f64>,
    pub write_iops: Option<f64>,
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
    pub default_adapter: Option<bool>,
    pub discrete: Option<bool>,
}

#[derive(Clone, Debug)]
pub struct Sensor {
    pub name: String,
    pub kind: &'static str,
    pub value: f64,
    pub unit: &'static str,
    pub limit: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Network {
    pub name: String,
    pub mac: String,
    pub ips: Vec<String>,
    pub vendor: String,
    pub receive_link: Option<u64>,
    pub transmit_link: Option<u64>,
    pub recv: Option<f64>,
    pub sent: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub at: Instant,
    pub cpu: f64,
    pub cores: Vec<f64>,
    pub cpu_info: crate::hardware_info::CpuInfo,
    pub memory_modules: Vec<crate::hardware_info::MemoryModule>,
    pub memory_used: u64,
    pub memory_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub networks: Vec<Network>,
    pub processes: Vec<Process>,
    pub disks: Vec<Disk>,
    pub gpus: Vec<Gpu>,
    pub sensors: Vec<Sensor>,
    pub notes: Vec<String>,
    pub smart: crate::smart::State,
    pub tpm: crate::tpm::Report,
    pub buses: crate::buses::State,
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

pub struct History {
    series: HashMap<String, VecDeque<(Instant, Option<f64>)>>,
    max_gap: Duration,
    interrupted: bool,
}

impl Default for History {
    fn default() -> Self {
        Self::new(Duration::from_secs(1))
    }
}

impl History {
    pub fn new(interval: Duration) -> Self {
        let mut history = Self {
            series: HashMap::new(),
            max_gap: Duration::ZERO,
            interrupted: false,
        };
        history.set_interval(interval);
        history
    }

    pub fn set_interval(&mut self, interval: Duration) {
        self.max_gap = interval.mul_f64(2.5) + Duration::from_millis(250);
    }

    pub fn interrupt(&mut self) {
        self.interrupted = true;
    }

    pub fn update(&mut self, snapshot: &Snapshot) {
        let mut values = vec![
            ("cpu".into(), Some(snapshot.cpu)),
            (
                "memory".into(),
                Some(percent(snapshot.memory_used, snapshot.memory_total)),
            ),
        ];
        values.extend(snapshot.networks.iter().flat_map(|network| {
            [
                (format!("network:{}:recv", network.name), network.recv),
                (format!("network:{}:sent", network.name), network.sent),
            ]
        }));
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
            if self.interrupted
                || points.back().is_some_and(|(at, _)| {
                    snapshot.at.saturating_duration_since(*at) > self.max_gap
                })
            {
                points.push_back((snapshot.at, None));
            }
            points.push_back((snapshot.at, value.filter(|value| value.is_finite())));
            while points
                .front()
                .is_some_and(|(at, _)| snapshot.at.duration_since(*at).as_secs_f64() > 60.0)
            {
                points.pop_front();
            }
        }
        self.interrupted = false;
    }

    // Interpolate only between nearby, valid measurements. Do not extrapolate into the past,
    // connect across explicit breaks, or turn driver failures into artificial zero readings.
    pub fn buckets(&self, key: &str, end: Instant, width: usize) -> Vec<Option<f64>> {
        let mut result: Vec<Option<f64>> = vec![None; width];
        if width == 0 {
            return result;
        }
        if let Some(points) = self.series.get(key) {
            let mut previous: Option<(Instant, f64, f64)> = None;
            for &(at, value) in points {
                let age = end.saturating_duration_since(at).as_secs_f64();
                if age > 60.0 {
                    previous = None;
                    continue;
                }
                let Some(value) = value.filter(|value| value.is_finite()) else {
                    previous = None;
                    continue;
                };
                let x = (1.0 - age / 60.0) * (width - 1) as f64;
                if let Some((before, left, first)) = previous
                    && at.saturating_duration_since(before) <= self.max_gap
                    && x > left
                {
                    let start = left.ceil() as usize;
                    let finish = (x.floor() as usize).min(width - 1);
                    for (column, slot) in result.iter_mut().enumerate().take(finish + 1).skip(start)
                    {
                        let interpolated =
                            first + (value - first) * (column as f64 - left) / (x - left);
                        *slot = Some(slot.map_or(interpolated, |old| old.max(interpolated)));
                    }
                }
                let slot = &mut result[(x.round() as usize).min(width - 1)];
                *slot = Some(slot.map_or(value, |old| old.max(value)));
                previous = Some((at, x, value));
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

    #[test]
    fn connects_measurements_without_filling_unobserved_history() {
        let now = Instant::now();
        let mut history = History::new(Duration::from_secs(5));
        history.series.insert(
            "cpu".into(),
            VecDeque::from([
                (now - Duration::from_secs(4), Some(20.0)),
                (now, Some(60.0)),
            ]),
        );
        let columns = history.buckets("cpu", now, 61);
        assert_eq!(columns[55], None);
        assert!((columns[58].unwrap() - 40.0).abs() < 0.001);
        assert!(columns[56..].iter().all(Option::is_some));
    }

    #[test]
    fn missing_reading_breaks_the_line() {
        let now = Instant::now();
        let mut history = History::new(Duration::from_secs(5));
        history.series.insert(
            "gpu".into(),
            VecDeque::from([
                (now - Duration::from_secs(4), Some(20.0)),
                (now - Duration::from_secs(2), None),
                (now, Some(60.0)),
            ]),
        );
        let columns = history.buckets("gpu", now, 61);
        assert_eq!(columns[58], None);
        assert_eq!(columns[59], None);
        assert_eq!(columns[60], Some(60.0));
    }

    #[test]
    fn network_history_tracks_interfaces_across_reordering_and_removal() {
        let now = Instant::now();
        let mut data = Snapshot {
            at: now,
            cpu: 0.0,
            cores: Vec::new(),
            cpu_info: crate::hardware_info::CpuInfo::default(),
            memory_modules: Vec::new(),
            memory_used: 0,
            memory_total: 0,
            swap_used: 0,
            swap_total: 0,
            networks: vec![
                Network {
                    name: "eth0".into(),
                    recv: Some(100.0),
                    sent: Some(10.0),
                    ..Network::default()
                },
                Network {
                    name: "wlan0".into(),
                    recv: Some(9000.0),
                    sent: Some(900.0),
                    ..Network::default()
                },
            ],
            processes: Vec::new(),
            disks: Vec::new(),
            gpus: Vec::new(),
            sensors: Vec::new(),
            notes: Vec::new(),
            smart: crate::smart::State::default(),
            tpm: crate::tpm::Report::default(),
            buses: crate::buses::State::default(),
        };
        let mut history = History::default();
        history.update(&data);
        data.at += Duration::from_secs(1);
        data.networks.reverse();
        data.networks[0].recv = Some(8000.0);
        data.networks[1].recv = Some(200.0);
        history.update(&data);
        let eth = history.buckets("network:eth0:recv", data.at, 61);
        let wifi = history.buckets("network:wlan0:recv", data.at, 61);
        assert_eq!(&eth[59..], &[Some(100.0), Some(200.0)]);
        assert_eq!(&wifi[59..], &[Some(9000.0), Some(8000.0)]);
        assert_eq!(
            history.buckets("network:eth0:sent", data.at, 61)[60],
            Some(10.0)
        );
        assert_eq!(
            history.buckets("network:wlan0:sent", data.at, 61)[60],
            Some(900.0)
        );

        data.at += Duration::from_secs(1);
        let removed = data.networks.remove(0);
        history.update(&data);
        assert!(
            history
                .buckets("network:wlan0:recv", data.at, 61)
                .iter()
                .all(Option::is_none)
        );
        data.at += Duration::from_secs(1);
        data.networks.push(removed);
        history.update(&data);
        let wifi = history.buckets("network:wlan0:recv", data.at, 61);
        assert!(wifi[..60].iter().all(Option::is_none));
        assert_eq!(wifi[60], Some(8000.0));
    }

    #[test]
    fn resuming_after_a_short_pause_does_not_connect_samples() {
        let now = Instant::now();
        let mut data = Snapshot {
            at: now - Duration::from_secs(4),
            cpu: 20.0,
            cores: vec![20.0],
            cpu_info: crate::hardware_info::CpuInfo::default(),
            memory_modules: Vec::new(),
            memory_used: 1,
            memory_total: 100,
            swap_used: 0,
            swap_total: 0,
            networks: Vec::new(),
            processes: Vec::new(),
            disks: Vec::new(),
            gpus: Vec::new(),
            sensors: Vec::new(),
            notes: Vec::new(),
            smart: crate::smart::State::default(),
            tpm: crate::tpm::Report::default(),
            buses: crate::buses::State::default(),
        };
        let mut history = History::new(Duration::from_secs(5));
        history.update(&data);
        history.interrupt();
        data.at = now;
        data.cpu = 60.0;
        history.update(&data);
        let columns = history.buckets("cpu", now, 61);
        assert_eq!(columns[58], None);
        assert_eq!(columns[60], Some(60.0));
    }
}
