mod splash;
mod terminal;
mod tools;
mod ui;

use clap::{Args, Parser, Subcommand, error::ErrorKind};
use collector::{Command, Event};
use ltaskmgr_monitor::{collector, model, smart};
use std::{
    io::{self, IsTerminal, Write},
    time::Duration,
};

#[derive(Parser)]
#[command(
    name = "ltaskmgr",
    version,
    args_conflicts_with_subcommands = true,
    about = "Rust 控制台任务与系统资源管理器",
    after_help = "交互模式：Tab / 1–8 / F1–F8 切换页面，? 查看快捷键，q 退出。\n工具页可选择 CPU 跑分，按 s 运行单线程、m 运行多线程、x 取消；检测到 OpenSSL 时可检查 SSL/TLS 端口证书、OCSP 与 Early Data；检测到 Docker CLI 时可查看容器资源。S3 浏览器打开后提示输入 EP、AK、SK 和区域；SK 会遮盖。\n复制示例：ltaskmgr s3-cp ./file s3://my-bucket/file\n单次 JSON：ltaskmgr --jsonl --count 1"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
    #[arg(long, default_value_t = 1000, value_parser = parse_interval, help = "刷新间隔（毫秒）：500、1000、2000 或 5000")]
    interval: u64,
    #[arg(long, conflicts_with = "jsonl", help = "输出一次资源与硬件文本快照")]
    snapshot: bool,
    #[arg(long, help = "逐行输出 JSON 采样")]
    jsonl: bool,
    #[arg(long, requires = "jsonl", value_parser = clap::value_parser!(std::num::NonZeroU64), help = "JSONL 输出次数")]
    count: Option<std::num::NonZeroU64>,
}

#[derive(Subcommand)]
enum Commands {
    #[command(
        name = "s3-cp",
        about = "复制本地文件或 S3 对象",
        after_help = "源或目标须为 s3://存储桶/对象。使用标准 AWS 凭据配置，无需 AWS CLI。\n示例：ltaskmgr s3-cp ./file s3://my-bucket/file"
    )]
    S3Cp(S3CpArgs),
}

#[derive(Args)]
struct S3CpArgs {
    #[arg(help = "源文件或 S3 地址")]
    source: String,
    #[arg(help = "目标文件或 S3 地址")]
    target: String,
    #[arg(long, help = "递归复制目录或 S3 前缀")]
    recursive: bool,
    #[arg(long, help = "S3 签名区域")]
    region: Option<String>,
    #[arg(long, help = "AWS 凭据配置名称")]
    profile: Option<String>,
    #[arg(long, help = "自定义 S3 端点 URL")]
    endpoint_url: Option<String>,
}

fn parse_interval(value: &str) -> Result<u64, String> {
    let interval = value.parse::<u64>().map_err(|_| "无效刷新间隔")?;
    if [500, 1000, 2000, 5000].contains(&interval) {
        Ok(interval)
    } else {
        Err("刷新间隔必须为 500、1000、2000 或 5000 毫秒".into())
    }
}

fn run() -> Result<(), String> {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            print!("{error}");
            return Ok(());
        }
        Err(error) => return Err(error.to_string()),
    };
    if let Some(Commands::S3Cp(args)) = cli.command {
        return tools::s3_copy(
            &args.source,
            &args.target,
            args.recursive,
            args.region.as_deref(),
            args.profile.as_deref(),
            args.endpoint_url.as_deref(),
        );
    }
    let interval = Duration::from_millis(cli.interval);
    let snapshot_only = cli.snapshot;
    let jsonl = cli.jsonl;
    let count = cli.count.map(std::num::NonZeroU64::get);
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
    let mut previous_frame = Vec::new();
    let (columns, height) = terminal.size();
    let width = columns.saturating_sub(1).clamp(1, 500);
    let height = height.clamp(1, 200);
    ui::paint(
        &splash::render(width, height, "正在检查可用工具…"),
        width,
        height,
        &mut previous_frame,
    )
    .map_err(|e| e.to_string())?;
    let mut app = ui::App::new(interval);
    ui::paint(
        &splash::render(width, height, "正在启动系统采集…"),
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
            splash::render(width, height, "正在采集首个快照…")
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
