mod command;
mod cpu_bench;
mod disk_test;
mod dmesg;
mod docker;
mod language_init;
mod license;
mod network_diag;
mod ntp;
mod rdp_cert;
mod runtime_install;
mod s3;
mod smb;
mod ssl_port;
mod storage;
mod vpk;
mod windows_tools;
mod wol;

pub fn s3_copy(
    source: &str,
    target: &str,
    recursive: bool,
    region: Option<&str>,
    profile: Option<&str>,
    endpoint: Option<&str>,
) -> Result<(), String> {
    s3::copy(source, target, recursive, region, profile, endpoint)
}

use crate::{
    terminal::Key,
    ui::{Line, Style, fit},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Smb,
    Ntp,
    Wol,
    Zfs,
    Btrfs,
    Mdadm,
    Windows,
    RdpCert,
    License,
    DiskTest,
    Dmesg,
    LanguageInit,
    InstallNode,
    InstallPython,
    InstallRust,
    Vpk,
    S3,
    CpuBench,
    SslPort,
    Docker,
    Traceroute,
    Routes,
}
impl Kind {
    fn auto_refresh(self) -> bool {
        matches!(
            self,
            Self::Smb | Self::Zfs | Self::Btrfs | Self::Mdadm | Self::Dmesg
        )
    }
    fn install_language(self) -> Option<runtime_install::Language> {
        match self {
            Self::InstallNode => Some(runtime_install::Language::Node),
            Self::InstallPython => Some(runtime_install::Language::Python),
            Self::InstallRust => Some(runtime_install::Language::Rust),
            _ => None,
        }
    }
}
struct Entry {
    kind: Kind,
    title: &'static str,
    description: &'static str,
}
enum ResultData {
    Smb(smb::Report),
    Ntp(ntp::Sample),
    Storage(storage::Report),
    Wol(String),
    Windows(windows_tools::Outcome),
    RdpCert(rdp_cert::Mode, rdp_cert::Outcome),
    License(String),
    DiskTest(String),
    Dmesg(dmesg::Snapshot),
    LanguageInit(String),
    Install(runtime_install::Language, String),
    Vpk(String),
    S3(Vec<s3::Item>, Option<String>),
    CpuBench(cpu_bench::Report),
    SslPort(ssl_port::Report),
    Docker(docker::Report),
    Traceroute(network_diag::TraceReport),
    Routes(String),
}
struct Job {
    kind: Kind,
    receiver: Receiver<Result<ResultData, String>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.thread.take() {
            // Reap external commands before exiting. Native queries/DNS and
            // an already requested UDP send may finish independently.
            if worker.is_finished()
                || (cfg!(unix) && self.kind == Kind::Smb)
                || matches!(self.kind, Kind::Zfs | Kind::Btrfs | Kind::Mdadm)
                || matches!(self.kind, Kind::Dmesg | Kind::S3)
            {
                let _ = worker.join();
            }
        }
    }
}

pub struct Tools {
    entries: Vec<Entry>,
    backend: Option<smb::Backend>,
    zfs: Option<storage::Backend>,
    btrfs: Option<storage::Backend>,
    mdadm: Option<storage::Backend>,
    zfs_report: Option<storage::Report>,
    btrfs_report: Option<storage::Report>,
    mdadm_report: Option<storage::Report>,
    selected: usize,
    page: Option<Kind>,
    scroll: usize,
    report: Option<smb::Report>,
    sample: Option<ntp::Sample>,
    server: String,
    editing: Option<String>,
    confirming: bool,
    message: String,
    job: Option<Job>,
    started: Option<(Kind, Instant)>,
    wol: wol::Form,
    windows: windows_tools::Form,
    rdp_cert: rdp_cert::Form,
    license: license::Form,
    disk_test: disk_test::Form,
    dmesg_path: Option<std::path::PathBuf>,
    dmesg: dmesg::Form,
    language_backends: language_init::Backends,
    language_init: language_init::Form,
    install_backend: Option<runtime_install::Backend>,
    install_forms: [runtime_install::Form; 3],
    vpk_path: Option<std::path::PathBuf>,
    vpk: vpk::Form,
    s3: s3::Browser,
    cpu_bench_reports: [Option<cpu_bench::Report>; 2],
    cpu_bench_mode: cpu_bench::Mode,
    cpu_bench_progress: Arc<std::sync::atomic::AtomicUsize>,
    ssl_port_path: Option<std::path::PathBuf>,
    ssl_port: ssl_port::Form,
    docker_path: Option<std::path::PathBuf>,
    docker_report: Option<docker::Report>,
    trace_backend: Option<network_diag::TraceBackend>,
    route_backend: Option<network_diag::Backend>,
    trace_target: String,
    trace_draft: Option<String>,
    trace_report: Option<network_diag::TraceReport>,
    route_report: Option<String>,
}

impl Tools {
    pub fn new() -> Self {
        let mut tools = Self::with_backends(
            smb::Backend::detect(),
            storage::Backend::zfs(),
            storage::Backend::btrfs(),
            storage::Backend::mdadm(),
        );
        if windows_tools::available() {
            tools.entries.push(Entry {
                kind: Kind::Windows,
                title: "Windows 系统工具",
                description: "WSL2、远程桌面与可选应用卸载（逐项确认）",
            });
        }
        if rdp_cert::available() {
            tools.entries.push(Entry {
                kind: Kind::RdpCert,
                title: "远程桌面证书",
                description: "为 Windows RDP 设置 PFX 或 PEM 证书",
            });
        }
        if license::available() {
            tools.entries.push(Entry {
                kind: Kind::License,
                title: "Windows 许可与激活",
                description: "设置 KMS 主机、产品密钥、激活及查看许可计数",
            });
        }
        tools.entries.push(Entry {
            kind: Kind::DiskTest,
            title: "磁盘循环写入测试",
            description: "指定目录循环写入与验证、验证已有数据、保存速度 CSV",
        });
        tools.dmesg_path = dmesg::detect();
        if tools.dmesg_path.is_some() {
            tools.entries.push(Entry {
                kind: Kind::Dmesg,
                title: "Kernel dmesg",
                description: "实时查看内核日志、滚动浏览",
            });
        }
        if tools.language_backends.any() {
            tools.entries.push(Entry {
                kind: Kind::LanguageInit,
                title: "空项目初始化工具",
                description: "创建 Node.js、Python 或 Rust 项目",
            });
        }
        tools.install_backend = runtime_install::Backend::detect();
        if tools.install_backend.is_some() {
            for (kind, title) in [
                (Kind::InstallNode, "Node.js 安装工具"),
                (Kind::InstallPython, "Python 安装工具"),
                (Kind::InstallRust, "Rust 安装工具"),
            ] {
                tools.entries.push(Entry {
                    kind,
                    title,
                    description: "使用本机包管理器安装运行环境（需确认）",
                });
            }
        }
        tools.vpk_path = vpk::detect();
        if tools.vpk_path.is_some() {
            tools.entries.push(Entry {
                kind: Kind::Vpk,
                title: "Velopack VPK 安装工具",
                description: "通过 .NET 全局工具安装 VPK",
            });
        }
        tools.entries.push(Entry {
            kind: Kind::S3,
            title: "S3 文件浏览器",
            description: "浏览已授权的 S3 存储桶与对象",
        });
        tools.entries.push(Entry {
            kind: Kind::CpuBench,
            title: "CPU 跑分",
            description: "质数、哈希、加密与压缩吞吐量",
        });
        tools.ssl_port_path = ssl_port::detect();
        if tools.ssl_port_path.is_some() {
            tools.entries.push(Entry {
                kind: Kind::SslPort,
                title: "SSL/TLS 端口检查",
                description: "证书、有效期、OCSP 与 Early Data",
            });
        }
        tools.docker_path = docker::detect();
        if tools.docker_path.is_some() {
            tools.entries.push(Entry {
                kind: Kind::Docker,
                title: "Docker 容器",
                description: "名称、Compose 项目、网络、卷及 CPU/内存占用",
            });
        }
        tools.trace_backend = network_diag::trace_backend();
        if tools.trace_backend.is_some() {
            tools.entries.push(Entry {
                kind: Kind::Traceroute,
                title: "Traceroute 路径追踪",
                description: "原生 ICMP 追踪网络跳点与 IP 估计位置",
            });
        }
        tools.route_backend = network_diag::route_backend();
        if tools.route_backend.is_some() {
            tools.entries.push(Entry {
                kind: Kind::Routes,
                title: "本机路由表",
                description: "查看系统 IPv4/IPv6 路由",
            });
        }
        tools
    }

    fn with_backends(
        backend: Option<smb::Backend>,
        zfs: Option<storage::Backend>,
        btrfs: Option<storage::Backend>,
        mdadm: Option<storage::Backend>,
    ) -> Self {
        let mut entries = Vec::new();
        if let Some(backend) = &backend {
            entries.push(Entry {
                kind: Kind::Smb,
                title: "SMB 连接状态",
                description: backend.label(),
            });
        }
        entries.push(Entry {
            kind: Kind::Ntp,
            title: "NTP 校时",
            description: "查询服务器时间、偏差，确认后设置系统时间",
        });
        entries.push(Entry {
            kind: Kind::Wol,
            title: "WOL 唤醒",
            description: "向目标 MAC 发送网络唤醒包，可指定广播地址与网卡",
        });
        if zfs.is_some() {
            entries.push(Entry {
                kind: Kind::Zfs,
                title: "ZFS 存储",
                description: "池、vdev / RAID、设备、数据集与错误状态",
            });
        }
        if btrfs.is_some() {
            entries.push(Entry {
                kind: Kind::Btrfs,
                title: "Btrfs 存储",
                description: "文件系统、设备、子卷、RAID profile 与错误状态",
            });
        }
        if mdadm.is_some() {
            entries.push(Entry {
                kind: Kind::Mdadm,
                title: "MD RAID（mdadm）",
                description: "Linux 软件 RAID、成员关系、故障与同步进度",
            });
        }
        let language_backends = language_init::Backends::detect();
        Self {
            entries,
            backend,
            zfs,
            btrfs,
            mdadm,
            zfs_report: None,
            btrfs_report: None,
            mdadm_report: None,
            selected: 0,
            page: None,
            scroll: 0,
            report: None,
            sample: None,
            server: "pool.ntp.org".into(),
            editing: None,
            confirming: false,
            message: String::new(),
            job: None,
            started: None,
            wol: wol::Form::new(),
            windows: windows_tools::Form::new(),
            rdp_cert: rdp_cert::Form::new(),
            license: license::Form::new(),
            disk_test: disk_test::Form::new(),
            dmesg_path: None,
            dmesg: dmesg::Form::new(),
            language_init: language_init::Form::new(&language_backends),
            language_backends,
            install_backend: None,
            install_forms: [
                runtime_install::Form::new(runtime_install::Language::Node),
                runtime_install::Form::new(runtime_install::Language::Python),
                runtime_install::Form::new(runtime_install::Language::Rust),
            ],
            vpk_path: None,
            vpk: vpk::Form::new(),
            s3: s3::Browser::default(),
            cpu_bench_reports: [None, None],
            cpu_bench_mode: cpu_bench::Mode::Single,
            cpu_bench_progress: cpu_bench::progress(),
            ssl_port_path: None,
            ssl_port: ssl_port::Form::new(),
            docker_path: None,
            docker_report: None,
            trace_backend: None,
            route_backend: None,
            trace_target: "1.1.1.1".into(),
            trace_draft: None,
            trace_report: None,
            route_report: None,
        }
    }

    fn refresh(&mut self, kind: Kind) {
        if kind == Kind::Wol {
            return;
        }
        if self.job.is_some() {
            self.message = "查询正在进行，请稍候".into();
            return;
        }
        self.message.clear();
        if kind == Kind::SslPort {
            self.ssl_port.clear();
        }
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let backend = self.backend.clone();
        let storage_backend = match kind {
            Kind::Zfs => self.zfs.clone(),
            Kind::Btrfs => self.btrfs.clone(),
            Kind::Mdadm => self.mdadm.clone(),
            _ => None,
        };
        let server = self.server.clone();
        let dmesg_path = self.dmesg_path.clone();
        let s3_bucket = self.s3.bucket.clone();
        let s3_prefix = self.s3.prefix.clone();
        let s3_token = self.s3.page_token.clone();
        let s3_connection = self.s3.connection();
        let ssl_port_path = self.ssl_port_path.clone();
        let docker_path = self.docker_path.clone();
        let trace_backend = self.trace_backend.clone();
        let route_backend = self.route_backend.clone();
        let trace_target = self.trace_target.clone();
        let ssl_target = self.ssl_port.target().to_owned();
        if kind != Kind::Ntp {
            self.started = Some((kind, Instant::now()));
        } else {
            self.sample = None;
            self.confirming = false;
        }
        let worker = thread::spawn(move || {
            let result = match kind {
                Kind::Smb => backend
                    .ok_or_else(|| "SMB 工具不可用".to_string())
                    .and_then(|backend| backend.read(&cancelled))
                    .map(ResultData::Smb),
                Kind::Ntp => ntp::query(&server).map(ResultData::Ntp),
                Kind::Zfs | Kind::Btrfs | Kind::Mdadm => storage_backend
                    .ok_or_else(|| "存储工具不可用".to_string())
                    .and_then(|backend| backend.read(&cancelled))
                    .map(ResultData::Storage),
                Kind::Wol => Err("WOL 需要手动发送".into()),
                Kind::CpuBench => Err("按 s 开始 CPU 跑分".into()),
                Kind::SslPort => ssl_port_path
                    .ok_or_else(|| "未找到 OpenSSL".to_string())
                    .and_then(|path| ssl_port::check(&path, &ssl_target, &cancelled))
                    .map(ResultData::SslPort),
                Kind::Docker => docker_path
                    .ok_or_else(|| "未找到 Docker CLI".to_string())
                    .and_then(|path| docker::read(&path, &cancelled))
                    .map(ResultData::Docker),
                Kind::Traceroute => trace_backend
                    .ok_or_else(|| "未找到 traceroute 命令".to_string())
                    .and_then(|backend| network_diag::trace(&backend, &trace_target, &cancelled))
                    .map(ResultData::Traceroute),
                Kind::Routes => route_backend
                    .ok_or_else(|| "未找到路由查询命令".to_string())
                    .and_then(|backend| network_diag::routes(&backend, &cancelled))
                    .map(ResultData::Routes),
                Kind::Windows => windows_tools::run(None, &cancelled).map(ResultData::Windows),
                Kind::License => Err("请选择许可查询或操作".into()),
                Kind::DiskTest => Err("请选择磁盘测试操作".into()),
                Kind::Dmesg => dmesg_path
                    .ok_or("找不到 dmesg 命令".to_string())
                    .and_then(|path| dmesg::read(&path, &cancelled))
                    .map(ResultData::Dmesg),
                Kind::LanguageInit => Err("请选择项目初始化操作".into()),
                Kind::InstallNode | Kind::InstallPython | Kind::InstallRust => {
                    Err("请选择安装操作".into())
                }
                Kind::Vpk => Err("请选择 VPK 安装操作".into()),
                Kind::S3 => s3::list(
                    s3_connection,
                    &s3_bucket,
                    &s3_prefix,
                    s3_token.as_deref(),
                    &cancelled,
                )
                .map(|(items, token)| ResultData::S3(items, token)),
                Kind::RdpCert => rdp_cert::run(
                    &rdp_cert::Request {
                        mode: rdp_cert::Mode::Query,
                        format: "pfx",
                        path: String::new(),
                        key: String::new(),
                        password: String::new(),
                        expected_thumbprint: String::new(),
                    },
                    &cancelled,
                )
                .map(|outcome| ResultData::RdpCert(rdp_cert::Mode::Query, outcome)),
            };
            let _ = sender.send(result);
        });
        self.job = Some(Job {
            kind,
            receiver,
            stop,
            thread: Some(worker),
        });
    }

    fn apply_windows(&mut self, action: windows_tools::Action) {
        if self.job.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            let result = windows_tools::run(Some(action), &cancelled).map(ResultData::Windows);
            let _ = sender.send(result);
        });
        self.job = Some(Job {
            kind: Kind::Windows,
            receiver,
            stop,
            thread: Some(worker),
        });
    }

    fn run_rdp_cert(&mut self, request: rdp_cert::Request) {
        if self.job.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let mode = request.mode;
        let worker = thread::spawn(move || {
            let result = rdp_cert::run(&request, &cancelled)
                .map(|outcome| ResultData::RdpCert(mode, outcome));
            let _ = sender.send(result);
        });
        self.job = Some(Job {
            kind: Kind::RdpCert,
            receiver,
            stop,
            thread: Some(worker),
        });
    }

    fn run_license(&mut self, action: license::Action, value: String) {
        if self.job.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            let _ = sender.send(license::run(action, &value, &cancelled).map(ResultData::License));
        });
        self.job = Some(Job {
            kind: Kind::License,
            receiver,
            stop,
            thread: Some(worker),
        });
    }

    fn run_disk_test(&mut self, mode: disk_test::Mode) {
        if self.job.is_some() {
            return;
        }
        let request = match self.disk_test.request(mode) {
            Ok(value) => value,
            Err(error) => {
                self.disk_test.error(error);
                return;
            }
        };
        if mode == disk_test::Mode::WriteVerify
            && let Ok(mut state) = self.disk_test.progress.lock()
        {
            *state = disk_test::Progress::default();
        }
        let progress = Arc::clone(&self.disk_test.progress);
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            let _ = sender
                .send(disk_test::run(&request, &progress, &cancelled).map(ResultData::DiskTest));
        });
        self.job = Some(Job {
            kind: Kind::DiskTest,
            receiver,
            stop,
            thread: Some(worker),
        });
    }

    fn run_language_init(&mut self, request: language_init::Request) {
        if self.job.is_some() {
            return;
        }
        let backends = self.language_backends.clone();
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            let _ = sender.send(
                language_init::run(&request, &backends, &cancelled).map(ResultData::LanguageInit),
            );
        });
        self.job = Some(Job {
            kind: Kind::LanguageInit,
            receiver,
            stop,
            thread: Some(worker),
        });
    }

    fn run_install(&mut self, language: runtime_install::Language) {
        if self.job.is_some() {
            return;
        }
        let Some(backend) = self.install_backend.clone() else {
            return;
        };
        let kind = match language {
            runtime_install::Language::Node => Kind::InstallNode,
            runtime_install::Language::Python => Kind::InstallPython,
            runtime_install::Language::Rust => Kind::InstallRust,
        };
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            let _ = sender.send(
                runtime_install::run(language, &backend, &cancelled)
                    .map(|message| ResultData::Install(language, message)),
            );
        });
        self.job = Some(Job {
            kind,
            receiver,
            stop,
            thread: Some(worker),
        });
    }

    fn run_vpk(&mut self) {
        if self.job.is_some() {
            return;
        }
        let Some(path) = self.vpk_path.clone() else {
            return;
        };
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            let _ = sender.send(vpk::run(&path, &cancelled).map(ResultData::Vpk));
        });
        self.job = Some(Job {
            kind: Kind::Vpk,
            receiver,
            stop,
            thread: Some(worker),
        });
    }

    fn run_cpu_bench(&mut self, mode: cpu_bench::Mode) {
        if self.job.is_some() {
            return;
        }
        self.cpu_bench_mode = mode;
        self.cpu_bench_reports[usize::from(mode == cpu_bench::Mode::Multi)] = None;
        self.cpu_bench_progress.store(0, Ordering::Relaxed);
        let progress = Arc::clone(&self.cpu_bench_progress);
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            let _ =
                sender.send(cpu_bench::run(mode, &cancelled, &progress).map(ResultData::CpuBench));
        });
        self.job = Some(Job {
            kind: Kind::CpuBench,
            receiver,
            stop,
            thread: Some(worker),
        });
    }

    fn send_wol(&mut self, request: wol::Request) {
        if self.job.is_some() {
            return;
        }
        self.message.clear();
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            let result = if cancelled.load(Ordering::Relaxed) {
                Err("已取消 WOL 发送".into())
            } else {
                wol::send(&request).map(ResultData::Wol)
            };
            let _ = sender.send(result);
        });
        self.job = Some(Job {
            kind: Kind::Wol,
            receiver,
            stop,
            thread: Some(worker),
        });
    }

    pub fn poll(&mut self, active: bool) {
        if let Some(job) = &self.job {
            let result = match job.receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => Some(Err("工具查询意外中断".into())),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                let kind = job.kind;
                self.job = None;
                if kind.auto_refresh() {
                    self.started = Some((kind, Instant::now()));
                }
                if self.page == Some(kind) {
                    self.message.clear();
                }
                match result {
                    Ok(ResultData::Smb(report)) => self.report = Some(report),
                    Ok(ResultData::Ntp(sample)) => self.sample = Some(sample),
                    Ok(ResultData::Wol(message)) => self.wol.finish(Ok(message)),
                    Ok(ResultData::Windows(outcome)) => self.windows.finish(Ok(outcome)),
                    Ok(ResultData::License(outcome)) => self.license.finish(Ok(outcome)),
                    Ok(ResultData::DiskTest(outcome)) => self.disk_test.finish(Ok(outcome)),
                    Ok(ResultData::Dmesg(snapshot)) => self.dmesg.finish(Ok(snapshot)),
                    Ok(ResultData::CpuBench(report)) => {
                        let index = usize::from(report.mode == cpu_bench::Mode::Multi);
                        self.cpu_bench_reports[index] = Some(report);
                    }
                    Ok(ResultData::SslPort(report)) => self.ssl_port.finish(report),
                    Ok(ResultData::Docker(report)) => self.docker_report = Some(report),
                    Ok(ResultData::Traceroute(report)) => self.trace_report = Some(report),
                    Ok(ResultData::Routes(report)) => self.route_report = Some(report),
                    Ok(ResultData::LanguageInit(outcome)) => self.language_init.finish(Ok(outcome)),
                    Ok(ResultData::Install(language, outcome)) => {
                        self.install_forms[language.index()].finish(Ok(outcome))
                    }
                    Ok(ResultData::Vpk(outcome)) => self.vpk.finish(Ok(outcome)),
                    Ok(ResultData::S3(items, token)) => self.s3.finish(Ok((items, token))),
                    Ok(ResultData::RdpCert(mode, outcome)) => {
                        self.rdp_cert.finish(mode, Ok(outcome))
                    }
                    Ok(ResultData::Storage(report)) => match kind {
                        Kind::Zfs => self.zfs_report = Some(report),
                        Kind::Btrfs => self.btrfs_report = Some(report),
                        Kind::Mdadm => self.mdadm_report = Some(report),
                        _ => {}
                    },
                    Err(error) => {
                        if kind == Kind::Windows {
                            self.windows.finish(Err(error));
                        } else if kind == Kind::License {
                            self.license.finish(Err(error));
                        } else if kind == Kind::DiskTest {
                            self.disk_test.finish(Err(error));
                        } else if kind == Kind::Dmesg {
                            self.dmesg.finish(Err(error));
                        } else if kind == Kind::LanguageInit {
                            self.language_init.finish(Err(error));
                        } else if let Some(language) = kind.install_language() {
                            self.install_forms[language.index()].finish(Err(error));
                        } else if kind == Kind::Vpk {
                            self.vpk.finish(Err(error));
                        } else if kind == Kind::S3 {
                            self.s3.finish(Err(error));
                        } else if kind == Kind::RdpCert {
                            self.rdp_cert.finish(rdp_cert::Mode::Query, Err(error));
                        } else if kind == Kind::Wol {
                            self.wol.finish(Err(error));
                        } else if self.page == Some(kind) {
                            self.message = error;
                        }
                        if kind == Kind::Smb {
                            self.report = None;
                        }
                        if kind == Kind::Docker {
                            self.docker_report = None;
                        }
                        if kind == Kind::Traceroute {
                            self.trace_report = None;
                        }
                        if kind == Kind::Routes {
                            self.route_report = None;
                        }
                        if kind == Kind::Zfs {
                            self.zfs_report = None;
                        }
                        if kind == Kind::Btrfs {
                            self.btrfs_report = None;
                        }
                        if kind == Kind::Mdadm {
                            self.mdadm_report = None;
                        }
                    }
                }
            }
        }
        if active
            && self.page.is_some_and(Kind::auto_refresh)
            && self.job.is_none()
            && self.started.is_none_or(|(kind, at)| {
                self.page != Some(kind)
                    || at.elapsed()
                        >= if kind == Kind::Dmesg {
                            Duration::from_secs(1)
                        } else {
                            Duration::from_secs(5)
                        }
            })
        {
            self.refresh(self.page.unwrap());
        }
    }

    /// Consume only tool-local keys; unhandled keys retain global tab/quit actions.
    pub fn input(&mut self, key: Key, height: usize) -> bool {
        if self.page == Some(Kind::Traceroute) {
            if let Some(draft) = &mut self.trace_draft {
                match key {
                    Key::Escape => self.trace_draft = None,
                    Key::Enter => {
                        self.trace_target = draft.trim().to_owned();
                        self.trace_draft = None;
                        self.trace_report = None;
                    }
                    Key::Backspace => {
                        draft.pop();
                    }
                    Key::Char(c)
                        if (c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
                            && draft.len() < 253 =>
                    {
                        draft.push(c)
                    }
                    _ => {}
                }
                return true;
            }
            if matches!(key, Key::Char('e' | 'E')) && self.job.is_none() {
                self.trace_draft = Some(self.trace_target.clone());
                return true;
            }
            if matches!(key, Key::Char('s' | 'S')) {
                self.refresh(Kind::Traceroute);
                return true;
            }
        }
        if self.page == Some(Kind::SslPort) {
            match self.ssl_port.input(key, self.job.is_some()) {
                ssl_port::Input::Handled => return true,
                ssl_port::Input::Back => {
                    if self
                        .job
                        .as_ref()
                        .is_some_and(|job| job.kind == Kind::SslPort)
                    {
                        self.job = None;
                    }
                    self.page = None;
                    self.scroll = 0;
                    self.message.clear();
                    return true;
                }
                ssl_port::Input::Check => {
                    self.refresh(Kind::SslPort);
                    return true;
                }
                ssl_port::Input::Unhandled => {}
            }
        }
        if self.page == Some(Kind::S3) {
            return match self.s3.input(key, self.job.is_some()) {
                s3::Input::Handled => true,
                s3::Input::Unhandled => false,
                s3::Input::Back => {
                    self.s3.close();
                    self.page = None;
                    true
                }
                s3::Input::Refresh => {
                    self.refresh(Kind::S3);
                    true
                }
            };
        }
        if self.page == Some(Kind::Vpk) {
            return match self.vpk.input(key, self.job.is_some()) {
                vpk::Input::Handled => true,
                vpk::Input::Unhandled => false,
                vpk::Input::Back => {
                    self.page = None;
                    self.scroll = 0;
                    true
                }
                vpk::Input::Run => {
                    self.run_vpk();
                    true
                }
            };
        }
        if let Some(language) = self.page.and_then(Kind::install_language) {
            return match self.install_forms[language.index()].input(key, self.job.is_some()) {
                runtime_install::Input::Handled => true,
                runtime_install::Input::Unhandled => false,
                runtime_install::Input::Back => {
                    self.page = None;
                    self.scroll = 0;
                    true
                }
                runtime_install::Input::Run => {
                    self.run_install(language);
                    true
                }
            };
        }
        if self.page == Some(Kind::LanguageInit) {
            return match self
                .language_init
                .input(key, self.job.is_some(), &self.language_backends)
            {
                language_init::Input::Handled => true,
                language_init::Input::Unhandled => false,
                language_init::Input::Back => {
                    self.page = None;
                    self.scroll = 0;
                    true
                }
                language_init::Input::Run(request) => {
                    self.run_language_init(request);
                    true
                }
            };
        }
        if self.page == Some(Kind::Dmesg) {
            return match self.dmesg.input(key, height) {
                dmesg::Input::Handled => true,
                dmesg::Input::Unhandled => false,
                dmesg::Input::Back => {
                    if self.job.as_ref().is_some_and(|job| job.kind == Kind::Dmesg) {
                        self.job = None;
                    }
                    self.page = None;
                    true
                }
                dmesg::Input::Refresh => {
                    self.refresh(Kind::Dmesg);
                    true
                }
            };
        }
        if self.page == Some(Kind::DiskTest) {
            return match self.disk_test.input(key, self.job.is_some()) {
                disk_test::Input::Handled => true,
                disk_test::Input::Unhandled => false,
                disk_test::Input::Back => {
                    self.page = None;
                    self.scroll = 0;
                    true
                }
                disk_test::Input::Start(mode) => {
                    self.run_disk_test(mode);
                    true
                }
                disk_test::Input::Stop => {
                    if let Some(job) = &self.job {
                        job.stop.store(true, Ordering::Relaxed);
                    }
                    true
                }
            };
        }
        if self.page == Some(Kind::License) {
            return match self.license.input(key, self.job.is_some()) {
                license::Input::Handled => true,
                license::Input::Unhandled => false,
                license::Input::Back => {
                    self.page = None;
                    self.scroll = 0;
                    true
                }
                license::Input::Run(action, value) => {
                    self.run_license(action, value);
                    true
                }
            };
        }
        if self.page == Some(Kind::RdpCert) {
            return match self.rdp_cert.input(key, self.job.is_some()) {
                rdp_cert::Input::Handled => true,
                rdp_cert::Input::Unhandled => false,
                rdp_cert::Input::Back => {
                    self.page = None;
                    self.scroll = 0;
                    true
                }
                rdp_cert::Input::Run(request) => {
                    self.run_rdp_cert(request);
                    true
                }
            };
        }
        if self.page == Some(Kind::Windows) {
            return match self.windows.input(key, self.job.is_some()) {
                windows_tools::Input::Handled => true,
                windows_tools::Input::Unhandled => false,
                windows_tools::Input::Back => {
                    self.page = None;
                    self.scroll = 0;
                    true
                }
                windows_tools::Input::Refresh => {
                    self.refresh(Kind::Windows);
                    true
                }
                windows_tools::Input::Apply(action) => {
                    self.apply_windows(action);
                    true
                }
            };
        }
        if self.page == Some(Kind::Wol) {
            match self.wol.input(key, self.job.is_some()) {
                wol::Input::Handled => return true,
                wol::Input::Back => {
                    if self.job.as_ref().is_some_and(|job| job.kind == Kind::Wol) {
                        self.job = None;
                    }
                    self.page = None;
                    self.scroll = 0;
                    self.message.clear();
                    return true;
                }
                wol::Input::Send(request) => {
                    self.send_wol(request);
                    return true;
                }
                wol::Input::Unhandled => {
                    match key {
                        Key::PageUp => {
                            self.scroll =
                                self.scroll.saturating_sub(height.saturating_sub(8).max(1))
                        }
                        Key::PageDown => {
                            self.scroll =
                                self.scroll.saturating_add(height.saturating_sub(8).max(1))
                        }
                        Key::Home => self.scroll = 0,
                        Key::End => self.scroll = usize::MAX,
                        _ => return false,
                    }
                    return true;
                }
            }
        }
        if self.confirming {
            match key {
                Key::Char('y' | 'Y') => {
                    self.message = match self
                        .sample
                        .as_ref()
                        .ok_or_else(|| "请先查询 NTP".to_string())
                        .and_then(ntp::apply)
                    {
                        Ok(()) => "系统时间已校正".into(),
                        Err(error) => error,
                    };
                    self.confirming = false;
                    self.sample = None;
                }
                Key::Escape | Key::Enter | Key::Char('n' | 'N') => {
                    self.confirming = false;
                    self.message = "已取消设置时间".into();
                }
                Key::Char('q') | Key::Tab | Key::Function(1..=8) | Key::Char('1'..='8') => {
                    return false;
                }
                _ => {}
            }
            return true;
        }
        if let Some(draft) = &mut self.editing {
            match key {
                Key::Escape => self.editing = None,
                Key::Enter => {
                    self.server = draft.trim().to_owned();
                    self.editing = None;
                    self.refresh(Kind::Ntp);
                }
                Key::Backspace => {
                    draft.pop();
                }
                Key::Char(c) if !c.is_control() && draft.len() < 253 => draft.push(c),
                _ => {}
            }
            return true;
        }
        if let Some(page) = self.page {
            match key {
                Key::Escape => {
                    if self.job.as_ref().is_some_and(|job| job.kind == page) {
                        self.job = None;
                    }
                    self.page = None;
                    self.scroll = 0;
                    self.message.clear();
                }
                Key::Char('r' | 'R') | Key::Enter if page != Kind::CpuBench => self.refresh(page),
                Key::Char('s' | 'S') if page == Kind::CpuBench => {
                    self.run_cpu_bench(cpu_bench::Mode::Single)
                }
                Key::Char('m' | 'M') if page == Kind::CpuBench => {
                    self.run_cpu_bench(cpu_bench::Mode::Multi)
                }
                Key::Char('x' | 'X') if page == Kind::CpuBench => {
                    if let Some(job) = &self.job {
                        job.stop.store(true, Ordering::Relaxed);
                    }
                }
                Key::Char('e') if page == Kind::Ntp => {
                    if self.job.is_none() {
                        self.editing = Some(self.server.clone());
                    }
                }
                Key::Char('s') if page == Kind::Ntp => {
                    match self
                        .sample
                        .as_ref()
                        .ok_or_else(|| "请先查询 NTP".to_string())
                        .and_then(ntp::Sample::validate)
                    {
                        Ok(_) => {
                            self.confirming = true;
                            self.scroll = 0;
                        }
                        Err(error) => self.message = error,
                    }
                }
                Key::Up => self.scroll = self.scroll.saturating_sub(1),
                Key::Down => self.scroll = self.scroll.saturating_add(1),
                Key::PageUp => {
                    self.scroll = self.scroll.saturating_sub(height.saturating_sub(8).max(1))
                }
                Key::PageDown => {
                    self.scroll = self.scroll.saturating_add(height.saturating_sub(8).max(1))
                }
                Key::Home => self.scroll = 0,
                Key::End => self.scroll = usize::MAX,
                _ => return false,
            }
        } else {
            match key {
                Key::Up => self.selected = self.selected.saturating_sub(1),
                Key::Down => self.selected = (self.selected + 1).min(self.entries.len() - 1),
                Key::Enter => {
                    let kind = self.entries[self.selected].kind;
                    self.page = Some(kind);
                    self.scroll = 0;
                    self.message.clear();
                    if kind.auto_refresh()
                        || matches!(
                            kind,
                            Kind::Windows | Kind::RdpCert | Kind::Docker | Kind::Routes
                        )
                    {
                        self.refresh(kind);
                    }
                }
                _ => return false,
            }
        }
        true
    }

    pub fn footer(&self) -> &'static str {
        if self.confirming {
            return "y 确认修改系统时间 | Enter / n / Esc 取消";
        }
        if self.editing.is_some() {
            return "输入 NTP 主机名/IP[:端口] · Enter 查询 · Esc 取消";
        }
        match self.page {
            None => "↑↓选择工具 Enter打开 | Tab切换页面 q退出",
            Some(Kind::Smb | Kind::Zfs | Kind::Btrfs | Kind::Mdadm) => {
                "r刷新 ↑↓/PgUp/PgDn滚动 Esc返回工具 | q退出"
            }
            Some(Kind::Ntp) => "e编辑服务器 Enter/r查询 s设置时间 Esc返回工具 | q退出",
            Some(Kind::Wol) => self.wol.footer(),
            Some(Kind::Windows) => self.windows.footer(),
            Some(Kind::RdpCert) => self.rdp_cert.footer(),
            Some(Kind::License) => self.license.footer(),
            Some(Kind::DiskTest) => self.disk_test.footer(),
            Some(Kind::Dmesg) => self.dmesg.footer(),
            Some(Kind::LanguageInit) => self.language_init.footer(),
            Some(Kind::InstallNode) => self.install_forms[0].footer(),
            Some(Kind::InstallPython) => self.install_forms[1].footer(),
            Some(Kind::InstallRust) => self.install_forms[2].footer(),
            Some(Kind::Vpk) => self.vpk.footer(),
            Some(Kind::S3) => self.s3.footer(),
            Some(Kind::CpuBench) => "s单线程 m多线程 x取消 ↑↓/PgUp/PgDn滚动 Esc返回工具 | q退出",
            Some(Kind::SslPort) => self.ssl_port.footer(),
            Some(Kind::Docker) => "r刷新 ↑↓/PgUp/PgDn滚动 Esc返回工具 | q退出",
            Some(Kind::Routes) => "r刷新 ↑↓/PgUp/PgDn滚动 Esc返回工具 | q退出",
            Some(Kind::Traceroute) => {
                if self.trace_draft.is_some() {
                    "输入域名或 IP Enter保存 Esc取消"
                } else {
                    "e编辑目标 s/Enter追踪 r重试 ↑↓/PgUp/PgDn滚动 Esc返回工具 | q退出"
                }
            }
        }
    }

    pub fn rows(&mut self, width: usize, height: usize) -> Vec<Line> {
        if self.page == Some(Kind::SslPort) {
            let mut rows = self.ssl_port.rows(
                width,
                self.job
                    .as_ref()
                    .is_some_and(|job| job.kind == Kind::SslPort),
            );
            if !self.message.is_empty() {
                wrapped_rows(&self.message, width, Style::Warning, &mut rows);
            }
            self.scroll = self.scroll.min(rows.len().saturating_sub(height));
            return rows.into_iter().skip(self.scroll).take(height).collect();
        }
        if self.page == Some(Kind::S3) {
            return self.s3.rows(width, height, self.job.is_some());
        }
        if self.page == Some(Kind::Vpk)
            && let Some(path) = &self.vpk_path
        {
            return self.vpk.rows(width, height, self.job.is_some(), path);
        }
        if let Some(language) = self.page.and_then(Kind::install_language)
            && let Some(backend) = &self.install_backend
        {
            return self.install_forms[language.index()].rows(
                width,
                height,
                self.job.is_some(),
                backend,
            );
        }
        if self.page == Some(Kind::LanguageInit) {
            return self.language_init.rows(
                width,
                height,
                self.job.is_some(),
                &self.language_backends,
            );
        }
        if self.page == Some(Kind::Dmesg) {
            return self.dmesg.rows(width, height, self.job.is_some());
        }
        if self.page == Some(Kind::DiskTest) {
            return self.disk_test.rows(width, height, self.job.is_some());
        }
        if self.page == Some(Kind::License) {
            return self.license.rows(width, height, self.job.is_some());
        }
        if self.page == Some(Kind::Windows) {
            return self.windows.rows(width, height, self.job.is_some());
        }
        if self.page == Some(Kind::RdpCert) {
            let mut rows = self.rdp_cert.rows(width, height);
            if self
                .job
                .as_ref()
                .is_some_and(|job| job.kind == Kind::RdpCert)
            {
                rows.push(line("正在处理证书…", Style::Accent));
            }
            return rows.into_iter().take(height).collect();
        }
        let mut rows = Vec::new();
        if self.confirming {
            rows.push(line("确认校正系统时间", Style::Warning));
            if let Some(sample) = &self.sample {
                rows.push(line(
                    format!("服务器：{} ({})", sample.server, sample.peer),
                    Style::Normal,
                ));
                rows.push(line(
                    format!("当前：{}", ntp::display_time(SystemTime::now())),
                    Style::Normal,
                ));
                rows.push(line(
                    format!(
                        "目标：{}",
                        sample.target().map(ntp::display_time).unwrap_or_else(|e| e)
                    ),
                    Style::Accent,
                ));
                rows.push(line(
                    format!("调整：{:+.3} ms", sample.offset_ns as f64 / 1e6),
                    Style::Warning,
                ));
            }
            rows.push(line("按 y 执行；Enter / n / Esc 取消", Style::Warning));
        } else {
            match self.page {
                None => {
                    rows.push(line("可用工具", Style::Header));
                    let name_width = self
                        .entries
                        .iter()
                        .map(|entry| entry.title.width())
                        .max()
                        .unwrap_or(0);
                    for (index, entry) in self.entries.iter().enumerate() {
                        rows.push(line(
                            format!(
                                "{} {}  {}",
                                if index == self.selected { "›" } else { " " },
                                fit(entry.title, name_width),
                                entry.description
                            ),
                            if index == self.selected {
                                Style::Selected
                            } else {
                                Style::Normal
                            },
                        ));
                    }
                }
                Some(Kind::Smb) => {
                    rows.push(line(
                        self.backend.as_ref().map(|b| b.label()).unwrap_or("SMB"),
                        Style::Header,
                    ));
                    if let Some(report) = &self.report {
                        for table in &report.tables {
                            table_rows(table, width, &mut rows);
                        }
                        rows.extend(report.raw.iter().map(|text| line(text, Style::Normal)));
                        rows.extend(report.notes.iter().map(|text| line(text, Style::Warning)));
                    }
                }
                Some(Kind::Docker) => {
                    rows.push(line("Docker 容器", Style::Header));
                    if let Some(report) = &self.docker_report {
                        if report.containers.is_empty() {
                            rows.push(line("没有容器", Style::Normal));
                        }
                        for container in &report.containers {
                            rows.push(line(
                                format!("{}  [{}]", container.name, container.state),
                                Style::Header,
                            ));
                            for detail in [
                                format!(
                                    "Compose 项目：{}",
                                    container.project.as_deref().unwrap_or("—")
                                ),
                                format!(
                                    "网络：{}",
                                    if container.networks.is_empty() {
                                        "—".to_owned()
                                    } else {
                                        container.networks.join(", ")
                                    }
                                ),
                                format!(
                                    "Volumes：{}",
                                    if container.volumes.is_empty() {
                                        "—".to_owned()
                                    } else {
                                        container.volumes.join(", ")
                                    }
                                ),
                                format!(
                                    "CPU：{}  内存：{}",
                                    container.cpu.as_deref().unwrap_or("—"),
                                    container.memory.as_deref().unwrap_or("—")
                                ),
                            ] {
                                wrapped_rows(&detail, width, Style::Normal, &mut rows);
                            }
                            rows.push(line("", Style::Normal));
                        }
                        if let Some(note) = &report.note {
                            wrapped_rows(note, width, Style::Warning, &mut rows);
                        }
                    }
                }
                Some(Kind::Routes) => {
                    rows.push(line("本机路由表", Style::Header));
                    if let Some(report) = &self.route_report {
                        route_rows(report, width, &mut rows);
                    }
                }
                Some(Kind::Traceroute) => {
                    rows.push(line("Traceroute 路径追踪", Style::Header));
                    rows.push(line(
                        format!(
                            "目标：{}{}",
                            self.trace_draft.as_ref().unwrap_or(&self.trace_target),
                            if self.trace_draft.is_some() {
                                "▏"
                            } else {
                                ""
                            }
                        ),
                        Style::Normal,
                    ));
                    if let Some(report) = &self.trace_report {
                        for text in report.output.lines() {
                            wrapped_rows(text, width, Style::Normal, &mut rows);
                        }
                        rows.push(line("公网 IP 估计位置（ipwho.is）", Style::Header));
                        for text in &report.locations {
                            wrapped_rows(text, width, Style::Normal, &mut rows);
                        }
                    }
                }
                Some(Kind::CpuBench) => {
                    rows.push(line("CPU 跑分", Style::Header));
                    rows.push(line(
                        "各项目运行约 300 ms；允许使用可用的 SIMD 加速。",
                        Style::Muted,
                    ));
                    if self
                        .job
                        .as_ref()
                        .is_some_and(|job| job.kind == Kind::CpuBench)
                    {
                        let index = self.cpu_bench_progress.load(Ordering::Relaxed);
                        if let Some(name) = cpu_bench::NAMES.get(index) {
                            rows.push(line(
                                format!("正在测试 {}：{name}", self.cpu_bench_mode.label()),
                                Style::Accent,
                            ));
                        }
                    } else if self.cpu_bench_reports.iter().all(Option::is_none) {
                        rows.push(line("按 s 运行单线程，按 m 运行多线程", Style::Normal));
                    }
                    for report in self.cpu_bench_reports.iter().flatten() {
                        rows.push(line(
                            format!("{} · {} 线程", report.mode.label(), report.workers),
                            Style::Header,
                        ));
                        for score in &report.scores {
                            rows.push(line(
                                format!("{:<10} {:>10.2} {}", score.name, score.rate, score.unit),
                                Style::Normal,
                            ));
                        }
                    }
                }
                Some(Kind::Zfs | Kind::Btrfs | Kind::Mdadm) => {
                    rows.push(line(
                        if self.page == Some(Kind::Zfs) {
                            "ZFS 存储"
                        } else if self.page == Some(Kind::Btrfs) {
                            "Btrfs 存储"
                        } else {
                            "MD RAID（mdadm）"
                        },
                        Style::Header,
                    ));
                    let report = if self.page == Some(Kind::Zfs) {
                        &self.zfs_report
                    } else if self.page == Some(Kind::Btrfs) {
                        &self.btrfs_report
                    } else {
                        &self.mdadm_report
                    };
                    if let Some(report) = report {
                        for row in &report.rows {
                            let style = match row.tone {
                                storage::Tone::Heading => Style::Header,
                                storage::Tone::Normal => Style::Normal,
                                storage::Tone::Warning => Style::Warning,
                            };
                            // Long paths and diagnostics remain accessible on narrow terminals.
                            wrapped_rows(&row.text, width, style, &mut rows);
                        }
                    }
                }
                Some(Kind::Wol) => rows.extend(self.wol.rows(width)),
                Some(Kind::Windows) => unreachable!("Windows rows rendered above"),
                Some(Kind::RdpCert) => unreachable!("RDP certificate rows rendered above"),
                Some(Kind::License) => unreachable!("License rows rendered above"),
                Some(Kind::DiskTest) => unreachable!("Disk test rows rendered above"),
                Some(Kind::Dmesg) => unreachable!("Dmesg rows rendered above"),
                Some(Kind::LanguageInit) => unreachable!("Language init rows rendered above"),
                Some(Kind::InstallNode | Kind::InstallPython | Kind::InstallRust) => {
                    unreachable!("Install rows rendered above")
                }
                Some(Kind::Vpk) => unreachable!("VPK rows rendered above"),
                Some(Kind::S3) => unreachable!("S3 rows rendered above"),
                Some(Kind::SslPort) => unreachable!("SSL/TLS rows rendered above"),
                Some(Kind::Ntp) => {
                    rows.push(line("NTP 时间校对", Style::Header));
                    rows.push(line(
                        format!(
                            "服务器  {}{}",
                            self.editing.as_ref().unwrap_or(&self.server),
                            if self.editing.is_some() { "▏" } else { "" }
                        ),
                        if self.editing.is_some() {
                            Style::Selected
                        } else {
                            Style::Normal
                        },
                    ));
                    rows.push(line(
                        format!("本机时间  {}", ntp::display_time(SystemTime::now())),
                        Style::Normal,
                    ));
                    if let Some(sample) = &self.sample {
                        rows.push(line(
                            format!(
                                "服务器时间  {}",
                                sample.target().map(ntp::display_time).unwrap_or_else(|e| e)
                            ),
                            Style::Accent,
                        ));
                        rows.push(line(
                            format!(
                                "偏差  {:+.3} ms   往返延迟  {:.3} ms",
                                sample.offset_ns as f64 / 1e6,
                                sample.delay_ns as f64 / 1e6
                            ),
                            Style::Normal,
                        ));
                        rows.push(line(
                            format!("响应地址  {}   Stratum {}", sample.peer, sample.stratum),
                            Style::Muted,
                        ));
                        rows.push(line(
                            format!("结果有效期  {} / 30 秒", sample.age().as_secs()),
                            Style::Muted,
                        ));
                    }
                    rows.push(line(
                        "查询不会自动修改系统时间；s 预览并确认校时",
                        Style::Muted,
                    ));
                }
            }
            if let Some(job) = &self.job {
                rows.push(line(
                    if job.kind == Kind::Wol {
                        "正在发送 WOL…"
                    } else {
                        "正在查询…"
                    },
                    Style::Accent,
                ));
            }
            if !self.message.is_empty() {
                wrapped_rows(&self.message, width, Style::Warning, &mut rows);
            }
        }
        if self.page.is_none() && height > 0 {
            let selected_row = 1 + self.selected;
            if selected_row < self.scroll {
                self.scroll = selected_row;
            }
            if selected_row >= self.scroll.saturating_add(height) {
                self.scroll = selected_row + 1 - height;
            }
        }
        self.scroll = self.scroll.min(rows.len().saturating_sub(height));
        rows.into_iter().skip(self.scroll).take(height).collect()
    }
}

fn line(text: impl Into<String>, style: Style) -> Line {
    Line {
        text: text.into(),
        style,
    }
}

fn wrapped_rows(text: &str, width: usize, style: Style, rows: &mut Vec<Line>) {
    use unicode_width::UnicodeWidthChar;
    let width = width.max(1);
    let mut part = String::new();
    let mut used = 0;
    for c in text.chars() {
        if c == '\n' {
            rows.push(line(std::mem::take(&mut part), style));
            used = 0;
            continue;
        }
        if c.is_control() && c != '\t' {
            continue;
        }
        let c = if c == '\t' { ' ' } else { c };
        let cells = c.width().unwrap_or(0);
        if used + cells > width && !part.is_empty() {
            rows.push(line(std::mem::take(&mut part), style));
            used = 0;
        }
        part.push(c);
        used += cells;
    }
    rows.push(line(part, style));
}

fn route_rows(report: &str, width: usize, rows: &mut Vec<Line>) {
    let mut family = "";
    let mut routes = Vec::new();
    let mut notes = Vec::new();
    for raw in report.lines() {
        let text = raw.trim();
        let section = match text {
            "IPv4" | "Internet:" | "IPv4 Route Table" => Some("IPv4"),
            "IPv6" | "Internet6:" | "IPv6 Route Table" => Some("IPv6"),
            _ if text.starts_with("IPv4 ") => Some("IPv4"),
            _ if text.starts_with("IPv6 ") => Some("IPv6"),
            _ => None,
        };
        if let Some(section) = section {
            if !routes.is_empty() {
                route_table(family, &routes, width, rows);
                routes.clear();
            }
            family = section;
            continue;
        }
        if text.is_empty() {
            continue;
        }
        if let Some(route) = parse_route_line(text, family) {
            routes.push(route);
        } else {
            notes.push(text.to_owned());
        }
    }
    if !routes.is_empty() {
        route_table(family, &routes, width, rows);
    }
    for note in notes {
        wrapped_rows(&note, width, Style::Muted, rows);
    }
}

fn parse_route_line(text: &str, family: &str) -> Option<Vec<String>> {
    let parts: Vec<_> = text.split_whitespace().collect();
    if family == "IPv6"
        && parts.len() >= 4
        && parts[0].parse::<u32>().is_ok()
        && parts[1].parse::<u32>().is_ok()
    {
        return Some(vec![
            parts[2].into(),
            parts[3].into(),
            parts[0].into(),
            format!("跃点 {}", parts[1]),
        ]);
    }
    if (family == "IPv4" || family == "IPv6")
        && !text.contains("Route Table")
        && (parts[0] == "default"
            || parts[0].parse::<std::net::IpAddr>().is_ok()
            || parts[0].contains('/'))
    {
        if parts.len() == 5
            && parts[0].parse::<std::net::Ipv4Addr>().is_ok()
            && parts[1].parse::<std::net::Ipv4Addr>().is_ok()
            && parts[4].parse::<u32>().is_ok()
        {
            return Some(vec![
                format!("{} / {}", parts[0], parts[1]),
                parts[2].into(),
                parts[3].into(),
                parts[4].into(),
            ]);
        }
        if parts.len() >= 4
            && parts[2].starts_with('U')
            && !parts.contains(&"dev")
            && !parts.contains(&"via")
        {
            return Some(vec![
                parts[0].into(),
                parts[1].into(),
                parts[3].into(),
                parts[2..].join(" "),
            ]);
        }
        let destination = *parts.first()?;
        let mut gateway = "—";
        let mut interface = "—";
        let mut details = Vec::new();
        let mut index = 1;
        while index < parts.len() {
            match parts[index] {
                "via" if index + 1 < parts.len() => {
                    gateway = parts[index + 1];
                    index += 2;
                }
                "dev" if index + 1 < parts.len() => {
                    interface = parts[index + 1];
                    index += 2;
                }
                value => {
                    details.push(value);
                    index += 1;
                }
            }
        }
        return Some(vec![
            destination.into(),
            gateway.into(),
            interface.into(),
            details.join(" "),
        ]);
    }
    None
}

fn route_table(family: &str, routes: &[Vec<String>], width: usize, rows: &mut Vec<Line>) {
    let table = smb::Table {
        title: match family {
            "IPv4" => "IPv4",
            "IPv6" => "IPv6",
            _ => "路由",
        },
        headers: vec!["目标", "网关", "接口", "属性 / 跃点"],
        rows: routes.to_vec(),
    };
    table_rows(&table, width, rows);
}

fn table_rows(table: &smb::Table, width: usize, rows: &mut Vec<Line>) {
    rows.push(line(
        format!("{} · {}", table.title, table.rows.len()),
        Style::Purple,
    ));
    if table.rows.is_empty() {
        rows.push(line("无", Style::Muted));
        return;
    }
    let mut widths: Vec<_> = table
        .headers
        .iter()
        .enumerate()
        .map(|(index, name)| {
            table
                .rows
                .iter()
                .filter_map(|row| row.get(index))
                .map(|v| v.width())
                .max()
                .unwrap_or(0)
                .max(name.width())
                .min(48)
        })
        .collect();
    let gaps = widths.len().saturating_sub(1) * 2;
    while widths.iter().sum::<usize>() + gaps > width {
        let Some((index, _)) = widths
            .iter()
            .enumerate()
            .filter(|(_, w)| **w > 4)
            .max_by_key(|(_, w)| **w)
        else {
            break;
        };
        widths[index] -= 1;
    }
    rows.push(line(
        table
            .headers
            .iter()
            .zip(&widths)
            .map(|(v, w)| fit(v, *w))
            .collect::<Vec<_>>()
            .join("  "),
        Style::Header,
    ));
    rows.extend(table.rows.iter().map(|row| {
        line(
            row.iter()
                .zip(&widths)
                .map(|(v, w)| fit(v, *w))
                .collect::<Vec<_>>()
                .join("  "),
            Style::Normal,
        )
    }));
    rows.push(line("", Style::Normal));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn route_table_formats_platform_records_and_keeps_unrecognized_lines() {
        let mut rows = Vec::new();
        route_rows(
            "IPv4\ndefault via 192.0.2.1 dev eth0 metric 100\nIPv6\n12 331 ::/0 fe80::1\nnotice from system",
            80,
            &mut rows,
        );
        assert!(
            rows.iter()
                .any(|row| row.text.contains("目标") && matches!(row.style, Style::Header))
        );
        assert!(rows.iter().any(|row| row.text.contains("eth0")));
        assert!(rows.iter().any(|row| row.text.contains("::/0")));
        assert!(
            rows.iter()
                .any(|row| row.text.contains("notice from system"))
        );
        assert_eq!(
            parse_route_line("0.0.0.0 0.0.0.0 192.0.2.1 192.0.2.2 25", "IPv4").unwrap()[0],
            "0.0.0.0 / 0.0.0.0"
        );
        assert_eq!(
            parse_route_line("default 192.0.2.1 UGSc en0", "IPv4").unwrap()[2],
            "en0"
        );
    }
    #[test]
    fn windows_tools_never_poll_or_apply_automatically() {
        let mut tools = Tools::with_backends(None, None, None, None);
        tools.page = Some(Kind::Windows);
        tools.started = Some((Kind::Windows, Instant::now() - Duration::from_secs(60)));
        tools.poll(true);
        assert!(tools.job.is_none());
        tools.input(Key::Char('y'), 20);
        tools.input(Key::Enter, 20);
        assert!(tools.job.is_none());
        assert!(
            tools
                .rows(60, 20)
                .iter()
                .any(|r| r.text.contains("请先按 r"))
        );
    }
    #[test]
    fn wol_form_dispatches_one_loopback_send_and_displays_result() {
        let receiver = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut tools = Tools::with_backends(None, None, None, None);
        tools.selected = tools
            .entries
            .iter()
            .position(|e| e.kind == Kind::Wol)
            .unwrap();
        tools.input(Key::Enter, 30);
        for value in [
            "02:11:22:33:44:55".into(),
            "127.0.0.1".into(),
            receiver.local_addr().unwrap().port().to_string(),
        ] {
            tools.input(Key::Enter, 30);
            for _ in 0..64 {
                tools.input(Key::Backspace, 30);
            }
            for c in value.chars() {
                tools.input(Key::Char(c), 30);
            }
            tools.input(Key::Enter, 30);
            tools.input(Key::Down, 30);
        }
        tools.input(Key::Char('s'), 30);
        let mut data = [0u8; 256];
        let len = receiver.recv(&mut data).unwrap();
        assert_eq!(len, 102);
        assert_eq!(&data[..6], &[255; 6]);
        let deadline = Instant::now() + Duration::from_secs(2);
        while tools.job.is_some() && Instant::now() < deadline {
            tools.poll(true);
            thread::yield_now();
        }
        assert!(tools.job.is_none());
        let text = tools
            .rows(100, 30)
            .iter()
            .map(|r| r.text.as_str())
            .collect::<String>();
        assert!(text.contains("已发送 102 字节"));
        for _ in 0..3 {
            tools.poll(true);
        }
        receiver.set_nonblocking(true).unwrap();
        assert_eq!(
            receiver.recv(&mut data).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    #[test]
    fn storage_tools_are_optional_independent_and_fit_small_terminals() {
        let fake = || std::path::PathBuf::from("unused-fixture-path");
        let mut tools = Tools::with_backends(
            None,
            Some(storage::Backend::Zfs {
                zpool: fake(),
                zfs: fake(),
            }),
            Some(storage::Backend::Btrfs(fake())),
            Some(storage::Backend::Mdadm(fake())),
        );
        assert_eq!(tools.entries.len(), 5);
        tools.selected = tools
            .entries
            .iter()
            .position(|e| e.kind == Kind::Mdadm)
            .unwrap();
        let menu = tools.rows(40, 3);
        assert!(menu.iter().any(|l| l.text.starts_with("› MD RAID")));
        assert!(tools.job.is_none());
        tools.page = Some(Kind::Mdadm);
        tools.mdadm_report = Some(storage::Report {
            rows: vec![storage::Row {
                text: "降级成员 /dev/disk/by-id/long-name\n重建 12%".into(),
                tone: storage::Tone::Warning,
            }],
        });
        let rows = tools.rows(12, 20);
        assert!(rows.iter().any(|r| r.text.contains("重建 12%")));
        assert!(rows.iter().skip(1).all(|r| r.text.width() <= 12));
        tools.page = Some(Kind::Zfs);
        assert!(!tools.rows(40, 20).iter().any(|r| r.text.contains("降级")));
        assert!(!tools.input(Key::Char('s'), 20));
        assert!(!tools.confirming);
    }
    #[test]
    fn unavailable_optional_backend_is_not_listed_or_started() {
        let mut tools = Tools::with_backends(None, None, None, None);
        assert_eq!(tools.entries.len(), 2);
        assert!(tools.entries.iter().all(|e| e.kind != Kind::Smb));
        tools.poll(true);
        assert!(tools.job.is_none());
        assert!(tools.message.is_empty());
    }
    #[test]
    fn opening_wol_and_polling_never_send_or_auto_refresh() {
        let mut tools = Tools::with_backends(None, None, None, None);
        tools.selected = tools
            .entries
            .iter()
            .position(|e| e.kind == Kind::Wol)
            .unwrap();
        tools.input(Key::Enter, 30);
        for _ in 0..3 {
            tools.poll(true);
        }
        tools.input(Key::Char('r'), 30);
        assert!(tools.job.is_none());
        tools.input(Key::Enter, 30);
        for c in "02:11:22:33:44:55".chars() {
            tools.input(Key::Char(c), 30);
        }
        tools.input(Key::Enter, 30);
        tools.started = Some((Kind::Wol, Instant::now() - Duration::from_secs(60)));
        tools.poll(true);
        tools.refresh(Kind::Wol);
        assert!(tools.job.is_none());
        assert!(
            tools
                .rows(80, 20)
                .iter()
                .any(|r| r.text.contains("02:11:22:33:44:55"))
        );
        tools.input(Key::Escape, 30);
        assert!(tools.page.is_none());
    }
    #[test]
    fn ntp_requires_a_query_and_enter_cancels_confirmation() {
        let mut tools = Tools::new();
        tools.selected = tools
            .entries
            .iter()
            .position(|e| e.kind == Kind::Ntp)
            .unwrap();
        assert!(tools.input(Key::Enter, 30));
        assert!(tools.job.is_none());
        tools.input(Key::Char('s'), 30);
        assert!(!tools.confirming);
        assert!(tools.message.contains("先查询"));
        tools.confirming = true;
        tools.input(Key::Enter, 30);
        assert!(!tools.confirming);
        assert!(tools.message.contains("取消"));
        tools.input(Key::Char('e'), 30);
        tools.input(Key::Char('q'), 30);
        assert!(tools.editing.as_ref().unwrap().ends_with('q'));
        tools.input(Key::Escape, 30);
        assert_eq!(tools.server, "pool.ntp.org");
    }
}
