use std::sync::atomic::AtomicBool;

pub fn find(name: &str) -> Option<std::path::PathBuf> {
    let mut dirs: Vec<_> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.extend(
        [
            "/usr/sbin",
            "/sbin",
            "/usr/bin",
            "/usr/local/sbin",
            "/usr/local/bin",
            "/opt/homebrew/bin",
            "/opt/homebrew/sbin",
        ]
        .map(std::path::PathBuf::from),
    );
    dirs.into_iter()
        .map(|dir| {
            #[cfg(windows)]
            {
                dir.join(format!("{name}.exe"))
            }
            #[cfg(not(windows))]
            {
                dir.join(name)
            }
        })
        .find(|path| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                path.metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            }
            #[cfg(not(unix))]
            {
                path.is_file()
            }
        })
}

pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

pub fn command(path: &std::path::Path, args: &[&str], stop: &AtomicBool) -> Result<Output, String> {
    command_with_timeout(path, args, stop, std::time::Duration::from_secs(5))
}

pub fn command_with_timeout(
    path: &std::path::Path,
    args: &[&str],
    stop: &AtomicBool,
    timeout: std::time::Duration,
) -> Result<Output, String> {
    use std::{
        io::Read,
        process::{Child, Command, Stdio},
        sync::atomic::Ordering,
        thread,
        time::{Duration, Instant},
    };
    if stop.load(Ordering::Relaxed) {
        return Err("已取消工具查询".into());
    }
    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut process = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x0800_0000); // CREATE_NO_WINDOW; output belongs to the TUI.
    }
    let mut child = ChildGuard(
        process
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("无法运行 {}：{e}", path.display()))?,
    );
    let stdout = child.0.stdout.take().ok_or("无法读取 外部工具 输出")?;
    let stderr = child.0.stderr.take().ok_or("无法读取 外部工具 错误信息")?;
    let reader = |stream: Box<dyn Read + Send>, limit: u64| {
        thread::spawn(move || -> Result<String, String> {
            let mut data = Vec::new();
            stream
                .take(limit + 1)
                .read_to_end(&mut data)
                .map_err(|e| e.to_string())?;
            if data.len() as u64 > limit {
                return Err("外部工具 输出超出大小限制".into());
            }
            #[cfg(windows)]
            if data.len() >= 4
                && data.len() % 2 == 0
                && (data.starts_with(&[0xff, 0xfe])
                    || data.chunks(2).take(32).filter(|pair| pair[1] == 0).count() >= 2)
            {
                let units: Vec<u16> = data
                    .chunks(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .collect();
                return Ok(String::from_utf16_lossy(&units)
                    .trim_start_matches('\u{feff}')
                    .to_owned());
            }
            Ok(String::from_utf8_lossy(&data).into_owned())
        })
    };
    let out = reader(Box::new(stdout), 4 * 1024 * 1024);
    let err = reader(Box::new(stderr), 64 * 1024);
    let deadline = Instant::now() + timeout;
    let result = loop {
        if stop.load(Ordering::Relaxed) {
            break Err("已取消工具查询".into());
        }
        match child.0.try_wait() {
            Ok(Some(status)) => break Ok(status.success()),
            Err(e) => break Err(e.to_string()),
            _ => {}
        }
        if Instant::now() >= deadline {
            break Err(format!("外部工具运行超过 {} 秒", timeout.as_secs()));
        }
        thread::sleep(Duration::from_millis(25));
    };
    drop(child); // Close/kill the process before joining its pipe readers.
    let stdout = out.join().map_err(|_| "外部工具 输出线程失败")?;
    let stderr = err.join().map_err(|_| "外部工具 错误线程失败")?;
    Ok(Output {
        success: result?,
        stdout: stdout?,
        stderr: stderr?,
    })
}
