use crate::{
    gpu_temperature, hardware,
    model::{Gpu, Identity, Network, Process, Sensor, Snapshot, rate},
};
use std::{
    net::IpAddr,
    sync::{
        atomic::AtomicBool,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use sysinfo::{Components, Gpus, Networks, Signal, System, Users};
#[cfg(any(not(windows), test))]
use sysinfo::{Pid, ProcessesToUpdate};
#[cfg(not(target_os = "linux"))]
use {crate::model::Disk, sysinfo::Disks};

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Terminate,
    Kill,
    Suspend,
    Resume,
}

impl Action {
    pub fn title(self) -> &'static str {
        match self {
            Self::Terminate => "请求结束",
            Self::Kill => "强制结束",
            Self::Suspend => "暂停进程",
            Self::Resume => "恢复进程",
        }
    }
    fn signal(self) -> Signal {
        match self {
            Self::Terminate => Signal::Term,
            Self::Kill => Signal::Kill,
            Self::Suspend => Signal::Stop,
            Self::Resume => Signal::Continue,
        }
    }
    pub fn supported(self) -> bool {
        sysinfo::SUPPORTED_SIGNALS.contains(&self.signal())
    }
}

pub struct Collector {
    system: System,
    #[cfg(not(target_os = "linux"))]
    disks: Option<Disks>,
    #[cfg(target_os = "linux")]
    disks: crate::linux_disks::Collector,
    networks: Option<Networks>,
    gpus: Option<Gpus>,
    components: Option<Components>,
    users: Option<Users>,
    previous: Instant,
    notes: Vec<String>,
    smart: crate::smart::Monitor,
    tpm: crate::tpm::Report,
    hardware: crate::hardware_info::Probe,
    oui: crate::oui::Database,
    buses: crate::buses::Probe,
    #[cfg(target_os = "linux")]
    gpu_bus: crate::gpu_dbus::Monitor,
    #[cfg(target_os = "linux")]
    gpu_sysfs: crate::gpu_sysfs::Probe,
    vcgencmd: crate::vcgencmd::Monitor,
    #[cfg(windows)]
    libre_hardware_monitor: crate::libre_hardware_monitor::Monitor,
}

impl Collector {
    pub fn new() -> Result<Self, String> {
        let system = System::new_all().map_err(|e| e.to_string())?;
        let mut notes = Vec::new();
        fn optional<T>(
            value: Result<T, sysinfo::Error>,
            name: &str,
            notes: &mut Vec<String>,
        ) -> Option<T> {
            value.map_err(|e| notes.push(format!("{name}: {e}"))).ok()
        }
        #[cfg(not(target_os = "linux"))]
        let disks = optional(Disks::new_with_refreshed_list(), "磁盘", &mut notes);
        #[cfg(target_os = "linux")]
        let disks = crate::linux_disks::Collector::new();
        let networks = optional(Networks::new_with_refreshed_list(), "网络", &mut notes);
        let gpus = optional(Gpus::new_with_refreshed_list(), "GPU", &mut notes);
        let components = optional(
            Components::new_with_refreshed_list(),
            "温度传感器",
            &mut notes,
        );
        let users = optional(Users::new_with_refreshed_list(), "用户", &mut notes);
        let hardware = crate::hardware_info::Probe::new(&system);
        let tpm = read_tpm_once();
        Ok(Self {
            system,
            disks,
            networks,
            gpus,
            components,
            users,
            previous: Instant::now(),
            notes,
            smart: crate::smart::Monitor::new(),
            tpm,
            hardware,
            oui: crate::oui::Database::new(),
            buses: crate::buses::Probe::new(),
            #[cfg(target_os = "linux")]
            gpu_bus: crate::gpu_dbus::Monitor::new(),
            #[cfg(target_os = "linux")]
            gpu_sysfs: crate::gpu_sysfs::Probe::new(),
            vcgencmd: crate::vcgencmd::Monitor::new(),
            #[cfg(windows)]
            libre_hardware_monitor: crate::libre_hardware_monitor::Monitor::new(),
        })
    }

    pub fn sample(&mut self) -> Snapshot {
        self.system.refresh_all();
        #[cfg(not(target_os = "linux"))]
        if let Some(disks) = &mut self.disks {
            disks.refresh(true);
        }
        if let Some(networks) = &mut self.networks {
            networks.refresh(true);
        }
        if let Some(gpus) = &mut self.gpus {
            gpus.refresh(true);
        }
        if let Some(components) = &mut self.components {
            components.refresh(true);
        }
        let now = Instant::now();
        let elapsed = now.duration_since(self.previous);
        let core_count = self.system.cpus().len().max(1) as f64;
        let processes = self
            .system
            .processes()
            .values()
            .map(|p| {
                let user = p
                    .user_id()
                    .and_then(|id| self.users.as_ref()?.get_user_by_id(id))
                    .map(|u| u.name())
                    .unwrap_or("N/A");
                Process {
                    identity: Identity {
                        pid: p.pid().as_u32(),
                        start: p.start_time(),
                    },
                    name: p.name().to_string_lossy().into_owned(),
                    user: user.into(),
                    status: p.status().to_string(),
                    command: p
                        .cmd()
                        .iter()
                        .map(|s| s.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join(" "),
                    cpu: (p.cpu_usage() as f64 / core_count).clamp(0.0, 100.0),
                    memory: p.memory(),
                }
            })
            .collect();
        #[cfg(target_os = "linux")]
        let disks = self.disks.sample();
        #[cfg(not(target_os = "linux"))]
        let disks = self
            .disks
            .as_ref()
            .map(|disks| {
                disks
                    .iter()
                    .map(|d| {
                        let name = d.name().to_string_lossy().into_owned();
                        let io = d.usage();
                        Disk {
                            id: format!("{name}:{}", d.mount_point().display()),
                            name,
                            mount: d.mount_point().to_string_lossy().into_owned(),
                            capacity: None,
                            filesystem: Some((d.total_space(), d.available_space())),
                            read: Some(rate(io.read_bytes, 0, elapsed)),
                            write: Some(rate(io.written_bytes, 0, elapsed)),
                            read_iops: None,
                            write_iops: None,
                            busy: None,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut networks: Vec<Network> = self
            .networks
            .as_ref()
            .map(|nets| {
                nets.iter()
                    .map(|(name, network)| {
                        let mut ips: Vec<_> = network
                            .ip_networks()
                            .iter()
                            .map(ToString::to_string)
                            .collect();
                        sort_ip_strings(&mut ips);
                        Network {
                            name: name.to_string_lossy().into_owned(),
                            mac: if network.mac_address().0 == [0; 6] {
                                "N/A".into()
                            } else {
                                network.mac_address().to_string()
                            },
                            ips,
                            vendor: self.oui.vendor(network.mac_address().0),
                            receive_link: network.receive_link_speed().filter(|n| *n > 0),
                            transmit_link: network.transmit_link_speed().filter(|n| *n > 0),
                            recv: Some(rate(network.received(), 0, elapsed)),
                            sent: Some(rate(network.transmitted(), 0, elapsed)),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        networks.sort_by(|a, b| a.name.cmp(&b.name));
        let temperatures = gpu_temperature::read();
        let mut gpus: Vec<Gpu> = self
            .gpus
            .as_ref()
            .map(|gpus| {
                gpus.iter()
                    .map(|g| Gpu {
                        id: g.pci().to_string(),
                        name: g.model().or(g.vendor()).unwrap_or("GPU").into(),
                        usage: g
                            .usage()
                            .filter(|v| v.is_finite())
                            .map(|v| (v as f64).clamp(0.0, 100.0)),
                        used: g.used_memory(),
                        total: g.total_memory(),
                        temperature: temperatures.get(&g.pci().to_string()).copied(),
                        default_adapter: None,
                        discrete: None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        #[cfg(target_os = "linux")]
        crate::gpu_sysfs::merge(
            &mut gpus,
            self.gpu_sysfs.read(std::path::Path::new("/sys/class/drm")),
        );
        self.merge_bus_gpus(&mut gpus);
        let mut sensors = if cfg!(target_os = "linux") {
            hardware::hwmon(std::path::Path::new("/sys/class/hwmon"))
        } else {
            Vec::new()
        };
        if !sensors.iter().any(|s| s.kind == "温度")
            && let Some(components) = &self.components
        {
            sensors.extend(components.iter().filter_map(|c| {
                Some(Sensor {
                    name: c.label().into(),
                    kind: "温度",
                    value: c.temperature().filter(|v| v.is_finite())? as f64,
                    unit: "°C",
                    limit: c.critical().filter(|v| v.is_finite()).map(|v| v as f64),
                })
            }));
        }
        // Linux GPU temperatures are already present in the hwmon sensor list.
        #[cfg(not(target_os = "linux"))]
        sensors.extend(gpus.iter().filter_map(|gpu| {
            Some(Sensor {
                name: gpu.name.clone(),
                kind: "温度",
                value: gpu.temperature?,
                unit: "°C",
                limit: None,
            })
        }));
        let firmware = self.vcgencmd.poll();
        sensors.extend(firmware.sensors.iter().cloned());
        #[cfg(windows)]
        crate::libre_hardware_monitor::merge(&mut sensors, self.libre_hardware_monitor.poll());
        self.previous = now;
        Snapshot {
            at: now,
            cpu: self.system.global_cpu_usage() as f64,
            cores: self
                .system
                .cpus()
                .iter()
                .map(|c| c.usage() as f64)
                .collect(),
            cpu_info: self.hardware.cpu(&self.system),
            memory_modules: self.hardware.memory.clone(),
            memory_used: self
                .system
                .total_memory()
                .saturating_sub(self.system.available_memory()),
            memory_total: self.system.total_memory(),
            swap_used: self.system.used_swap(),
            swap_total: self.system.total_swap(),
            networks,
            processes,
            disks,
            gpus,
            sensors,
            notes: self.notes.clone(),
            smart: self.smart.state(),
            tpm: self.tpm.clone(),
            buses: self.buses.sample(),
        }
    }
}

fn read_tpm_once() -> crate::tpm::Report {
    let stop = AtomicBool::new(false);
    crate::tpm::read(&stop).unwrap_or_else(|error| crate::tpm::Report {
        devices: Vec::new(),
        notes: vec![format!("TPM 读取失败：{error}")],
    })
}

impl Collector {
    fn merge_bus_gpus(&self, gpus: &mut Vec<Gpu>) {
        #[cfg(target_os = "linux")]
        let had_native = !gpus.is_empty();
        #[cfg(target_os = "linux")]
        for adapter in self.gpu_bus.adapters() {
            let existing = gpus.iter_mut().find(|gpu| {
                adapter
                    .pci
                    .as_ref()
                    .is_some_and(|pci| pci.eq_ignore_ascii_case(&gpu.id))
                    || (!gpu.name.is_empty()
                        && adapter
                            .name
                            .to_lowercase()
                            .contains(&gpu.name.to_lowercase()))
            });
            if let Some(gpu) = existing {
                gpu.default_adapter = adapter.default;
                gpu.discrete = adapter.discrete;
            } else if !had_native || adapter.pci.is_some() {
                gpus.push(Gpu {
                    id: adapter
                        .pci
                        .unwrap_or_else(|| format!("dbus:{}", adapter.name)),
                    name: adapter.name,
                    default_adapter: adapter.default,
                    discrete: adapter.discrete,
                    ..Gpu::default()
                });
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = gpus;
    }

    pub fn wait_for_smart(&self, timeout: Duration) {
        self.smart.wait(timeout);
    }
}

fn sort_ip_strings(ips: &mut [String]) {
    ips.sort_by(|a, b| ip_sort_key(a).cmp(&ip_sort_key(b)).then_with(|| a.cmp(b)));
}

fn ip_sort_key(value: &str) -> (u8, [u8; 16]) {
    let address = value.split('/').next().unwrap_or(value);
    match address.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            let mut bytes = [0; 16];
            bytes[..4].copy_from_slice(&ip.octets());
            (4, bytes)
        }
        Ok(IpAddr::V6(ip)) => (6, ip.octets()),
        Err(_) => (u8::MAX, [0; 16]),
    }
}

fn validate_identity(target: &Identity, actual: u64) -> Result<(), String> {
    if target.pid <= 1 || target.pid == std::process::id() || target.start == 0 {
        return Err("不能操作关键进程、本程序或身份无法确认的进程".into());
    }
    if target.start != actual {
        return Err("原进程已退出或 PID 已复用，请刷新后重试".into());
    }
    Ok(())
}

pub fn perform_action(target: &Identity, action: Action) -> Result<String, String> {
    validate_identity(target, target.start)?;
    if !action.supported() {
        return Err(format!(
            "当前平台不支持{}；Windows 可使用强制结束",
            action.title()
        ));
    }
    act_native(target, action)
}

#[cfg(not(windows))]
fn act_native(target: &Identity, action: Action) -> Result<String, String> {
    let mut system = System::new().map_err(|e| e.to_string())?;
    let pid = Pid::from_u32(target.pid);
    system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    let process = system.process(pid).ok_or("进程已经退出")?;
    validate_identity(target, process.start_time())?;
    match process.kill_with(action.signal()) {
        Some(true) => Ok(format!(
            "已向 PID {} 发送{}请求，请观察后续状态",
            target.pid,
            action.title()
        )),
        Some(false) => Err("操作失败：权限不足、受保护进程或进程已退出".into()),
        None => Err("平台不支持此进程操作".into()),
    }
}

#[cfg(windows)]
fn act_native(target: &Identity, action: Action) -> Result<String, String> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE},
        System::Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
            TerminateProcess,
        },
    };
    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: this handle was acquired by OpenProcess and is closed exactly once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    // SAFETY: request access only to the selected process, then verify creation time using the
    // same handle passed to TerminateProcess. PID reuse cannot redirect this open handle.
    unsafe {
        let raw = OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            target.pid,
        );
        if raw.is_null() {
            return Err(format!(
                "无法打开进程（权限不足或已退出）：{}",
                std::io::Error::last_os_error()
            ));
        }
        let handle = Handle(raw);
        let mut created: FILETIME = std::mem::zeroed();
        let mut exited: FILETIME = std::mem::zeroed();
        let mut kernel: FILETIME = std::mem::zeroed();
        let mut user: FILETIME = std::mem::zeroed();
        if GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) == 0 {
            return Err(format!(
                "无法确认进程身份：{}",
                std::io::Error::last_os_error()
            ));
        }
        let ticks = ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64;
        let start = (ticks / 10_000_000).saturating_sub(11_644_473_600);
        validate_identity(target, start)?;
        if TerminateProcess(handle.0, 1) == 0 {
            return Err(format!("结束进程失败：{}", std::io::Error::last_os_error()));
        }
    }
    Ok(format!(
        "已向 PID {} 发送{}请求，请观察后续状态",
        target.pid,
        action.title()
    ))
}

pub enum Command {
    RefreshSmart,
    Interval(Duration),
    Pause(bool),
    Act(Identity, Action),
    Stop,
}
pub enum Event {
    Sample(Box<Snapshot>),
    Message(String),
    Failed(String),
}

pub fn start_worker(interval: Duration) -> (Sender<Command>, Receiver<Event>) {
    let (commands, inbox) = mpsc::channel();
    let (outbox, events) = mpsc::channel();
    thread::spawn(move || {
        let mut collector = match Collector::new() {
            Ok(c) => c,
            Err(e) => {
                let _ = outbox.send(Event::Failed(e));
                return;
            }
        };
        let mut interval = interval;
        let mut paused = false;
        let mut deadline = Instant::now() + interval;
        loop {
            let wait = if paused {
                Duration::from_secs(60)
            } else {
                deadline.saturating_duration_since(Instant::now())
            };
            match inbox.recv_timeout(wait) {
                Ok(Command::RefreshSmart) => collector.smart.refresh(),
                Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Command::Interval(value)) => {
                    interval = value;
                    deadline = Instant::now() + interval;
                }
                Ok(Command::Pause(value)) => {
                    paused = value;
                    deadline = Instant::now() + interval;
                }
                Ok(Command::Act(target, action)) => {
                    let message = perform_action(&target, action).unwrap_or_else(|e| e);
                    if outbox.send(Event::Message(message)).is_err() {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) if !paused => {
                    let snapshot = collector.sample();
                    if outbox.send(Event::Sample(Box::new(snapshot))).is_err() {
                        break;
                    }
                    deadline = Instant::now() + interval;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    });
    (commands, events)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kills_only_a_child_started_by_the_test() {
        let mut command;
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command = std::process::Command::new("powershell.exe");
            command.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 30",
            ]);
            command.creation_flags(0x08000000);
        }
        #[cfg(unix)]
        {
            command = std::process::Command::new("sleep");
            command.arg("30");
        }
        struct ChildGuard(std::process::Child);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut child = ChildGuard(command.spawn().unwrap());
        let pid = Pid::from_u32(child.0.id());
        let mut system = System::new().unwrap();
        system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
        let start = system.process(pid).unwrap().start_time();
        perform_action(
            &Identity {
                pid: pid.as_u32(),
                start,
            },
            Action::Kill,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while child.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "child did not exit");
            thread::sleep(Duration::from_millis(20));
        }
    }
    #[test]
    fn protects_self_and_reused_pid() {
        assert!(
            validate_identity(
                &Identity {
                    pid: std::process::id(),
                    start: 1
                },
                1
            )
            .is_err()
        );
        assert!(validate_identity(&Identity { pid: 1, start: 1 }, 1).is_err());
        assert!(
            validate_identity(
                &Identity {
                    pid: 123456,
                    start: 10
                },
                11
            )
            .is_err()
        );
    }
    #[test]
    fn sorts_network_ips_by_address_family_and_value() {
        let mut ips = vec![
            "fe80::2/64".to_string(),
            "10.0.0.10/24".to_string(),
            "10.0.0.2/24".to_string(),
            "2001:db8::1/64".to_string(),
            "192.168.1.1/24".to_string(),
        ];
        sort_ip_strings(&mut ips);
        assert_eq!(
            ips,
            [
                "10.0.0.2/24",
                "10.0.0.10/24",
                "192.168.1.1/24",
                "2001:db8::1/64",
                "fe80::2/64"
            ]
        );
    }
    #[test]
    fn samples_real_system() {
        let mut collector = Collector::new().unwrap();
        thread::sleep(Duration::from_millis(250));
        let data = collector.sample();
        assert!(data.memory_total > 0);
        assert!(!data.cores.is_empty());
        assert!((0.0..=100.0).contains(&data.cpu));
        assert!(
            data.processes
                .iter()
                .any(|p| p.identity.pid == std::process::id())
        );
    }
}
