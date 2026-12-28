//! Native device topology; no lspci, lsusb, PowerShell or system_profiler commands.
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub struct PcieLink {
    pub generation: Option<u8>,
    pub speed_gt_per_second: Option<f64>,
    pub width: Option<u32>,
}

impl PcieLink {
    pub fn from_speed(speed: Option<f64>, width: Option<u32>) -> Option<Self> {
        let speed = speed.filter(|v| v.is_finite() && *v > 0.0);
        let width = width.filter(|v| *v > 0);
        if speed.is_none() && width.is_none() {
            return None;
        }
        let generation = speed
            .and_then(|v| {
                [2.5, 5.0, 8.0, 16.0, 32.0, 64.0, 128.0]
                    .iter()
                    .position(|known| (v - known).abs() < 0.01)
            })
            .map(|i| i as u8 + 1);
        Some(Self {
            generation,
            speed_gt_per_second: speed,
            width,
        })
    }
    pub fn label(&self) -> String {
        let generation = self
            .generation
            .map(|n| format!("{n}.0"))
            .unwrap_or_else(|| "N/A".into());
        let width = self
            .width
            .map(|n| n.to_string())
            .unwrap_or_else(|| "N/A".into());
        let speed = self
            .speed_gt_per_second
            .map(|s| format!(" ({s} GT/s)"))
            .unwrap_or_default();
        format!("PCIe {generation} ×{width}{speed}")
    }
}

#[derive(Clone, Debug, Default)]
pub struct Device {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub model: Option<String>,
    pub hardware_id: Option<String>,
    pub driver: Option<String>,
    pub bus: String,
    pub device_type: Option<String>,
    pub pcie_current: Option<PcieLink>,
    pub pcie_maximum: Option<PcieLink>,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub devices: Vec<Device>,
    pub error: Option<String>,
}

pub struct Probe {
    state: State,
    refreshed: Option<Instant>,
}
impl Default for Probe {
    fn default() -> Self {
        Self::new()
    }
}
impl Probe {
    pub fn new() -> Self {
        Self {
            state: State::default(),
            refreshed: None,
        }
    }
    pub fn sample(&mut self) -> State {
        if self
            .refreshed
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
        {
            self.state = native::read();
            self.state.devices.sort_by(|a, b| a.id.cmp(&b.id));
            self.state.devices.dedup_by(|a, b| a.id == b.id);
            self.refreshed = Some(Instant::now());
        }
        self.state.clone()
    }
}

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(target_os = "linux")]
use linux as native;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as native;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as native;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod native {
    pub fn read() -> super::State {
        super::State::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pcie_generation_is_based_on_link_transfer_rate_not_device_model() {
        let link = PcieLink::from_speed(Some(16.0), Some(8)).unwrap();
        assert_eq!(link.generation, Some(4));
        assert_eq!(link.label(), "PCIe 4.0 ×8 (16 GT/s)");
        assert!(PcieLink::from_speed(Some(0.0), Some(0)).is_none());
        assert_eq!(
            PcieLink::from_speed(Some(10.0), None).unwrap().generation,
            None
        );
        assert_eq!(
            PcieLink::from_speed(None, Some(16)).unwrap().generation,
            None
        );
    }
}
