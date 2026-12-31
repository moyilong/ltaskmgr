//! Read-only route table and bounded native ICMP traceroute.
use super::command;
use std::{
    net::{IpAddr, Ipv4Addr, ToSocketAddrs},
    path::PathBuf,
    sync::atomic::AtomicBool,
    time::Duration,
};

pub struct TraceReport {
    pub output: String,
    pub locations: Vec<String>,
}

#[derive(Clone)]
pub struct TraceBackend;

#[derive(Clone)]
pub struct Backend {
    path: PathBuf,
    platform: Platform,
}

#[derive(Clone, Copy)]
enum Platform {
    #[cfg(windows)]
    Windows,
    #[cfg(target_os = "linux")]
    Linux,
    #[cfg(target_os = "macos")]
    Mac,
}

pub fn trace_backend() -> Option<TraceBackend> {
    if cfg!(any(windows, target_os = "linux", target_os = "macos")) {
        Some(TraceBackend)
    } else {
        None
    }
}

pub fn route_backend() -> Option<Backend> {
    #[cfg(windows)]
    {
        command::find("route").map(|path| Backend {
            path,
            platform: Platform::Windows,
        })
    }
    #[cfg(target_os = "linux")]
    {
        command::find("ip").map(|path| Backend {
            path,
            platform: Platform::Linux,
        })
    }
    #[cfg(target_os = "macos")]
    {
        command::find("netstat").map(|path| Backend {
            path,
            platform: Platform::Mac,
        })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

fn output(
    backend: &Backend,
    args: &[&str],
    stop: &AtomicBool,
    timeout: Duration,
) -> Result<String, String> {
    let result = command::command_with_timeout(&backend.path, args, stop, timeout)?;
    if result.success {
        Ok(result.stdout)
    } else {
        Err(format!(
            "{}：{}",
            backend.path.display(),
            result.stderr.trim()
        ))
    }
}

pub fn routes(backend: &Backend, stop: &AtomicBool) -> Result<String, String> {
    match backend.platform {
        #[cfg(windows)]
        Platform::Windows => output(backend, &["print"], stop, Duration::from_secs(8)),
        #[cfg(target_os = "linux")]
        Platform::Linux => {
            let ipv4 = output(
                backend,
                &["-4", "route", "show", "table", "all"],
                stop,
                Duration::from_secs(8),
            )?;
            let ipv6 = output(
                backend,
                &["-6", "route", "show", "table", "all"],
                stop,
                Duration::from_secs(8),
            )?;
            Ok(format!("IPv4\n{ipv4}\nIPv6\n{ipv6}"))
        }
        #[cfg(target_os = "macos")]
        Platform::Mac => output(backend, &["-rn"], stop, Duration::from_secs(8)),
    }
}

pub fn trace(
    _backend: &TraceBackend,
    target: &str,
    stop: &AtomicBool,
) -> Result<TraceReport, String> {
    let target = validate_target(target)?;
    let destination = (target.as_str(), 0)
        .to_socket_addrs()
        .map_err(|e| format!("无法解析目标：{e}"))?
        .find_map(|addr| match addr.ip() {
            IpAddr::V4(ip) => Some(ip),
            _ => None,
        })
        .ok_or("目标没有 IPv4 地址；当前路径追踪支持 IPv4")?;
    #[cfg(windows)]
    let output = trace_windows(destination, stop)?;
    #[cfg(unix)]
    let output = trace_unix(destination, stop)?;
    let mut locations = Vec::new();
    if let Some(curl) = command::find("curl") {
        for ip in hop_ips(&output).into_iter().filter(public_ip).take(16) {
            let url = format!("https://ipwho.is/{ip}");
            let result = command::command_with_timeout(
                &curl,
                &["-fsS", "--max-time", "3", &url],
                stop,
                Duration::from_secs(4),
            );
            let location = result
                .ok()
                .filter(|r| r.success)
                .and_then(|r| serde_json::from_str::<serde_json::Value>(&r.stdout).ok())
                .filter(|v| v["success"].as_bool() == Some(true))
                .map(|v| {
                    ["country", "region", "city"]
                        .into_iter()
                        .filter_map(|key| v[key].as_str())
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" / ")
                })
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| "位置未知".into());
            locations.push(format!("{ip}：{location}"));
        }
    } else {
        locations.push("未找到 curl，无法查询公网 IP 估计位置".into());
    }
    Ok(TraceReport { output, locations })
}

#[cfg(windows)]
fn trace_windows(destination: Ipv4Addr, stop: &AtomicBool) -> Result<String, String> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        ICMP_ECHO_REPLY, IP_OPTION_INFORMATION, IP_SUCCESS, IP_TTL_EXPIRED_TRANSIT,
        IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
    };
    let handle = unsafe { IcmpCreateFile() }; // Native ICMP handle is owned until Handle drops.
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(format!(
            "无法创建 ICMP 句柄：{}",
            std::io::Error::last_os_error()
        ));
    }
    struct Handle(windows_sys::Win32::Foundation::HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                IcmpCloseHandle(self.0);
            }
        }
    }
    let handle = Handle(handle);
    let mut lines = vec![format!("追踪到 {destination}（最多 16 跳）")];
    for ttl in 1..=16_u8 {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("已取消路径追踪".into());
        }
        let options = IP_OPTION_INFORMATION {
            Ttl: ttl,
            Tos: 0,
            Flags: 0,
            OptionsSize: 0,
            OptionsData: std::ptr::null_mut(),
        };
        let payload = b"ltaskmgr";
        let mut reply = [0_u64; 128]; // Aligned and larger than ICMP_ECHO_REPLY + payload + required padding.
        let count = unsafe {
            IcmpSendEcho(
                handle.0,
                u32::from_ne_bytes(destination.octets()),
                payload.as_ptr().cast(),
                payload.len() as u16,
                &options,
                reply.as_mut_ptr().cast(),
                std::mem::size_of_val(&reply) as u32,
                1000,
            )
        };
        if count == 0 {
            lines.push(format!("{ttl:2}  *"));
            continue;
        }
        let response = unsafe { (reply.as_ptr() as *const ICMP_ECHO_REPLY).read() }; // API wrote a full reply because count > 0; buffer is aligned and large enough.
        let address = Ipv4Addr::from(response.Address.to_ne_bytes());
        lines.push(format!("{ttl:2}  {address}  {} ms", response.RoundTripTime));
        if response.Status == IP_SUCCESS {
            break;
        }
        if response.Status != IP_TTL_EXPIRED_TRANSIT {
            lines.push(format!("ICMP 状态：{}", response.Status));
            break;
        }
    }
    Ok(lines.join("\n"))
}

#[cfg(unix)]
fn trace_unix(destination: Ipv4Addr, stop: &AtomicBool) -> Result<String, String> {
    use std::{mem, os::fd::RawFd, time::Instant};
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_RAW, libc::IPPROTO_ICMP) };
    if fd < 0 {
        return Err(format!(
            "无法创建 ICMP socket（可能需要 CAP_NET_RAW / 管理员权限）：{}",
            std::io::Error::last_os_error()
        ));
    }
    struct Socket(RawFd);
    impl Drop for Socket {
        fn drop(&mut self) {
            unsafe {
                libc::close(self.0);
            }
        }
    }
    let socket = Socket(fd);
    let wait = libc::timeval {
        tv_sec: 0,
        tv_usec: 200_000,
    };
    let set_wait = unsafe {
        libc::setsockopt(
            socket.0,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&wait as *const libc::timeval).cast(),
            mem::size_of_val(&wait) as libc::socklen_t,
        )
    };
    if set_wait != 0 {
        return Err(format!(
            "无法设置 ICMP 接收超时：{}",
            std::io::Error::last_os_error()
        ));
    }
    let address = libc::sockaddr_in {
        #[cfg(target_os = "macos")]
        sin_len: mem::size_of::<libc::sockaddr_in>() as u8,
        sin_family: libc::AF_INET as _,
        sin_port: 0,
        sin_addr: libc::in_addr {
            s_addr: u32::from_ne_bytes(destination.octets()),
        },
        sin_zero: [0; 8],
    };
    let id = std::process::id() as u16;
    let mut lines = vec![format!("追踪到 {destination}（最多 16 跳）")];
    for ttl in 1..=16_u8 {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("已取消路径追踪".into());
        }
        let hop_limit = i32::from(ttl);
        let set_ttl = unsafe {
            libc::setsockopt(
                socket.0,
                libc::IPPROTO_IP,
                libc::IP_TTL,
                (&hop_limit as *const i32).cast(),
                mem::size_of_val(&hop_limit) as libc::socklen_t,
            )
        };
        if set_ttl != 0 {
            return Err(format!(
                "无法设置 IP TTL：{}",
                std::io::Error::last_os_error()
            ));
        }
        let mut packet = [8_u8, 0, 0, 0, (id >> 8) as u8, id as u8, 0, ttl];
        let checksum = icmp_checksum(&packet).to_be_bytes();
        packet[2..4].copy_from_slice(&checksum);
        let started = Instant::now();
        let sent = unsafe {
            libc::sendto(
                socket.0,
                packet.as_ptr().cast(),
                packet.len(),
                0,
                (&address as *const libc::sockaddr_in).cast(),
                mem::size_of_val(&address) as libc::socklen_t,
            )
        };
        if sent < 0 {
            return Err(format!(
                "发送 ICMP 探测失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        let mut found = None;
        while started.elapsed() < Duration::from_secs(1) {
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("已取消路径追踪".into());
            }
            let mut buffer = [0_u8; 2048];
            let mut sender: libc::sockaddr_in = unsafe { mem::zeroed() }; // recvfrom fills the fixed-size IPv4 address structure.
            let mut sender_len = mem::size_of_val(&sender) as libc::socklen_t;
            let size = unsafe {
                libc::recvfrom(
                    socket.0,
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    0,
                    (&mut sender as *mut libc::sockaddr_in).cast(),
                    &mut sender_len,
                )
            };
            if size < 0 {
                continue;
            }
            if sender_len < mem::size_of::<libc::sockaddr_in>() as libc::socklen_t {
                continue;
            }
            if let Some(done) = icmp_reply(&buffer[..size as usize], id, ttl) {
                let ip = Ipv4Addr::from(sender.sin_addr.s_addr.to_ne_bytes());
                found = Some((ip, done));
                break;
            }
        }
        if let Some((ip, done)) = found {
            lines.push(format!(
                "{ttl:2}  {ip}  {:.1} ms",
                started.elapsed().as_secs_f64() * 1000.0
            ));
            if done {
                break;
            }
        } else {
            lines.push(format!("{ttl:2}  *"));
        }
    }
    Ok(lines.join("\n"))
}

#[cfg(unix)]
fn icmp_checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = data
        .chunks(2)
        .map(|pair| u32::from(u16::from_be_bytes([pair[0], *pair.get(1).unwrap_or(&0)])))
        .sum();
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

#[cfg(unix)]
fn icmp_reply(packet: &[u8], id: u16, sequence: u8) -> Option<bool> {
    let outer = if packet.first()? >> 4 == 4 {
        usize::from(packet[0] & 0x0f) * 4
    } else {
        0
    };
    let header = packet.get(outer..outer + 8)?;
    match header[0] {
        0 if u16::from_be_bytes([header[4], header[5]]) == id && header[7] == sequence => {
            Some(true)
        }
        11 => {
            let inner = packet.get(outer + 8..)?;
            if inner.first()? >> 4 != 4 {
                return None;
            }
            let inner_len = usize::from(inner[0] & 0x0f) * 4;
            let request = inner.get(inner_len..inner_len + 8)?;
            (request[0] == 8
                && u16::from_be_bytes([request[4], request[5]]) == id
                && request[7] == sequence)
                .then_some(false)
        }
        _ => None,
    }
}

fn public_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            !(a == 0
                || a == 10
                || a == 127
                || a >= 224
                || a == 169 && b == 254
                || a == 172 && (16..=31).contains(&b)
                || a == 192 && b == 168
                || a == 100 && (64..=127).contains(&b)
                || a == 192 && b == 0
                || a == 192 && b == 2
                || a == 198 && (b == 18 || b == 19 || b == 51)
                || a == 203 && b == 0)
        }
        IpAddr::V6(ip) => {
            let segments = ip.segments();
            !(ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || segments[0] & 0xfe00 == 0xfc00
                || segments[0] & 0xffc0 == 0xfe80
                || segments[0] == 0x2001 && segments[1] == 0x0db8
                || ip.to_ipv4_mapped().is_some())
        }
    }
}

fn validate_target(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 253
        || value.starts_with('-')
        || !value.is_ascii()
        || value
            .bytes()
            .any(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':')))
    {
        return Err("请输入有效域名或 IP 地址".into());
    }
    Ok(value.to_owned())
}

pub fn hop_ips(output: &str) -> Vec<IpAddr> {
    let mut ips = Vec::new();
    for line in output.lines() {
        if !line
            .split_whitespace()
            .next()
            .is_some_and(|token| token.parse::<u8>().is_ok())
        {
            continue;
        }
        for token in line.split_whitespace() {
            let token = token.trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')' | ','));
            if let Ok(ip) = token.parse::<IpAddr>()
                && !ips.contains(&ip)
            {
                ips.push(ip);
            }
        }
    }
    ips
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_options_and_extracts_hops() {
        assert!(validate_target("-x").is_err());
        assert!(validate_target("a b").is_err());
        assert_eq!(
            hop_ips("1  192.168.1.1  1 ms\n2  2001:db8::1  4 ms\n3 * * *"),
            [
                "192.168.1.1".parse::<IpAddr>().unwrap(),
                "2001:db8::1".parse::<IpAddr>().unwrap()
            ]
        );
    }
    #[test]
    fn private_and_documentation_addresses_are_not_sent() {
        for value in [
            "10.1.1.1",
            "192.168.1.1",
            "2001:db8::1",
            "::1",
            "100.64.1.1",
        ] {
            assert!(!public_ip(&value.parse().unwrap()));
        }
        assert!(public_ip(&"1.1.1.1".parse().unwrap()));
    }
    #[cfg(windows)]
    #[test]
    fn native_icmp_reaches_loopback() {
        let report = trace_windows(Ipv4Addr::LOCALHOST, &AtomicBool::new(false)).unwrap();
        assert!(report.contains("127.0.0.1"));
        assert!(!report.contains("ICMP 状态："));
    }
}
