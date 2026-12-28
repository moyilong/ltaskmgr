#[cfg(not(windows))]
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug)]
pub enum Backend {
    #[cfg(windows)]
    Windows,
    #[cfg(not(windows))]
    Samba(PathBuf),
}

impl Backend {
    pub fn detect() -> Option<Self> {
        #[cfg(windows)]
        {
            Some(Self::Windows)
        }
        #[cfg(not(windows))]
        {
            let mut paths: Vec<_> = std::env::var_os("PATH")
                .map(|p| {
                    std::env::split_paths(&p)
                        .map(|dir| dir.join("smbstatus"))
                        .collect()
                })
                .unwrap_or_default();
            paths.extend(
                [
                    "/usr/sbin/smbstatus",
                    "/usr/local/sbin/smbstatus",
                    "/opt/homebrew/bin/smbstatus",
                    "/opt/homebrew/sbin/smbstatus",
                ]
                .map(PathBuf::from),
            );
            paths
                .into_iter()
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
                .map(Self::Samba)
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            #[cfg(windows)]
            Self::Windows => "Windows SMB 服务端",
            #[cfg(not(windows))]
            Self::Samba(_) => "Samba · smbstatus",
        }
    }
    pub fn read(&self, _stop: &AtomicBool) -> Result<Report, String> {
        match self {
            #[cfg(windows)]
            Self::Windows => windows::read(),
            #[cfg(not(windows))]
            Self::Samba(path) => samba(path, _stop),
        }
    }
}

#[derive(Debug)]
pub struct Table {
    pub title: &'static str,
    pub headers: Vec<&'static str>,
    pub rows: Vec<Vec<String>>,
}
#[derive(Debug, Default)]
pub struct Report {
    pub tables: Vec<Table>,
    pub notes: Vec<String>,
    pub raw: Vec<String>,
}

#[cfg(not(windows))]
fn samba(path: &std::path::Path, stop: &AtomicBool) -> Result<Report, String> {
    let output = command(path, &["--json"], stop)?;
    if output.success {
        return parse_json(&output.stdout);
    }
    let message = format!("{}\n{}", output.stderr, output.stdout);
    let lower = message.to_ascii_lowercase();
    if ["unknown option", "unrecognized option", "invalid option"]
        .iter()
        .any(|s| lower.contains(s))
    {
        let output = command(path, &[], stop)?;
        if output.success {
            return Ok(Report {
                raw: output.stdout.lines().map(str::to_owned).collect(),
                notes: vec!["此版本 smbstatus 不支持 JSON，显示原始表格".into()],
                ..Report::default()
            });
        }
        return Err(format!(
            "smbstatus 读取失败：{} {}",
            output.stderr.trim(),
            output.stdout.trim()
        ));
    }
    Err(format!(
        "smbstatus 读取失败（可能需要 root 权限）：{}",
        message.trim()
    ))
}

#[cfg(not(windows))]
struct Output {
    success: bool,
    stdout: String,
    stderr: String,
}

#[cfg(not(windows))]
fn command(path: &std::path::Path, args: &[&str], stop: &AtomicBool) -> Result<Output, String> {
    use std::{
        io::Read,
        process::{Child, Command, Stdio},
        sync::atomic::Ordering,
        thread,
        time::{Duration, Instant},
    };
    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = ChildGuard(
        Command::new(path)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("无法运行 {}：{e}", path.display()))?,
    );
    let stdout = child.0.stdout.take().ok_or("无法读取 smbstatus 输出")?;
    let stderr = child.0.stderr.take().ok_or("无法读取 smbstatus 错误信息")?;
    let reader = |stream: Box<dyn Read + Send>, limit: u64| {
        thread::spawn(move || -> Result<String, String> {
            let mut data = Vec::new();
            stream
                .take(limit + 1)
                .read_to_end(&mut data)
                .map_err(|e| e.to_string())?;
            if data.len() as u64 > limit {
                return Err("smbstatus 输出超出大小限制".into());
            }
            Ok(String::from_utf8_lossy(&data).into_owned())
        })
    };
    let out = reader(Box::new(stdout), 4 * 1024 * 1024);
    let err = reader(Box::new(stderr), 64 * 1024);
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = loop {
        if stop.load(Ordering::Relaxed) {
            break Err("已取消 SMB 查询".into());
        }
        match child.0.try_wait() {
            Ok(Some(status)) => break Ok(status.success()),
            Err(e) => break Err(e.to_string()),
            _ => {}
        }
        if Instant::now() >= deadline {
            break Err("smbstatus 查询超过 5 秒".into());
        }
        thread::sleep(Duration::from_millis(25));
    };
    drop(child); // Close/kill the process before joining its pipe readers.
    let stdout = out.join().map_err(|_| "smbstatus 输出线程失败")?;
    let stderr = err.join().map_err(|_| "smbstatus 错误线程失败")?;
    Ok(Output {
        success: result?,
        stdout: stdout?,
        stderr: stderr?,
    })
}

#[cfg(any(not(windows), test))]
fn parse_json(text: &str) -> Result<Report, String> {
    use serde_json::Value;
    let root: Value =
        serde_json::from_str(text).map_err(|e| format!("smbstatus JSON 无效：{e}"))?;
    if !root.is_object()
        || !["sessions", "tcons", "open_files"]
            .iter()
            .any(|key| root.get(key).is_some())
    {
        return Err("smbstatus JSON 缺少 sessions / tcons / open_files 字段".into());
    }
    fn entries(value: Option<&Value>) -> Vec<&Value> {
        match value {
            Some(Value::Object(m)) => m.values().collect(),
            Some(Value::Array(a)) => a.iter().collect(),
            _ => Vec::new(),
        }
    }
    fn field(v: &Value, paths: &[&str]) -> String {
        paths
            .iter()
            .filter_map(|path| v.pointer(path))
            .find(|v| !v.is_null())
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string())
            })
            .unwrap_or_else(|| "—".into())
    }
    let mut report = Report::default();
    let sessions = entries(root.get("sessions"))
        .into_iter()
        .map(|v| {
            vec![
                field(v, &["/server_id/pid", "/pid"]),
                field(v, &["/username", "/uid"]),
                field(v, &["/remote_machine", "/hostname"]),
                field(v, &["/session_dialect", "/dialect"]),
                field(v, &["/encryption/cipher", "/encryption"]),
                field(v, &["/signing/cipher", "/signing"]),
            ]
        })
        .collect();
    report.tables.push(Table {
        title: "会话",
        headers: vec!["PID", "用户", "客户端", "协议", "加密", "签名"],
        rows: sessions,
    });
    let shares = entries(root.get("tcons"))
        .into_iter()
        .map(|v| {
            vec![
                field(v, &["/service", "/share"]),
                field(v, &["/server_id/pid", "/pid"]),
                field(v, &["/machine", "/remote_machine"]),
                field(v, &["/connected_at"]),
            ]
        })
        .collect();
    report.tables.push(Table {
        title: "共享连接",
        headers: vec!["共享", "PID", "客户端", "连接时间"],
        rows: shares,
    });
    let mut files = Vec::new();
    for file in entries(root.get("open_files")) {
        let opens = entries(file.get("opens"));
        for open in if opens.is_empty() { vec![file] } else { opens } {
            files.push(vec![
                field(open, &["/server_id/pid", "/pid"]),
                field(open, &["/username", "/uid"]),
                field(file, &["/share_path"]),
                field(file, &["/filename", "/name"]),
                field(
                    open,
                    &["/access_mask/text", "/access_mask/hex", "/access_mask"],
                ),
                field(open, &["/opened_at"]),
            ]);
        }
    }
    report.tables.push(Table {
        title: "打开的文件",
        headers: vec![
            "PID",
            "用户/UID",
            "共享路径",
            "文件",
            "访问权限",
            "打开时间",
        ],
        rows: files,
    });
    Ok(report)
}

#[cfg(windows)]
mod windows {
    use super::{Report, Table};
    use std::{ffi::c_void, ptr};
    use windows_sys::Win32::{
        Foundation::ERROR_MORE_DATA, NetworkManagement::NetManagement::NetApiBufferFree,
        Storage::FileSystem::*,
    };
    struct Buffer(*mut u8);
    impl Drop for Buffer {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    NetApiBufferFree(self.0.cast::<c_void>());
                }
            }
        }
    }
    unsafe fn text(value: *const u16) -> String {
        if value.is_null() {
            return "—".into();
        }
        let mut len = 0;
        // SAFETY: NetAPI strings are NUL-terminated and valid until the buffer is freed.
        unsafe {
            while *value.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(value, len))
        }
    }
    fn rows<T, R: Copy + Default + PartialEq>(
        mut fetch: impl FnMut(*mut *mut u8, *mut u32, *mut R) -> u32,
        convert: impl Fn(&T) -> Vec<String>,
    ) -> Result<Vec<Vec<String>>, String> {
        let mut result = Vec::new();
        let mut resume = R::default();
        for _ in 0..64 {
            let mut buffer = Buffer(ptr::null_mut());
            let mut count = 0;
            let old = resume;
            let status = fetch(&mut buffer.0, &mut count, &mut resume);
            if status != 0 && status != ERROR_MORE_DATA {
                return Err(format!(
                    "Windows SMB：{}（错误码 {status}）",
                    std::io::Error::from_raw_os_error(status as i32)
                ));
            }
            if count > 0 {
                if buffer.0.is_null() || result.len() + count as usize > 20_000 {
                    return Err("Windows SMB 返回条目超出限制".into());
                }
                // SAFETY: successful NetAPI call returned count entries at the requested level.
                result.extend(
                    unsafe { std::slice::from_raw_parts(buffer.0.cast::<T>(), count as usize) }
                        .iter()
                        .map(&convert),
                );
            }
            if status == 0 {
                return Ok(result);
            }
            if resume == old {
                return Err("Windows SMB 分页游标没有前进".into());
            }
        }
        Err("Windows SMB 分页超过限制".into())
    }
    pub fn read() -> Result<Report, String> {
        let mut report = Report::default();
        // SAFETY: null server names select the local server; levels match each struct.
        let sessions = rows::<SESSION_INFO_502, u32>(
            |buffer, count, resume| unsafe {
                NetSessionEnum(
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    502,
                    buffer,
                    64 * 1024,
                    count,
                    &mut 0,
                    resume,
                )
            },
            |s| unsafe {
                vec![
                    text(s.sesi502_cname),
                    text(s.sesi502_username),
                    s.sesi502_num_opens.to_string(),
                    format!("{} s", s.sesi502_time),
                    format!("{} s", s.sesi502_idle_time),
                    text(s.sesi502_cltype_name),
                ]
            },
        );
        let shares = rows::<SHARE_INFO_2, u32>(
            |buffer, count, resume| unsafe {
                NetShareEnum(ptr::null(), 2, buffer, 64 * 1024, count, &mut 0, resume)
            },
            |s| unsafe {
                vec![
                    text(s.shi2_netname),
                    text(s.shi2_path),
                    s.shi2_current_uses.to_string(),
                ]
            },
        );
        let files = rows::<FILE_INFO_3, usize>(
            |buffer, count, resume| unsafe {
                NetFileEnum(
                    ptr::null(),
                    ptr::null(),
                    ptr::null(),
                    3,
                    buffer,
                    64 * 1024,
                    count,
                    &mut 0,
                    resume,
                )
            },
            |f| unsafe {
                vec![
                    f.fi3_id.to_string(),
                    text(f.fi3_username),
                    text(f.fi3_pathname),
                    f.fi3_num_locks.to_string(),
                    format!("0x{:x}", f.fi3_permissions),
                ]
            },
        );
        for (title, headers, result) in [
            (
                "会话",
                vec![
                    "客户端",
                    "用户",
                    "打开数",
                    "在线时长",
                    "空闲时长",
                    "客户端类型",
                ],
                sessions,
            ),
            ("共享", vec!["名称", "路径", "连接数"], shares),
            (
                "打开的文件",
                vec!["ID", "用户", "路径", "锁数", "权限位"],
                files,
            ),
        ] {
            match result {
                Ok(rows) => report.tables.push(Table {
                    title,
                    headers,
                    rows,
                }),
                Err(error) => report.notes.push(format!("{title}读取失败：{error}")),
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn samba_json_preserves_sessions_connections_and_each_open() {
        let input = serde_json::json!({
            "sessions": {"s": {"server_id":{"pid":"42"}, "username":"中文用户", "remote_machine":"127.0.0.1", "session_dialect":"SMB3_11"}},
            "tcons": {"t": {"service":"files", "server_id":{"pid":"42"}, "connected_at":"2026-01-01"}},
            "open_files": {"f": {"filename":"a file.txt", "share_path":"/srv/files", "opens":{"a":{"server_id":{"pid":"42"},"uid":1000},"b":{"server_id":{"pid":"43"},"uid":1001}}}}
        });
        let report = parse_json(&input.to_string()).unwrap();
        assert_eq!(report.tables[0].rows[0][1], "中文用户");
        assert_eq!(report.tables[0].rows[0][4], "—");
        assert_eq!(report.tables[1].rows[0][0], "files");
        assert_eq!(report.tables[2].rows.len(), 2);
        assert_eq!(report.tables[2].rows[0][3], "a file.txt");
        assert!(parse_json("{}").is_err());
        assert!(
            parse_json(r#"{"sessions":{},"tcons":{},"open_files":{}}"#)
                .unwrap()
                .tables
                .iter()
                .all(|t| t.rows.is_empty())
        );
    }
    #[cfg(unix)]
    #[test]
    fn command_is_bounded_and_cancellable() {
        use std::sync::atomic::AtomicBool;
        let stop = AtomicBool::new(true);
        assert!(
            command(
                std::path::Path::new("/bin/sh"),
                &["-c", "exec sleep 60"],
                &stop
            )
            .is_err()
        );
        let stop = AtomicBool::new(false);
        let result = command(
            std::path::Path::new("/bin/sh"),
            &["-c", "printf ok; printf denied >&2; exit 1"],
            &stop,
        )
        .unwrap();
        assert!(!result.success);
        assert_eq!(result.stdout, "ok");
        assert_eq!(result.stderr, "denied");
    }
}
