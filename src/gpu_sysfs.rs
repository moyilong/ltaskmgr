use crate::{hardware, model::Gpu};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    time::Instant,
};

pub struct Probe {
    models: HashMap<(u16, u16), String>,
    clients: HashMap<(String, ClientId), ClientSample>,
}

#[derive(Clone, Copy)]
struct ClientSample {
    render: Option<u64>,
    compute: Option<u64>,
    total_render: Option<u64>,
    total_compute: Option<u64>,
    at: Instant,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum ClientId {
    Driver(u64),
    Process(u32),
}

impl Probe {
    #[cfg(target_os = "linux")]
    pub fn new() -> Self {
        Self {
            models: pci_models(crate::embedded_ids::PCI),
            clients: HashMap::new(),
        }
    }

    pub fn read(&mut self, root: &Path) -> Vec<Gpu> {
        let now = Instant::now();
        let current = read_clients(Path::new("/proc"), root);
        let mut usage = HashMap::<String, (f64, f64)>::new();
        for ((pci, client), sample) in &current {
            if let Some(previous) = self.clients.get(&(pci.clone(), *client)) {
                let elapsed = now.duration_since(previous.at).as_secs_f64();
                if elapsed > 0.0 {
                    let render = client_usage(
                        sample.render,
                        previous.render,
                        sample.total_render,
                        previous.total_render,
                        elapsed,
                    );
                    let compute = client_usage(
                        sample.compute,
                        previous.compute,
                        sample.total_compute,
                        previous.total_compute,
                        elapsed,
                    );
                    if render.is_some() || compute.is_some() {
                        let entry = usage.entry(pci.clone()).or_default();
                        entry.0 += render.unwrap_or_default();
                        entry.1 += compute.unwrap_or_default();
                    }
                }
            }
        }
        self.clients = current;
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
            let driver = fs::read_to_string(device.join("uevent"))
                .ok()
                .and_then(|text| {
                    text.lines()
                        .find_map(|line| line.strip_prefix("DRIVER=").map(str::to_owned))
                });
            let memory = match (vendor, driver.as_deref()) {
                (Some(0x8086), Some("i915")) => i915_memory(&entry.path()),
                (Some(0x8086), Some("xe")) => xe_memory(&entry.path()),
                _ => None,
            };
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
                id: id.clone(),
                name,
                usage: number(&device.join("gpu_busy_percent"))
                    .filter(|v| (0.0..=100.0).contains(v))
                    .or_else(|| {
                        usage
                            .get(&id)
                            .map(|(render, compute)| render.max(*compute).clamp(0.0, 100.0))
                    }),
                used: integer(&device.join("mem_info_vram_used"))
                    .or(memory.and_then(|(_, used)| used)),
                total: integer(&device.join("mem_info_vram_total"))
                    .or(memory.map(|(total, _)| total)),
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

fn client_usage(
    new: Option<u64>,
    old: Option<u64>,
    total: Option<u64>,
    previous_total: Option<u64>,
    elapsed: f64,
) -> Option<f64> {
    let (new, old) = (new?, old?);
    let delta = new.checked_sub(old)?;
    let denominator = match (total, previous_total) {
        (Some(total), Some(before)) => total.checked_sub(before).filter(|n| *n > 0)? as f64,
        (None, None) if elapsed > 0.0 => elapsed * 1e9,
        _ => return None,
    };
    Some(delta as f64 / denominator * 100.0)
}

fn read_clients(root: &Path, drm_root: &Path) -> HashMap<(String, ClientId), ClientSample> {
    let mut clients = HashMap::new();
    let now = Instant::now();
    let mut nodes = HashMap::new();
    if let Ok(entries) = fs::read_dir(drm_root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if drm_node(&name)
                && let Some(pci) = pci_address(&entry.path().join("device"))
                && let Some(number) = device_number(&Path::new("/dev/dri").join(&name))
            {
                nodes.insert(number, pci);
            }
        }
    }
    let Ok(processes) = fs::read_dir(root) else {
        return clients;
    };
    for process in processes.flatten().filter(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
    }) {
        let Some(pid) = process.file_name().to_string_lossy().parse::<u32>().ok() else {
            continue;
        };
        let Ok(fds) = fs::read_dir(process.path().join("fdinfo")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Some(number) = device_number(&process.path().join("fd").join(fd.file_name()))
            else {
                continue;
            };
            let Some(pci) = nodes.get(&number) else {
                continue;
            };
            let Ok(text) = fs::read_to_string(fd.path()) else {
                continue;
            };
            if let Some((key, sample)) = parse_fdinfo(&text, now, Some(pci), pid) {
                // One DRM client may have several file descriptors and processes.
                clients
                    .entry(key)
                    .and_modify(|old: &mut ClientSample| {
                        old.render = old.render.max(sample.render);
                        old.compute = old.compute.max(sample.compute);
                        old.total_render = old.total_render.max(sample.total_render);
                        old.total_compute = old.total_compute.max(sample.total_compute);
                    })
                    .or_insert(sample);
            }
        }
    }
    clients
}

#[cfg(target_os = "linux")]
fn device_number(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    Some(fs::metadata(path).ok()?.rdev())
}

#[cfg(not(target_os = "linux"))]
fn device_number(_: &Path) -> Option<u64> {
    None
}

fn parse_fdinfo(
    text: &str,
    at: Instant,
    fallback_pci: Option<&String>,
    pid: u32,
) -> Option<((String, ClientId), ClientSample)> {
    let mut driver = None;
    let mut pci = None;
    let mut client = None;
    let mut render = None;
    let mut compute = None;
    let mut total_render = None;
    let mut total_compute = None;
    let mut render_capacity = 1;
    let mut compute_capacity = 1;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key {
            "drm-driver" => driver = Some(value),
            "drm-pdev" => {
                pci = value
                    .parse::<sysinfo::PCI>()
                    .ok()
                    .map(|pci| pci.to_string())
            }
            "drm-client-id" => client = value.parse().ok(),
            "drm-engine-render" => render = nanoseconds(value),
            "drm-engine-compute" => compute = nanoseconds(value),
            "drm-cycles-rcs" => render = value.parse().ok(),
            "drm-cycles-ccs" => compute = value.parse().ok(),
            "drm-total-cycles-rcs" => total_render = value.parse().ok(),
            "drm-total-cycles-ccs" => total_compute = value.parse().ok(),
            "drm-engine-capacity-render" => {
                render_capacity = value.parse::<u64>().ok().filter(|n| *n > 0)?
            }
            "drm-engine-capacity-compute" => {
                compute_capacity = value.parse::<u64>().ok().filter(|n| *n > 0)?
            }
            "drm-engine-capacity-rcs" => {
                render_capacity = value.parse::<u64>().ok().filter(|n| *n > 0)?
            }
            "drm-engine-capacity-ccs" => {
                compute_capacity = value.parse::<u64>().ok().filter(|n| *n > 0)?
            }
            _ => {}
        }
    }
    if driver.is_some_and(|driver| driver != "i915" && driver != "xe") {
        return None;
    }
    if render.is_none() && compute.is_none() {
        return None;
    }
    Some((
        (
            pci.or_else(|| fallback_pci.cloned())?,
            client
                .map(ClientId::Driver)
                .unwrap_or(ClientId::Process(pid)),
        ),
        ClientSample {
            render: render.map(|n| n / render_capacity),
            compute: compute.map(|n| n / compute_capacity),
            total_render,
            total_compute,
            at,
        },
    ))
}

fn nanoseconds(value: &str) -> Option<u64> {
    let (number, unit) = value.split_once(char::is_whitespace)?;
    (unit.trim() == "ns").then(|| number.parse().ok()).flatten()
}

#[cfg(target_os = "linux")]
fn i915_memory(card: &Path) -> Option<(u64, Option<u64>)> {
    use std::{fs::OpenOptions, os::fd::AsRawFd};
    #[repr(C)]
    struct QueryItem {
        id: u64,
        length: i32,
        flags: u32,
        data: u64,
    }
    #[repr(C)]
    struct Query {
        count: u32,
        flags: u32,
        items: u64,
    }
    let file = OpenOptions::new()
        .read(true)
        .open(Path::new("/dev/dri").join(card.file_name()?))
        .ok()?;
    let mut item = QueryItem {
        id: 4,
        length: 0,
        flags: 0,
        data: 0,
    };
    let mut query = Query {
        count: 1,
        flags: 0,
        items: (&mut item as *mut QueryItem) as u64,
    };
    // DRM_IOWR('d', 0x40 + DRM_I915_QUERY(0x39), struct drm_i915_query).
    let request = 0xc010_6479_u32 as _;
    // Query and item have the kernel UAPI layout; pointers remain valid for each ioctl.
    if unsafe { libc::ioctl(file.as_raw_fd(), request, &mut query) } != 0 {
        return None;
    }
    let length = usize::try_from(item.length).ok()?;
    if !(16..=65536).contains(&length) {
        return None;
    }
    let mut data = vec![0u64; length.div_ceil(8)];
    item.data = data.as_mut_ptr() as u64;
    // The buffer is aligned and stays allocated until the query completes.
    if unsafe { libc::ioctl(file.as_raw_fd(), request, &mut query) } != 0 || item.length < 16 {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), length) };
    parse_i915_regions(bytes)
}

#[cfg(not(target_os = "linux"))]
fn i915_memory(_: &Path) -> Option<(u64, Option<u64>)> {
    None
}

fn parse_i915_regions(bytes: &[u8]) -> Option<(u64, Option<u64>)> {
    let number = u32::from_ne_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    if number > (bytes.len().checked_sub(16)? / 88) {
        return None;
    }
    for index in 0..number {
        let region = bytes.get(16 + index * 88..16 + (index + 1) * 88)?;
        let class = u16::from_ne_bytes(region.get(..2)?.try_into().ok()?);
        if class != 1 {
            continue;
        }
        let total = u64::from_ne_bytes(region.get(8..16)?.try_into().ok()?);
        let free = u64::from_ne_bytes(region.get(16..24)?.try_into().ok()?);
        if total == 0 || free > total {
            return None;
        }
        return Some((total, (free != total).then_some(total - free)));
    }
    None
}

#[cfg(target_os = "linux")]
fn xe_memory(card: &Path) -> Option<(u64, Option<u64>)> {
    use std::{fs::OpenOptions, os::fd::AsRawFd};
    #[repr(C)]
    struct Query {
        extensions: u64,
        query: u32,
        size: u32,
        data: u64,
        reserved: [u64; 2],
    }
    let file = OpenOptions::new()
        .read(true)
        .open(Path::new("/dev/dri").join(card.file_name()?))
        .ok()?;
    let mut query = Query {
        extensions: 0,
        query: 1,
        size: 0,
        data: 0,
        reserved: [0; 2],
    };
    // DRM_IOWR('d', DRM_COMMAND_BASE + DRM_XE_DEVICE_QUERY(0), struct drm_xe_device_query).
    let request = 0xc028_6440_u32 as _;
    // Query has the kernel UAPI layout and stays in scope for both ioctl calls.
    if unsafe { libc::ioctl(file.as_raw_fd(), request, &mut query) } != 0 {
        return None;
    }
    let length = usize::try_from(query.size).ok()?;
    if !(8..=65536).contains(&length) {
        return None;
    }
    let mut data = vec![0u64; length.div_ceil(8)];
    query.data = data.as_mut_ptr() as u64;
    // The output buffer is aligned and remains allocated until ioctl returns.
    if unsafe { libc::ioctl(file.as_raw_fd(), request, &mut query) } != 0 {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), length) };
    parse_xe_regions(bytes)
}

#[cfg(not(target_os = "linux"))]
fn xe_memory(_: &Path) -> Option<(u64, Option<u64>)> {
    None
}

fn parse_xe_regions(bytes: &[u8]) -> Option<(u64, Option<u64>)> {
    let number = u32::from_ne_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    if number > (bytes.len().checked_sub(8)? / 88) {
        return None;
    }
    let mut total = 0u64;
    let mut used = 0u64;
    let mut found = false;
    for index in 0..number {
        let region = bytes.get(8 + index * 88..8 + (index + 1) * 88)?;
        if u16::from_ne_bytes(region.get(..2)?.try_into().ok()?) != 1 {
            continue;
        }
        let size = u64::from_ne_bytes(region.get(8..16)?.try_into().ok()?);
        let usage = u64::from_ne_bytes(region.get(16..24)?.try_into().ok()?);
        if usage > size {
            return None;
        }
        total = total.checked_add(size)?;
        used = used.checked_add(usage)?;
        found = true;
    }
    (found && total > 0).then_some((total, (used > 0).then_some(used)))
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
        let mut probe = Probe {
            models: HashMap::new(),
            clients: HashMap::new(),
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

    #[test]
    fn intel_fdinfo_and_memory_region_preserve_unknown_values() {
        let at = Instant::now();
        let text = "drm-driver: i915\ndrm-pdev: 0000:03:00.0\ndrm-client-id: 12\ndrm-engine-render: 200000000 ns\ndrm-engine-compute: 50000000 ns\n";
        let (key, sample) = parse_fdinfo(text, at, None, 42).unwrap();
        assert_eq!(key, ("0000:03:00.0".into(), ClientId::Driver(12)));
        assert_eq!(sample.render, Some(200_000_000));
        let legacy = text
            .replace("drm-driver: i915\n", "")
            .replace("drm-client-id: 12\n", "");
        assert_eq!(
            parse_fdinfo(&legacy, at, None, 42).unwrap().0.1,
            ClientId::Process(42)
        );
        assert!(
            parse_fdinfo(&text.replace("200000000 ns", "200000000 us"), at, None, 42).is_some()
        );
        assert!(parse_fdinfo(&text.replace("drm-pdev", "other"), at, None, 42).is_none());
        assert!(
            parse_fdinfo(
                &text.replace("drm-pdev", "other"),
                at,
                Some(&"0000:03:00.0".into()),
                42
            )
            .is_some()
        );
        let xe_fdinfo = "drm-driver: xe\ndrm-pdev: 0000:03:00.0\ndrm-client-id: 13\ndrm-cycles-rcs: 400\ndrm-total-cycles-rcs: 1000\ndrm-engine-capacity-rcs: 2\n";
        let (_, xe_sample) = parse_fdinfo(xe_fdinfo, at, None, 42).unwrap();
        assert_eq!(xe_sample.render, Some(200));
        assert_eq!(xe_sample.total_render, Some(1000));
        assert!(
            client_usage(Some(300), Some(200), None, None, 1.0)
                .is_some_and(|v| (v - 0.00001).abs() < 1e-12)
        );
        assert_eq!(client_usage(Some(100), Some(200), None, None, 1.0), None);
        assert_eq!(
            client_usage(Some(200), Some(100), Some(1000), Some(500), 1.0),
            Some(20.0)
        );

        let mut regions = vec![0u8; 104];
        regions[..4].copy_from_slice(&1u32.to_ne_bytes());
        regions[16..18].copy_from_slice(&1u16.to_ne_bytes());
        regions[24..32].copy_from_slice(&1024u64.to_ne_bytes());
        regions[32..40].copy_from_slice(&256u64.to_ne_bytes());
        assert_eq!(parse_i915_regions(&regions), Some((1024, Some(768))));
        regions[32..40].copy_from_slice(&1024u64.to_ne_bytes());
        assert_eq!(parse_i915_regions(&regions), Some((1024, None)));
        assert_eq!(parse_i915_regions(&regions[..100]), None);

        let mut xe = vec![0u8; 96];
        xe[..4].copy_from_slice(&1u32.to_ne_bytes());
        xe[8..10].copy_from_slice(&1u16.to_ne_bytes());
        xe[16..24].copy_from_slice(&2048u64.to_ne_bytes());
        xe[24..32].copy_from_slice(&512u64.to_ne_bytes());
        assert_eq!(parse_xe_regions(&xe), Some((2048, Some(512))));
        xe[24..32].copy_from_slice(&0u64.to_ne_bytes());
        assert_eq!(parse_xe_regions(&xe), Some((2048, None)));
    }
}
