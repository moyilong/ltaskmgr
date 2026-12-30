mod splash;
mod terminal;
mod tools;
mod ui;

use collector::{Command, Event};
use ltaskmgr_monitor::{collector, model, smart};
use std::{
    io::{self, IsTerminal, Write},
    time::Duration,
};

fn run() -> Result<(), String> {
    let initial_args: Vec<String> = std::env::args().skip(1).collect();
    if initial_args.first().is_some_and(|arg| arg == "s3-cp") {
        if initial_args.len() == 2 && matches!(initial_args[1].as_str(), "--help" | "-h") {
            println!(
                "用法: ltaskmgr s3-cp <源> <目标> [--recursive] [--region 区域] [--profile 名称] [--endpoint-url URL]\n源或目标须为 s3://存储桶/对象；使用标准 AWS 凭据配置，无需 AWS CLI。\n示例: ltaskmgr s3-cp ./file s3://my-bucket/file"
            );
            return Ok(());
        }
        if initial_args.len() < 3 {
            return Err("s3-cp 需要源和目标；使用 s3-cp --help 查看用法".into());
        }
        return tools::s3_copy(&initial_args[1..]);
    }
    let mut interval = Duration::from_secs(1);
    let mut snapshot_only = false;
    let mut jsonl = false;
    let mut count = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!(
                    "S3 复制: ltaskmgr s3-cp <源> <目标> [--recursive] [--region 区域] [--profile 名称] [--endpoint-url URL]\nS3 浏览器: 工具页中的 S3 文件浏览器。\n"
                );
                println!(
                    "LTaskMgr — Rust 控制台任务管理器\n\n用法: ltaskmgr [--interval 500|1000|2000|5000] [--snapshot | --jsonl [--count N]]\n\nTab / 1–8 / F1–F8 切换进程、系统资源、传感器、网卡、硬盘、系统信息、总线和工具页面，? 查看快捷键，q 退出。\n工具：本机 SMB、ZFS、Btrfs、MD RAID（缺少依赖时隐藏），以及 NTP 查询与确认校时、WOL 网络唤醒、磁盘循环写入测试、空项目初始化和独立的 Node.js/Python/Rust 环境安装工具、Velopack VPK 安装工具。Linux/macOS 提供动态 Kernel dmesg 日志。Windows 系统工具提供 WSL2、远程桌面和逐项或批量确认的可选应用卸载；WSL/RDP 权限不足时按需弹出 UAC helper。远程桌面证书工具支持预览并设置 PFX 或 PEM 证书，设置需管理员权限。Windows 许可工具通过 slmgr.vbs 查看许可、设置 KMS 主机和产品密钥并激活。\n--snapshot 采样后输出系统资源与硬件信息报告，适合非交互终端。\n--jsonl 持续输出 JSON Lines，每次采集一行；--count N 输出 N 次后退出。"
                );
                return Ok(());
            }
            "--version" | "-V" => {
                println!("ltaskmgr {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--snapshot" => snapshot_only = true,
            "--jsonl" => jsonl = true,
            "--count" => {
                let value = args
                    .next()
                    .ok_or("--count 缺少次数")?
                    .parse::<u64>()
                    .map_err(|_| "无效采集次数")?;
                if value == 0 {
                    return Err("采集次数必须大于 0".into());
                }
                count = Some(value);
            }
            "--interval" => {
                let value = args
                    .next()
                    .ok_or("--interval 缺少毫秒数")?
                    .parse::<u64>()
                    .map_err(|_| "无效刷新间隔")?;
                if ![500, 1000, 2000, 5000].contains(&value) {
                    return Err("刷新间隔必须为 500、1000、2000 或 5000 毫秒".into());
                }
                interval = Duration::from_millis(value);
            }
            _ => return Err(format!("未知参数: {arg}，使用 --help 查看帮助")),
        }
    }
    if count.is_some() && !jsonl {
        return Err("--count 只能与 --jsonl 一起使用".into());
    }
    if jsonl && snapshot_only {
        return Err(
            "--jsonl 与 --snapshot 不能同时使用；单次 JSON 请使用 --jsonl --count 1".into(),
        );
    }
    if jsonl {
        let mut monitor = ltaskmgr_monitor::Monitor::new(interval)?;
        let mut stdout = io::stdout().lock();
        let mut remaining = count;
        loop {
            let json = monitor.sample_json();
            if let Err(error) = writeln!(stdout, "{json}").and_then(|()| stdout.flush()) {
                if error.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(format!("无法写入 JSONL: {error}"));
            }
            if let Some(n) = &mut remaining {
                *n -= 1;
                if *n == 0 {
                    break;
                }
            }
        }
        return Ok(());
    }
    if snapshot_only {
        let mut collector = collector::Collector::new()?;
        std::thread::sleep(interval);
        collector.wait_for_smart(Duration::from_secs(10));
        let mut app = ui::App::new(interval);
        app.update(collector.sample());
        println!(
            "LTaskMgr {} | {} | 系统资源快照",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS
        );
        for row in app
            .resources(110)
            .0
            .into_iter()
            .chain(app.sensors(110))
            .chain(app.networks(110))
            .chain(app.disks(110).0)
            .chain(app.system_info(110))
            .chain(app.buses(110))
        {
            println!("{}", ui::fit(&row.text, 110).trim_end());
        }
        return Ok(());
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(
            "交互模式需要终端。请在终端内运行，或使用 --snapshot / --jsonl 输出采集信息。".into(),
        );
    }
    let mut terminal = terminal::Terminal::enter().map_err(|e| format!("无法初始化终端: {e}"))?;
    let mut app = ui::App::new(interval);
    let mut previous_frame = Vec::new();
    let (columns, height) = terminal.size();
    let width = columns.saturating_sub(1).clamp(1, 500);
    let height = height.clamp(1, 200);
    ui::paint(
        &splash::render(width, height),
        width,
        height,
        &mut previous_frame,
    )
    .map_err(|e| e.to_string())?;
    let (commands, events) = collector::start_worker(interval);
    loop {
        for event in events.try_iter() {
            match event {
                Event::Sample(snapshot) => app.update(*snapshot),
                Event::Message(message) => app.message = message,
                Event::Failed(error) => return Err(format!("系统采样失败: {error}")),
            }
        }
        app.poll_tools();
        let (columns, height) = terminal.size();
        let width = columns.saturating_sub(1).clamp(1, 500);
        let height = height.clamp(1, 200);
        let frame = if app.snapshot.is_none() {
            splash::render(width, height)
        } else {
            app.render(width, height)
        };
        ui::paint(&frame, width, height, &mut previous_frame).map_err(|e| e.to_string())?;
        if let Some(key) = terminal
            .poll(Duration::from_millis(100))
            .map_err(|e| e.to_string())?
        {
            if app.snapshot.is_none() {
                if matches!(key, terminal::Key::Quit | terminal::Key::Char('q')) {
                    break;
                }
                continue;
            }
            match app.input(key, width, height) {
                ui::Effect::Quit => break,
                ui::Effect::Worker(command) => {
                    commands.send(command).map_err(|_| "采样线程已退出")?
                }
                ui::Effect::None => {}
            }
        }
    }
    let _ = commands.send(Command::Stop);
    Ok(())
}

fn main() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        terminal::panic_cleanup();
        previous(info);
    }));
    if let Err(error) = run() {
        eprintln!("ltaskmgr: {error}");
        std::process::exit(1);
    }
}
