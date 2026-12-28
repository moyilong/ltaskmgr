mod collector;
#[cfg(any(target_os = "linux", test))]
mod gpu_dbus;
#[cfg(any(target_os = "linux", test))]
mod gpu_sysfs;
mod gpu_temperature;
mod hardware;
mod hardware_info;
#[cfg(any(target_os = "linux", test))]
mod linux_disks;
mod model;
mod oui;
mod smart;
mod terminal;
mod ui;

use collector::{Command, Event};
use std::{
    io::{self, IsTerminal},
    time::Duration,
};

fn run() -> Result<(), String> {
    let mut interval = Duration::from_secs(1);
    let mut snapshot_only = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!(
                    "LTaskMgr — Rust 控制台任务管理器\n\n用法: ltaskmgr [--interval 500|1000|2000|5000] [--snapshot]\n\nTab / 1–6 切换进程、系统资源、传感器、网卡、硬盘和 CPU 信息页面，? 查看快捷键，q 退出。\n--snapshot 采样后输出系统资源与硬件信息报告，适合非交互终端。"
                );
                return Ok(());
            }
            "--version" | "-V" => {
                println!("ltaskmgr {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--snapshot" => snapshot_only = true,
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
            .chain(app.cpu_info(110))
        {
            println!("{}", ui::fit(&row.text, 110).trim_end());
        }
        return Ok(());
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(
            "交互模式需要终端。请在终端内运行，或使用 --snapshot 输出一次资源快照。".into(),
        );
    }
    let mut terminal = terminal::Terminal::enter().map_err(|e| format!("无法初始化终端: {e}"))?;
    let (commands, events) = collector::start_worker(interval);
    let mut app = ui::App::new(interval);
    let mut previous_frame = Vec::new();
    loop {
        for event in events.try_iter() {
            match event {
                Event::Sample(snapshot) => app.update(*snapshot),
                Event::Message(message) => app.message = message,
                Event::Failed(error) => return Err(format!("系统采样失败: {error}")),
            }
        }
        let (columns, height) = terminal.size();
        let width = columns.saturating_sub(1).clamp(1, 500);
        let height = height.clamp(1, 200);
        ui::paint(
            &app.render(width, height),
            width,
            height,
            &mut previous_frame,
        )
        .map_err(|e| e.to_string())?;
        if let Some(key) = terminal
            .poll(Duration::from_millis(100))
            .map_err(|e| e.to_string())?
        {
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
