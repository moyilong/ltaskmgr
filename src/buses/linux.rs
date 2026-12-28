use super::{Device, PcieLink, State};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

fn text(path: impl AsRef<Path>) -> Option<String> {
    let value = fs::read_to_string(path).ok()?;
    let value = value.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    (!value.is_empty()).then(|| value.to_owned())
}

fn ids(text: &str) -> HashMap<(u16, u16), String> {
    let mut result = HashMap::new();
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
                && let (Some((vendor_id, vendor_name)), Ok(id)) =
                    (&vendor, u16::from_str_radix(id, 16))
            {
                result.insert((*vendor_id, id), format!("{vendor_name} {}", name.trim()));
            }
        } else {
            vendor = line.split_once(char::is_whitespace).and_then(|(id, name)| {
                Some((u16::from_str_radix(id, 16).ok()?, name.trim().to_owned()))
            });
        }
    }
    result
}

#[cfg(target_os = "linux")]
pub(super) fn read() -> State {
    let database = |filename| {
        ["/usr/share/hwdata", "/usr/share/misc", "/usr/share"]
            .into_iter()
            .find_map(|dir| fs::read_to_string(Path::new(dir).join(filename)).ok())
            .map(|s| ids(&s))
            .unwrap_or_default()
    };
    read_root(
        Path::new("/sys/bus"),
        &database("pci.ids"),
        &database("usb.ids"),
    )
}

fn read_root(
    root: &Path,
    pci: &HashMap<(u16, u16), String>,
    usb: &HashMap<(u16, u16), String>,
) -> State {
    let buses = match fs::read_dir(root) {
        Ok(buses) => buses,
        Err(error) => {
            return State {
                error: Some(format!("无法读取总线设备：{error}")),
                ..State::default()
            };
        }
    };
    let mut nodes: HashMap<PathBuf, Device> = HashMap::new();
    for bus in buses.flatten() {
        let bus_name = bus.file_name().to_string_lossy().into_owned();
        let Ok(entries) = fs::read_dir(bus.path().join("devices")) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(path) = fs::canonicalize(entry.path()) else {
                continue;
            };
            let node = entry.file_name().to_string_lossy().into_owned();
            let hex = |file: &str| {
                text(path.join(file))
                    .and_then(|v| u16::from_str_radix(v.trim_start_matches("0x"), 16).ok())
            };
            let product_id = if bus_name == "pci" {
                hex("vendor").zip(hex("device"))
            } else if bus_name == "usb" {
                hex("idVendor").zip(hex("idProduct"))
            } else {
                None
            };
            let model = ["product", "model", "name"]
                .into_iter()
                .find_map(|file| text(path.join(file)))
                .or_else(|| {
                    product_id
                        .and_then(|id| if bus_name == "pci" { pci } else { usb }.get(&id).cloned())
                });
            let device_type = text(path.join("class"))
                .or_else(|| text(path.join("bInterfaceClass")))
                .or_else(|| text(path.join("bDeviceClass")))
                .or_else(|| {
                    text(path.join("uevent")).and_then(|v| {
                        v.lines()
                            .find_map(|s| s.strip_prefix("DEVTYPE=").map(str::to_owned))
                    })
                })
                .map(|class| {
                    let code = u32::from_str_radix(class.trim_start_matches("0x"), 16).ok();
                    let name = if bus_name == "pci" {
                        match code.map(|n| n >> 16) {
                            Some(1) => "存储控制器",
                            Some(2) => "网络控制器",
                            Some(3) => "显示控制器",
                            Some(4) => "多媒体控制器",
                            Some(6) => "桥接设备",
                            Some(8) => "系统外围设备",
                            Some(0x0c) => "串行总线控制器",
                            _ => "PCI 设备",
                        }
                    } else if bus_name == "usb" {
                        match code {
                            Some(1) => "音频",
                            Some(3) => "HID",
                            Some(8) => "大容量存储",
                            Some(9) => "集线器",
                            _ => "USB 设备",
                        }
                    } else {
                        return class;
                    };
                    format!("{name} [{class}]")
                });
            let driver = fs::read_link(path.join("driver"))
                .ok()
                .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()));
            let link = |prefix: &str| {
                let speed = text(path.join(format!("{prefix}_link_speed")))
                    .and_then(|v| v.split_whitespace().next()?.parse().ok());
                let width =
                    text(path.join(format!("{prefix}_link_width"))).and_then(|v| v.parse().ok());
                PcieLink::from_speed(speed, width)
            };
            nodes.insert(
                path.clone(),
                Device {
                    id: path.to_string_lossy().into_owned(),
                    parent_id: None,
                    name: format!("{bus_name} / {node}"),
                    model,
                    hardware_id: product_id
                        .map(|(vendor, device)| format!("{vendor:04x}:{device:04x}"))
                        .or_else(|| text(path.join("modalias"))),
                    driver,
                    bus: bus_name.clone(),
                    device_type,
                    pcie_current: if bus_name == "pci" {
                        link("current")
                    } else {
                        None
                    },
                    pcie_maximum: if bus_name == "pci" { link("max") } else { None },
                },
            );
        }
    }
    let paths: HashMap<_, _> = nodes
        .iter()
        .map(|(path, node)| (path.clone(), node.id.clone()))
        .collect();
    for (path, node) in &mut nodes {
        node.parent_id = path.ancestors().skip(1).find_map(|p| paths.get(p).cloned());
    }
    State {
        devices: nodes.into_values().collect(),
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sysfs_ids_and_pcie_links() {
        let root = std::env::temp_dir().join(format!("ltaskmgr-bus-{}", std::process::id()));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        fs::create_dir_all(&root).unwrap();
        let _cleanup = Cleanup(root.clone());
        // Nested bus directories simulate real canonical sysfs ancestry without requiring symlink privileges.
        let bridge = root.join("pci/devices/bridge");
        let endpoint = bridge.join("usb/devices/1-1");
        fs::create_dir_all(&endpoint).unwrap();
        for (name, value) in [
            ("vendor", "0x8086"),
            ("device", "0x1234"),
            ("current_link_speed", "8.0 GT/s PCIe"),
            ("current_link_width", "4"),
            ("max_link_speed", "16.0 GT/s PCIe"),
            ("max_link_width", "16"),
        ] {
            fs::write(bridge.join(name), value).unwrap();
        }
        let db = ids("8086  Intel\n\t1234  Example Bridge\n");
        let state = read_root(&root, &db, &HashMap::new());
        assert!(state.error.is_none());
        assert_eq!(state.devices.len(), 1);
        let device = &state.devices[0];
        assert_eq!(device.model.as_deref(), Some("Intel Example Bridge"));
        assert_eq!(device.hardware_id.as_deref(), Some("8086:1234"));
        assert_eq!(device.pcie_current.as_ref().unwrap().generation, Some(3));
        assert_eq!(device.pcie_maximum.as_ref().unwrap().width, Some(16));
        // Exercise nearest-ancestor selection with actual filesystem paths.
        let parent = fs::canonicalize(&bridge).unwrap();
        let child = fs::canonicalize(&endpoint).unwrap();
        let parents = HashMap::from([(parent.clone(), "bridge")]);
        assert_eq!(
            child.ancestors().skip(1).find_map(|p| parents.get(p)),
            Some(&"bridge")
        );
    }

    #[cfg(unix)]
    #[test]
    fn sysfs_symlinks_preserve_bridge_children_and_driver_identity() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("ltaskmgr-bus-tree-{}", std::process::id()));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        fs::create_dir_all(&root).unwrap();
        let _cleanup = Cleanup(root.clone());
        let root = fs::canonicalize(root).unwrap();
        let bridge = root.join("devices/pci0000:00/0000:00:01.0");
        let child = bridge.join("0000:01:00.0");
        let devices = root.join("bus/pci/devices");
        let driver = root.join("drivers/i915");
        for path in [&child, &devices, &driver] {
            fs::create_dir_all(path).unwrap();
        }
        symlink(&bridge, devices.join("0000:00:01.0")).unwrap();
        symlink(&child, devices.join("0000:01:00.0")).unwrap();
        symlink(&driver, child.join("driver")).unwrap();
        fs::write(child.join("vendor"), "0x8086").unwrap();
        fs::write(child.join("device"), "0x56a0").unwrap();
        fs::write(child.join("current_link_speed"), "Unknown").unwrap();
        let state = read_root(&root.join("bus"), &HashMap::new(), &HashMap::new());
        assert_eq!(state.devices.len(), 2);
        let endpoint = state
            .devices
            .iter()
            .find(|d| d.hardware_id.as_deref() == Some("8086:56a0"))
            .unwrap();
        assert_eq!(endpoint.parent_id.as_deref(), bridge.to_str());
        assert_eq!(endpoint.driver.as_deref(), Some("i915"));
        assert!(endpoint.pcie_current.is_none());
    }
}
