use sysinfo::System;

#[derive(Clone, Debug, Default)]
pub struct MemoryModule {
    pub name: String,
    pub part_number: Option<String>,
    pub speed: String,
    pub capacity: Option<u64>,
}

fn memory_label(value: &str) -> Option<String> {
    let value = value.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if value.is_empty()
        || matches!(
            value.to_ascii_lowercase().as_str(),
            "unknown"
                | "not specified"
                | "not provided"
                | "undefined"
                | "to be filled by o.e.m."
                | "to be filled by oem"
                | "default string"
                | "n/a"
        )
    {
        None
    } else {
        Some(value.into())
    }
}

#[cfg(any(target_os = "macos", test))]
fn memory_capacity_label(value: &str) -> Option<u64> {
    let value = value.trim();
    let unit_start = value.find(|c: char| !c.is_ascii_digit())?;
    let amount: u64 = value[..unit_start].parse().ok()?;
    let scale = match value[unit_start..].trim().to_ascii_uppercase().as_str() {
        "B" => 1,
        "KB" | "KIB" => 1024,
        "MB" | "MIB" => 1024 * 1024,
        "GB" | "GIB" => 1024 * 1024 * 1024,
        "TB" | "TIB" => 1024u64.pow(4),
        _ => return None,
    };
    amount.checked_mul(scale).filter(|size| *size > 0)
}

#[derive(Clone, Debug, Default)]
pub struct CpuInfo {
    pub brand: String,
    pub vendor: String,
    pub architecture: &'static str,
    pub physical_cores: Option<usize>,
    pub logical_cores: usize,
    pub base_mhz: Option<u64>,
    pub maximum_mhz: Option<u64>,
    pub signature: Option<String>,
    pub features: Vec<(String, bool)>,
    pub frequencies: Vec<(String, u64)>,
    pub vulnerabilities: Vec<(String, String)>,
}

pub struct Probe {
    cpu: CpuInfo,
    pub memory: Vec<MemoryModule>,
}

impl Probe {
    pub fn new(system: &System) -> Self {
        let mut cpu = CpuInfo {
            brand: system
                .cpus()
                .first()
                .map(|c| c.brand().to_owned())
                .unwrap_or_default(),
            vendor: system
                .cpus()
                .first()
                .map(|c| c.vendor_id().to_owned())
                .unwrap_or_default(),
            architecture: std::env::consts::ARCH,
            physical_cores: System::physical_core_count().ok().filter(|n| *n > 0),
            features: instruction_sets(),
            ..CpuInfo::default()
        };
        x86_identity(&mut cpu);
        Self {
            cpu,
            memory: memory_modules(),
        }
    }

    pub fn cpu(&self, system: &System) -> CpuInfo {
        let mut info = self.cpu.clone();
        info.logical_cores = system.cpus().len();
        info.frequencies = system
            .cpus()
            .iter()
            .map(|cpu| (cpu.name().to_owned(), cpu.frequency()))
            .collect();
        info.vulnerabilities = vulnerabilities();
        info
    }
}

fn instruction_sets() -> Vec<(String, bool)> {
    let mut features = Vec::new();
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        macro_rules! detect {
            ($($feature:tt),+ $(,)?) => {$(
                features.push(($feature.to_uppercase(), std::is_x86_feature_detected!($feature)));
            )+};
        }
        detect!(
            "mmx",
            "sse",
            "sse2",
            "sse3",
            "ssse3",
            "sse4.1",
            "sse4.2",
            "sse4a",
            "avx",
            "avx2",
            "avx512f",
            "avx512dq",
            "avx512cd",
            "avx512bw",
            "avx512vl",
            "avx512vnni",
            "avx512bf16",
            "fma",
            "f16c",
            "aes",
            "pclmulqdq",
            "sha",
            "bmi1",
            "bmi2",
            "adx",
            "popcnt",
            "lzcnt",
            "rdrand",
            "rdseed",
            "xsave",
            "xsaveopt",
            "xsavec",
            "xsaves",
            "cmpxchg16b"
        );
    }
    #[cfg(target_arch = "aarch64")]
    {
        macro_rules! detect {
            ($($feature:tt),+ $(,)?) => {$(
                let name = if $feature == "sha3" { "SHA3 / SHA512".into() } else { $feature.to_uppercase() };
                features.push((name, std::arch::is_aarch64_feature_detected!($feature)));
            )+};
        }
        detect!(
            "neon", "aes", "pmull", "sha2", "sha3", "crc", "lse", "fp16", "fhm", "dotprod", "rdm",
            "sve", "sve2", "i8mm", "bf16", "rand", "bti"
        );
    }
    #[cfg(all(
        target_os = "linux",
        not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64"))
    ))]
    if let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") {
        for line in text.lines() {
            if let Some((key, values)) = line.split_once(':')
                && matches!(key.trim(), "flags" | "Features" | "isa")
            {
                features.extend(
                    values
                        .split_whitespace()
                        .map(|name| (name.to_owned(), true)),
                );
                break;
            }
        }
    }
    features.sort_unstable();
    features.dedup();
    features
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[allow(unused_unsafe)] // CPUID intrinsics were unsafe on older supported Rust releases.
fn x86_identity(info: &mut CpuInfo) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::__cpuid;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::__cpuid;
    // SAFETY: CPUID is supported on the x86/x86_64 targets used by this application.
    let maximum = unsafe { __cpuid(0) }.eax;
    if maximum >= 1 {
        let eax = unsafe { __cpuid(1) }.eax;
        let family = (eax >> 8) & 15;
        let model = (eax >> 4) & 15;
        let family_full = family + if family == 15 { (eax >> 20) & 255 } else { 0 };
        let model_full = model
            + if family == 6 || family == 15 {
                ((eax >> 16) & 15) << 4
            } else {
                0
            };
        info.signature = Some(format!(
            "Family {family_full} · Model {model_full} · Stepping {}",
            eax & 15
        ));
    }
    if maximum >= 0x16 {
        let leaf = unsafe { __cpuid(0x16) };
        info.base_mhz = Some((leaf.eax & 0xffff) as u64).filter(|n| *n > 0);
        info.maximum_mhz = Some((leaf.ebx & 0xffff) as u64).filter(|n| *n > 0);
    }
}

#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
fn x86_identity(_: &mut CpuInfo) {}

#[cfg(any(windows, target_os = "linux", test))]
fn word(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

#[cfg(any(windows, target_os = "linux", test))]
fn dword(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

#[cfg(any(windows, target_os = "linux", test))]
fn memory_speed(bytes: &[u8], offset: usize, extended: usize) -> Option<u32> {
    let value = match word(bytes, offset)? {
        0 => return None,
        0xffff => dword(bytes, extended)?,
        value => value as u32,
    };
    (value != 0 && value != u32::MAX).then_some(value)
}

#[cfg(any(windows, target_os = "linux", test))]
fn memory_capacity(bytes: &[u8]) -> Option<u64> {
    let size = word(bytes, 0x0c)?;
    let capacity = match size {
        0 | 0xffff => return None,
        0x7fff => u64::from(dword(bytes, 0x1c)? & 0x7fff_ffff) * 1024 * 1024,
        size if size & 0x8000 != 0 => u64::from(size & 0x7fff) * 1024,
        size => u64::from(size) * 1024 * 1024,
    };
    (capacity > 0).then_some(capacity)
}

// SMBIOS Type 17: speed and configured speed are transfer rates (MT/s).
#[cfg(any(windows, target_os = "linux", test))]
fn smbios_memory(table: &[u8]) -> Vec<MemoryModule> {
    let mut result = Vec::new();
    let mut offset = 0usize;
    while let Some(header) = table.get(offset..offset + 4) {
        let length = header[1] as usize;
        if length < 4 {
            break;
        }
        let Some(body) = table.get(offset..offset + length) else {
            break;
        };
        let Some(tail) = table.get(offset + length..) else {
            break;
        };
        let Some(end) = tail.windows(2).position(|w| w == [0, 0]) else {
            break;
        };
        if header[0] == 17 && word(body, 0x0c).is_some_and(|size| size != 0) {
            let configured = memory_speed(body, 0x20, 0x58);
            let speed = configured.or_else(|| memory_speed(body, 0x15, 0x54));
            let strings: Vec<_> = tail[..end].split(|b| *b == 0).collect();
            let text = |index| {
                body.get(index)
                    .filter(|index| **index > 0)
                    .and_then(|index| strings.get(*index as usize - 1))
                    .and_then(|s| memory_label(&String::from_utf8_lossy(s)))
            };
            let part_number = text(0x1a);
            let capacity = memory_capacity(body);
            if speed.is_some() || part_number.is_some() || capacity.is_some() {
                let name = text(0x10).unwrap_or_else(|| format!("DIMM {}", result.len() + 1));
                result.push(MemoryModule {
                    name,
                    part_number,
                    speed: speed
                        .map(|speed| format!("{speed} MT/s"))
                        .unwrap_or_default(),
                    capacity,
                });
            }
        }
        if header[0] == 127 {
            break;
        }
        offset += length + end + 2;
    }
    result
}

#[cfg(target_os = "linux")]
fn memory_modules() -> Vec<MemoryModule> {
    std::fs::read("/sys/firmware/dmi/tables/DMI")
        .map(|table| smbios_memory(&table))
        .unwrap_or_default()
}

#[cfg(windows)]
fn memory_modules() -> Vec<MemoryModule> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemFirmwareTable, RSMB};
    // SAFETY: first call queries size without a buffer, second writes to the allocated buffer.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    if !(8..=16 * 1024 * 1024).contains(&size) {
        return Vec::new();
    }
    let mut table = vec![0; size as usize];
    let written = unsafe { GetSystemFirmwareTable(RSMB, 0, table.as_mut_ptr(), size) };
    if written < 8 || written > size {
        return Vec::new();
    }
    let length = dword(&table, 4).unwrap_or(0) as usize;
    table
        .get(8..8 + length)
        .filter(|_| length <= written as usize - 8)
        .map(smbios_memory)
        .unwrap_or_default()
}

#[cfg(target_os = "macos")]
fn memory_modules() -> Vec<MemoryModule> {
    macos_memory::read()
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn memory_modules() -> Vec<MemoryModule> {
    Vec::new()
}

#[cfg(target_os = "linux")]
fn vulnerabilities() -> Vec<(String, String)> {
    let mut entries: Vec<_> = std::fs::read_dir("/sys/devices/system/cpu/vulnerabilities")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            Some((
                entry.file_name().to_string_lossy().into_owned(),
                std::fs::read_to_string(entry.path())
                    .ok()?
                    .trim()
                    .to_owned(),
            ))
        })
        .collect();
    for name in ["spectre_v1", "spectre_v2", "meltdown"] {
        if !entries.iter().any(|(key, _)| key == name) {
            entries.push((name.into(), "未知".into()));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

#[cfg(windows)]
fn vulnerabilities() -> Vec<(String, String)> {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQuerySystemInformation(
            class: u32,
            buffer: *mut std::ffi::c_void,
            length: u32,
            returned: *mut u32,
        ) -> i32;
    }
    let query = |class| {
        let mut flags = [0u32; 8];
        let mut returned = 0;
        // SAFETY: output buffer is initialized, correctly aligned and has the supplied byte length.
        let status = unsafe {
            NtQuerySystemInformation(class, flags.as_mut_ptr().cast(), 32, &mut returned)
        };
        (status >= 0 && returned >= 4).then_some(flags[0])
    };
    windows_vulnerabilities(query(196), query(201))
}

#[cfg(any(windows, test))]
fn windows_vulnerabilities(kva: Option<u32>, speculation: Option<u32>) -> Vec<(String, String)> {
    let meltdown = match kva {
        Some(flags) if flags & 1 != 0 => "Mitigation: KVA shadow",
        Some(flags) if flags & (1 << 5) != 0 && flags & (1 << 4) == 0 => "Not affected",
        Some(flags) if flags & (1 << 5) != 0 && flags & (1 << 4) != 0 => {
            "Vulnerable: KVA shadow disabled"
        }
        _ => "未知",
    };
    let spectre = match speculation {
        Some(flags) if flags & (1 | (1 << 14)) != 0 => "Mitigation: branch prediction protection",
        Some(_) => "缓解未启用（系统报告）",
        None => "未知",
    };
    vec![
        ("Spectre v1".into(), "未知".into()),
        ("Spectre v2".into(), spectre.into()),
        ("Meltdown".into(), meltdown.into()),
    ]
}

#[cfg(not(any(windows, target_os = "linux")))]
fn vulnerabilities() -> Vec<(String, String)> {
    ["Spectre v1", "Spectre v2", "Meltdown"]
        .map(|name| (name.into(), "未知".into()))
        .into()
}

#[cfg(target_os = "macos")]
mod macos_memory {
    use super::{MemoryModule, memory_label};
    use std::{
        ffi::{CStr, c_void},
        ptr,
    };
    type Cf = *const c_void;
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IORegistryEntryFromPath(port: u32, path: *const i8) -> u32;
        fn IORegistryEntryCreateCFProperty(entry: u32, key: Cf, allocator: Cf, options: u32) -> Cf;
        fn IOObjectRelease(object: u32) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(allocator: Cf, string: *const i8, encoding: u32) -> Cf;
        fn CFRelease(object: Cf);
        fn CFGetTypeID(object: Cf) -> usize;
        fn CFDataGetTypeID() -> usize;
        fn CFDataGetLength(data: Cf) -> isize;
        fn CFDataGetBytePtr(data: Cf) -> *const u8;
    }
    fn property(entry: u32, name: &CStr) -> Vec<Option<String>> {
        // SAFETY: all strings are NUL terminated. CF objects are checked before access,
        // data is copied before releasing its owner, and owned CF handles are released.
        unsafe {
            let key = CFStringCreateWithCString(ptr::null(), name.as_ptr(), 0x08000100);
            if key.is_null() {
                return Vec::new();
            }
            let property = IORegistryEntryCreateCFProperty(entry, key, ptr::null(), 0);
            CFRelease(key);
            if property.is_null() {
                return Vec::new();
            }
            let mut values = Vec::new();
            if CFGetTypeID(property) == CFDataGetTypeID() {
                let length = CFDataGetLength(property);
                let bytes = CFDataGetBytePtr(property);
                if (1..=65536).contains(&length) && !bytes.is_null() {
                    let data = std::slice::from_raw_parts(bytes, length as usize);
                    values = data
                        .split(|b| *b == 0)
                        .map(|s| memory_label(&String::from_utf8_lossy(s)))
                        .collect();
                    // Only remove the final string terminator; empty slots retain their index.
                    if data.last() == Some(&0) {
                        values.pop();
                    }
                }
            }
            CFRelease(property);
            values
        }
    }

    pub fn read() -> Vec<MemoryModule> {
        // SAFETY: the registry entry is kept alive through all property reads, then released.
        unsafe {
            let entry = IORegistryEntryFromPath(0, c"IODeviceTree:/memory".as_ptr());
            if entry == 0 {
                return Vec::new();
            }
            let speeds = property(entry, c"dimm-speeds");
            let part_numbers = property(entry, c"dimm-part-number");
            let sizes = property(entry, c"dimm-sizes");
            IOObjectRelease(entry);
            let count = speeds.len().max(sizes.len()).max(part_numbers.len());
            (0..count)
                .filter_map(|index| {
                    let part_number = part_numbers.get(index).cloned().flatten();
                    let capacity = sizes
                        .get(index)
                        .and_then(|size| size.as_deref())
                        .and_then(super::memory_capacity_label);
                    let speed = speeds
                        .get(index)
                        .cloned()
                        .flatten()
                        .filter(|speed| speed.bytes().any(|b| b.is_ascii_digit()))
                        .unwrap_or_default();
                    if speed.is_empty() && capacity.is_none() && part_number.is_none() {
                        return None;
                    }
                    Some(MemoryModule {
                        name: format!("DIMM {}", index + 1),
                        part_number,
                        speed,
                        capacity,
                    })
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn module(configured: u16, extended: u32) -> Vec<u8> {
        let mut body = vec![0; 0x5c];
        body[0] = 17;
        body[1] = 0x5c;
        body[0x0c..0x0e].copy_from_slice(&8192u16.to_le_bytes());
        body[0x10] = 1;
        body[0x15..0x17].copy_from_slice(&3200u16.to_le_bytes());
        body[0x20..0x22].copy_from_slice(&configured.to_le_bytes());
        body[0x58..0x5c].copy_from_slice(&extended.to_le_bytes());
        body.extend_from_slice(b"DIMM_A1\0\0");
        body
    }

    #[test]
    fn smbios_prefers_configured_rate_and_handles_extended_rates() {
        let dimms = smbios_memory(&module(2666, 0));
        assert_eq!(dimms[0].name, "DIMM_A1");
        assert_eq!(dimms[0].speed, "2666 MT/s");
        assert_eq!(dimms[0].capacity, Some(8 * 1024 * 1024 * 1024));
        let dimms = smbios_memory(&module(0, 0));
        assert_eq!(dimms[0].speed, "3200 MT/s");
        assert_eq!(smbios_memory(&module(0xffff, 70000))[0].speed, "70000 MT/s");
        let mut empty = module(2666, 0);
        empty[0x0c..0x0e].fill(0);
        assert!(smbios_memory(&empty).is_empty());
    }

    #[test]
    fn smbios_capacity_handles_units_extended_and_unknown_sizes() {
        let mut table = module(2666, 0);
        for (size, extended, expected) in [
            (8192u16, 0u32, Some(8 * 1024u64.pow(3))),
            (0x8001, 0, Some(1024)),
            (0x7fff, 65536, Some(64 * 1024u64.pow(3))),
            (0x7fff, 0x8001_0000, Some(64 * 1024u64.pow(3))),
            (0x7fff, 0, None),
            (0xffff, 0, None),
            (0, 0, None),
        ] {
            table[0x0c..0x0e].copy_from_slice(&size.to_le_bytes());
            table[0x1c..0x20].copy_from_slice(&extended.to_le_bytes());
            assert_eq!(memory_capacity(&table), expected);
        }
        table[0x0c..0x0e].copy_from_slice(&0x7fffu16.to_le_bytes());
        assert_eq!(memory_capacity(&table[..0x1f]), None);
        assert_eq!(memory_capacity(&table[..0x0d]), None);
    }

    #[test]
    fn memory_size_labels_require_explicit_units_and_valid_capacity() {
        assert_eq!(memory_capacity_label("32 GB"), Some(32 * 1024u64.pow(3)));
        assert_eq!(memory_capacity_label("8192MB"), Some(8 * 1024u64.pow(3)));
        for value in [
            "",
            "Unknown",
            "32",
            "0 GB",
            "32 MHz",
            "18446744073709551615 TB",
        ] {
            assert_eq!(memory_capacity_label(value), None);
        }
    }

    #[test]
    fn smbios_reads_model_without_requiring_speed() {
        let mut table = module(0, 0);
        table[0x15..0x17].fill(0);
        table[0x17] = 2;
        table[0x1a] = 3;
        table.truncate(0x5c);
        table.extend_from_slice(b"DIMM_A1\0 Example Vendor \0 MODEL-1234 \0\0");
        let dimms = smbios_memory(&table);
        assert_eq!(dimms.len(), 1);
        assert_eq!(dimms[0].part_number.as_deref(), Some("MODEL-1234"));
        assert!(dimms[0].speed.is_empty());
        table[0x1a] = 250;
        assert_eq!(smbios_memory(&table)[0].part_number, None);
        table[0x17] = 0;
        table[0x0c..0x0e].copy_from_slice(&0xffffu16.to_le_bytes());
        assert!(smbios_memory(&table).is_empty());
        assert_eq!(memory_label(" To Be Filled By O.E.M. "), None);
        assert_eq!(memory_label("Unknown"), None);
    }

    #[test]
    fn truncated_smbios_never_reads_outside_the_structure() {
        let valid = module(2666, 0);
        for end in 0..valid.len() {
            assert!(smbios_memory(&valid[..end]).is_empty());
        }
        assert!(smbios_memory(&[17, 1, 0, 0, 0, 0]).is_empty());
        let mut short = vec![0; 0x15];
        short[0] = 17;
        short[1] = 0x15;
        short[0x0c] = 1;
        short.extend_from_slice(&[0, 0]);
        assert_eq!(smbios_memory(&short)[0].capacity, Some(1024 * 1024));
    }

    #[test]
    fn unavailable_mitigation_flags_are_not_reported_as_safe() {
        assert!(
            windows_vulnerabilities(None, None)
                .iter()
                .all(|(_, status)| status == "未知")
        );
        assert_eq!(windows_vulnerabilities(Some(0), Some(0))[2].1, "未知");
        assert_eq!(
            windows_vulnerabilities(Some(1 << 5), None)[2].1,
            "Not affected"
        );
        assert!(
            windows_vulnerabilities(Some((1 << 5) | (1 << 4)), None)[2]
                .1
                .starts_with("Vulnerable")
        );
        assert!(
            windows_vulnerabilities(Some(1), Some(1))[2]
                .1
                .starts_with("Mitigation")
        );
        assert!(
            windows_vulnerabilities(None, Some(1 << 14))[1]
                .1
                .starts_with("Mitigation")
        );
    }
}
