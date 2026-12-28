use sysinfo::System;

#[derive(Clone, Debug, Default)]
pub struct MemoryModule {
    pub name: String,
    pub speed: String,
    pub configured: bool,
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
    pub features: Vec<String>,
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

fn instruction_sets() -> Vec<String> {
    let mut features = Vec::new();
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        macro_rules! detect {
            ($($feature:tt),+ $(,)?) => {$(
                if std::is_x86_feature_detected!($feature) {
                    features.push($feature.to_uppercase());
                }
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
                if std::arch::is_aarch64_feature_detected!($feature) {
                    features.push($feature.to_uppercase());
                }
            )+};
        }
        detect!(
            "neon", "aes", "pmull", "sha2", "sha3", "sha512", "crc", "atomics", "fp16", "fhm",
            "dotprod", "rdm", "sve", "sve2", "i8mm", "bf16", "rng", "bti"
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
                features.extend(values.split_whitespace().map(str::to_owned));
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
            if let Some(speed) = configured.or_else(|| memory_speed(body, 0x15, 0x54)) {
                let strings: Vec<_> = tail[..end].split(|b| *b == 0).collect();
                let name = body
                    .get(0x10)
                    .filter(|index| **index > 0)
                    .and_then(|index| strings.get(*index as usize - 1))
                    .map(|s| String::from_utf8_lossy(s).trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("DIMM {}", result.len() + 1));
                result.push(MemoryModule {
                    name,
                    speed: format!("{speed} MT/s"),
                    configured: configured.is_some(),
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
    use super::MemoryModule;
    use std::{ffi::c_void, ptr};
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
    pub fn read() -> Vec<MemoryModule> {
        // SAFETY: all strings are NUL terminated. CF objects are checked before access,
        // data is copied before releasing its owner, and owned IOKit/CF handles are released.
        unsafe {
            let entry = IORegistryEntryFromPath(0, c"IODeviceTree:/memory".as_ptr());
            if entry == 0 {
                return Vec::new();
            }
            let key = CFStringCreateWithCString(ptr::null(), c"dimm-speeds".as_ptr(), 0x08000100);
            if key.is_null() {
                IOObjectRelease(entry);
                return Vec::new();
            }
            let property = IORegistryEntryCreateCFProperty(entry, key, ptr::null(), 0);
            CFRelease(key);
            IOObjectRelease(entry);
            if property.is_null() {
                return Vec::new();
            }
            let mut modules = Vec::new();
            if CFGetTypeID(property) == CFDataGetTypeID() {
                let length = CFDataGetLength(property);
                let bytes = CFDataGetBytePtr(property);
                if (1..=65536).contains(&length) && !bytes.is_null() {
                    for (index, speed) in std::slice::from_raw_parts(bytes, length as usize)
                        .split(|b| *b == 0)
                        .filter(|s| !s.is_empty())
                        .enumerate()
                    {
                        let speed = String::from_utf8_lossy(speed).trim().to_owned();
                        if speed.bytes().any(|b| b.is_ascii_digit()) {
                            modules.push(MemoryModule {
                                name: format!("DIMM {}", index + 1),
                                speed,
                                configured: true,
                            });
                        }
                    }
                }
            }
            CFRelease(property);
            modules
        }
    }
}
