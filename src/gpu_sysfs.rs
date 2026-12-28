use crate::{hardware, model::Gpu};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

pub struct Probe {
    models: HashMap<(u16, u16), String>,
}

impl Probe {
    #[cfg(target_os = "linux")]
    pub fn new() -> Self {
        let text = [
            "/usr/share/hwdata/pci.ids",
            "/usr/share/misc/pci.ids",
            "/usr/share/pci.ids",
        ]
        .into_iter()
        .find_map(|path| fs::read_to_string(path).ok())
        .unwrap_or_default();
        Self {
            models: pci_models(&text),
        }
    }

    pub fn read(&self, root: &Path) -> Vec<Gpu> {
        let Ok(entries) = fs::read_dir(root) else {
            return Vec::new();
        };
        let mut gpus = Vec::new();
        let mut seen = HashSet::new();
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let node = entry.file_name().to_string_lossy().into_owned();
            if !drm_node(&node) {
                continue;
            }
            let device = entry.path().join("device");
            if !device.is_dir() {
                continue;
            }
            if let Some(class) = hex(&device.join("class"))
                && class >> 16 != 3
            {
                continue;
            }
            let Some(id) = pci_address(&device) else {
                continue;
            };
            if !seen.insert(id.clone()) {
                continue;
            }
            let vendor = hex(&device.join("vendor")).and_then(|n| u16::try_from(n).ok());
            let product = hex(&device.join("device")).and_then(|n| u16::try_from(n).ok());
            let name = self.name(vendor, product);
            // Read only this adapter's hwmon subtree; multiple GPUs can share the same driver.
            let sensors = hardware::hwmon(&device.join("hwmon"));
            let temperature = sensors
                .iter()
                .filter(|s| s.kind == "温度")
                .filter(|s| {
                    let label = s.name.to_lowercase();
                    !label.contains("mem") && !label.contains("vram")
                })
                .min_by_key(|s| {
                    let label = s.name.to_lowercase();
                    if label.contains("gpu") || label.contains("pkg") || label.contains("package") {
                        0
                    } else if label.contains("temp1") {
                        1
                    } else {
                        2
                    }
                })
                .map(|s| s.value);
            gpus.push(Gpu {
                id,
                name,
                usage: number(&device.join("gpu_busy_percent"))
                    .filter(|v| (0.0..=100.0).contains(v)),
                used: integer(&device.join("mem_info_vram_used")),
                total: integer(&device.join("mem_info_vram_total")),
                temperature,
                discrete: (vendor == Some(0x8086) && product == Some(0x56a0)).then_some(true),
                ..Gpu::default()
            });
        }
        gpus.sort_by(|a, b| a.id.cmp(&b.id));
        gpus
    }

    fn name(&self, vendor: Option<u16>, product: Option<u16>) -> String {
        if let Some(name) = vendor.zip(product).and_then(|ids| self.models.get(&ids)) {
            return name.clone();
        }
        match (vendor, product) {
            (Some(0x8086), Some(0x56a0)) => "Intel Arc A770".into(),
            (Some(vendor), Some(product)) => {
                let brand = match vendor {
                    0x8086 => "Intel",
                    0x1002 => "AMD",
                    0x10de => "NVIDIA",
                    _ => "DRM",
                };
                format!("{brand} GPU ({vendor:04x}:{product:04x})")
            }
            _ => "DRM GPU".into(),
        }
    }
}

fn drm_node(name: &str) -> bool {
    name.strip_prefix("card")
        .or_else(|| name.strip_prefix("renderD"))
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
}

fn pci_address(device: &Path) -> Option<String> {
    // uevent also works when /sys/class/drm links contain intermediate directories.
    let event = fs::read_to_string(device.join("uevent")).unwrap_or_default();
    event
        .lines()
        .find_map(|line| {
            line.strip_prefix("PCI_SLOT_NAME=")
                .and_then(|slot| slot.parse::<sysinfo::PCI>().ok())
                .map(|pci| pci.to_string())
        })
        .or_else(|| {
            fs::canonicalize(device)
                .ok()?
                .file_name()?
                .to_str()?
                .parse::<sysinfo::PCI>()
                .ok()
                .map(|pci| pci.to_string())
        })
}

fn hex(path: &Path) -> Option<u32> {
    let value = fs::read_to_string(path).ok()?;
    u32::from_str_radix(value.trim().trim_start_matches("0x"), 16).ok()
}

fn number(path: &Path) -> Option<f64> {
    let value = fs::read_to_string(path).ok()?.trim().parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

fn integer(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn pci_models(text: &str) -> HashMap<(u16, u16), String> {
    let mut models = HashMap::new();
    let mut vendor = None;
    for line in text.lines() {
        if line.starts_with("C ") {
            break;
        }
        if line.is_empty() || line.starts_with('#') || line.starts_with("\t\t") {
            continue;
        }
        if let Some(line) = line.strip_prefix('\t') {
            if let Some((id, name)) = line.split_once(char::is_whitespace)
                && let (Some(vendor), Ok(id)) = (vendor, u16::from_str_radix(id, 16))
                && !name.trim().is_empty()
            {
                models.insert((vendor, id), name.trim().into());
            }
        } else {
            vendor = line
                .split_whitespace()
                .next()
                .and_then(|id| u16::from_str_radix(id, 16).ok());
        }
    }
    models
}

pub fn merge(gpus: &mut Vec<Gpu>, detected: Vec<Gpu>) {
    for adapter in detected {
        if let Some(gpu) = gpus
            .iter_mut()
            .find(|gpu| gpu.id.eq_ignore_ascii_case(&adapter.id))
        {
            if matches!(
                gpu.name.as_str(),
                "" | "GPU"
                    | "Intel"
                    | "Intel Corporation"
                    | "AMD"
                    | "NVIDIA"
                    | "NVIDIA Corporation"
            ) {
                gpu.name = adapter.name;
            }
            gpu.temperature = gpu.temperature.or(adapter.temperature);
            gpu.usage = gpu.usage.or(adapter.usage);
            gpu.used = gpu.used.or(adapter.used);
            gpu.total = gpu.total.or(adapter.total);
            gpu.discrete = gpu.discrete.or(adapter.discrete);
        } else {
            gpus.push(adapter);
        }
    }
    gpus.sort_by(|a, b| a.id.cmp(&b.id));
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("ltaskmgr-drm-{}", std::process::id()));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }
        fn device(&self, node: &str, pci: &str) -> std::path::PathBuf {
            let device = self.0.join(node).join("device");
            fs::create_dir_all(&device).unwrap();
            for (file, value) in [
                ("uevent", format!("DRIVER=i915\nPCI_SLOT_NAME={pci}\n")),
                ("vendor", "0x8086\n".into()),
                ("device", "0x56a0\n".into()),
                ("class", "0x030000\n".into()),
            ] {
                fs::write(device.join(file), value).unwrap();
            }
            device
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a770_appears_without_vulkan_or_dbus_and_deduplicates_drm_nodes() {
        let fixture = Fixture::new();
        let device = fixture.device("card1", "0000:03:00.0");
        fixture.device("renderD128", "0000:03:00.0");
        fixture.device("card1-DP-1", "0000:04:00.0");
        let hwmon = device.join("hwmon/hwmon4");
        fs::create_dir_all(&hwmon).unwrap();
        fs::write(hwmon.join("name"), "i915").unwrap();
        fs::write(hwmon.join("temp1_input"), "48000").unwrap();
        fs::write(hwmon.join("temp1_label"), "pkg temp").unwrap();
        fs::write(hwmon.join("fan1_input"), "1000").unwrap();
        let probe = Probe {
            models: HashMap::new(),
        };
        let gpus = probe.read(&fixture.0);
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].name, "Intel Arc A770");
        assert_eq!(gpus[0].id, "0000:03:00.0");
        assert_eq!(gpus[0].temperature, Some(48.0));
        assert_eq!(gpus[0].usage, None);
        assert_eq!(gpus[0].total, None);
        assert_eq!(gpus[0].discrete, Some(true));
        fs::remove_dir_all(device.join("hwmon")).unwrap();
        assert_eq!(probe.read(&fixture.0)[0].temperature, None);
    }

    #[test]
    fn sysfs_metrics_fill_missing_fields_without_overwriting_native_readings() {
        let mut gpus = vec![Gpu {
            id: "0000:03:00.0".into(),
            name: "Intel Corporation".into(),
            usage: Some(37.0),
            total: Some(16 << 30),
            ..Gpu::default()
        }];
        merge(
            &mut gpus,
            vec![Gpu {
                id: "0000:03:00.0".into(),
                name: "Intel Arc A770".into(),
                usage: Some(15.0),
                temperature: Some(52.0),
                ..Gpu::default()
            }],
        );
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].usage, Some(37.0));
        assert_eq!(gpus[0].total, Some(16 << 30));
        assert_eq!(gpus[0].temperature, Some(52.0));
        assert_eq!(gpus[0].name, "Intel Arc A770");
        let models = pci_models(
            "8086  Intel Corporation\n\t56a0  DG2 [Arc A770]\n\t\t8086 1234  Board\nC 03 Display\n",
        );
        assert_eq!(
            models.get(&(0x8086, 0x56a0)).map(String::as_str),
            Some("DG2 [Arc A770]")
        );
    }
}
