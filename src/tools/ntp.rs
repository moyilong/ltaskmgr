use std::{
    net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const SECOND: i128 = 1_000_000_000;
const NTP_EPOCH: i128 = 2_208_988_800;
const ERA: i128 = 1 << 32;
const VALID_FOR: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct Sample {
    pub server: String,
    pub peer: SocketAddr,
    pub stratum: u8,
    pub offset_ns: i128,
    pub delay_ns: i128,
    received: Instant,
    local_time: SystemTime,
    corrected_time: SystemTime,
}

impl Sample {
    pub fn age(&self) -> Duration {
        self.received.elapsed()
    }
    pub fn target(&self) -> Result<SystemTime, String> {
        if self.age() > VALID_FOR {
            return Err("查询结果已超过 30 秒，请重新查询".into());
        }
        self.corrected_time
            .checked_add(self.age())
            .ok_or_else(|| "目标时间溢出".into())
    }
    pub fn validate(&self) -> Result<SystemTime, String> {
        let target = self.target()?;
        let expected_local = self
            .local_time
            .checked_add(self.age())
            .ok_or("本地时间溢出")?;
        if (nanos(SystemTime::now())? - nanos(expected_local)?).abs() > SECOND / 4 {
            return Err("查询后系统时间已被调整，请重新查询".into());
        }
        Ok(target)
    }
}

fn nanos(time: SystemTime) -> Result<i128, String> {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as i128)
        .map_err(|_| "系统时间早于 1970 年，无法进行此次校时".into())
}

fn from_nanos(value: i128) -> Result<SystemTime, String> {
    let seconds = u64::try_from(value.div_euclid(SECOND)).map_err(|_| "目标时间超出范围")?;
    UNIX_EPOCH
        .checked_add(Duration::new(seconds, value.rem_euclid(SECOND) as u32))
        .ok_or_else(|| "目标时间超出范围".into())
}

fn timestamp(value: i128) -> [u8; 8] {
    let seconds = (value.div_euclid(SECOND) + NTP_EPOCH).rem_euclid(ERA) as u32;
    let fraction = ((value.rem_euclid(SECOND) << 32) / SECOND) as u32;
    let mut bytes = [0; 8];
    bytes[..4].copy_from_slice(&seconds.to_be_bytes());
    bytes[4..].copy_from_slice(&fraction.to_be_bytes());
    bytes
}

fn decode_timestamp(bytes: &[u8], reference: i128) -> i128 {
    let seconds = i128::from(u32::from_be_bytes(bytes[..4].try_into().unwrap()));
    let fraction = i128::from(u32::from_be_bytes(bytes[4..8].try_into().unwrap()));
    let era = (reference / SECOND + NTP_EPOCH - seconds + ERA / 2).div_euclid(ERA);
    (era * ERA + seconds - NTP_EPOCH) * SECOND + ((fraction * SECOND) >> 32)
}

fn parse(packet: &[u8], nonce: &[u8], t1: i128, t4: i128) -> Result<(u8, i128, i128), String> {
    if packet.len() < 48 {
        return Err("NTP 响应不足 48 字节".into());
    }
    if !matches!((packet[0] >> 3) & 7, 3 | 4) || packet[0] & 7 != 4 {
        return Err("NTP 响应版本或模式无效".into());
    }
    if &packet[24..32] != nonce {
        return Err("NTP 响应与本次请求不匹配".into());
    }
    if packet[1] == 0 {
        let code = String::from_utf8_lossy(&packet[12..16]);
        return Err(format!("NTP 服务器拒绝查询（KoD：{code}）"));
    }
    if packet[0] >> 6 == 3 || packet[1] > 15 {
        return Err("NTP 服务器尚未同步或层级无效".into());
    }
    if packet[32..40].iter().all(|v| *v == 0) || packet[40..48].iter().all(|v| *v == 0) {
        return Err("NTP 响应缺少时间戳".into());
    }
    let t2 = decode_timestamp(&packet[32..40], t4);
    let t3 = decode_timestamp(&packet[40..48], t4);
    if t3 < t2 {
        return Err("NTP 服务器时间戳顺序无效".into());
    }
    let delay = (t4 - t1) - (t3 - t2);
    if !(-1_000_000..=4 * SECOND).contains(&delay) {
        return Err("NTP 往返时延无效，请重试".into());
    }
    Ok((packet[1], ((t2 - t1) + (t3 - t4)) / 2, delay.max(0)))
}

pub fn query(server: &str) -> Result<Sample, String> {
    let server = server.trim();
    if server.is_empty() || server.len() > 253 || server.chars().any(char::is_whitespace) {
        return Err("请填写 NTP 主机名或 IP 地址，可附带 :端口".into());
    }
    let addresses: Vec<_> = if let Ok(ip) = server.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, 123)]
    } else if let Ok(address) = server.parse::<SocketAddr>() {
        vec![address]
    } else if server.contains(':') {
        server
            .to_socket_addrs()
            .map_err(|e| format!("服务器解析失败：{e}"))?
            .take(4)
            .collect()
    } else {
        (server, 123)
            .to_socket_addrs()
            .map_err(|e| format!("服务器解析失败：{e}"))?
            .take(4)
            .collect()
    };
    let mut error = "服务器没有可用地址".to_string();
    for address in addresses {
        match query_address(server, address) {
            Ok(sample) => return Ok(sample),
            Err(e) => error = e,
        }
    }
    Err(error)
}

fn query_address(server: &str, peer: SocketAddr) -> Result<Sample, String> {
    let request = || -> Result<Sample, String> {
        let socket = UdpSocket::bind(if peer.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })
        .map_err(|e| e.to_string())?;
        socket.connect(peer).map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
        socket
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
        let mut packet = [0u8; 48];
        packet[0] = 0x23; // NTPv4 client.
        let start = Instant::now();
        let t1 = nanos(SystemTime::now())?;
        packet[40..48].copy_from_slice(&timestamp(t1));
        socket.send(&packet).map_err(|e| e.to_string())?;
        let mut response = [0u8; 1024];
        let length = socket.recv(&mut response).map_err(|e| e.to_string())?;
        let received = Instant::now();
        let local_time = SystemTime::now();
        let t4 = nanos(local_time)?;
        if ((t4 - t1) - start.elapsed().as_nanos() as i128).abs() > SECOND / 4 {
            return Err("查询期间系统时间发生变化，请重试".into());
        }
        let (stratum, offset_ns, delay_ns) = parse(&response[..length], &packet[40..48], t1, t4)?;
        Ok(Sample {
            server: server.into(),
            peer,
            stratum,
            offset_ns,
            delay_ns,
            received,
            local_time,
            corrected_time: from_nanos(t4 + offset_ns)?,
        })
    };
    request().map_err(|e| format!("{peer}：{e}"))
}

/// Apply only an explicitly confirmed, still fresh sample. No automatic sync.
pub fn apply(sample: &Sample) -> Result<(), String> {
    apply_with(sample, set_system_time)
}

fn apply_with(
    sample: &Sample,
    setter: impl FnOnce(SystemTime) -> Result<(), String>,
) -> Result<(), String> {
    setter(sample.validate()?)
}

#[cfg(unix)]
fn set_system_time(time: SystemTime) -> Result<(), String> {
    let duration = time.duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?;
    let value = libc::timespec {
        tv_sec: duration
            .as_secs()
            .try_into()
            .map_err(|_| "时间超出平台范围")?,
        tv_nsec: duration.subsec_nanos().into(),
    };
    // SAFETY: valid timespec for CLOCK_REALTIME; called only after UI confirmation.
    if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &value) } == 0 {
        Ok(())
    } else {
        Err(format!(
            "设置系统时间失败（需要 root 或相应校时权限）：{}",
            std::io::Error::last_os_error()
        ))
    }
}

#[cfg(windows)]
fn set_system_time(time: SystemTime) -> Result<(), String> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::{SystemInformation::SetSystemTime, Time::FileTimeToSystemTime},
    };
    let ticks = time
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos()
        / 100
        + 116_444_736_000_000_000;
    let ticks = u64::try_from(ticks).map_err(|_| "时间超出 Windows 范围")?;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    // SAFETY: both structures are live and correctly sized. SetSystemTime uses UTC
    // and enables SeSystemtimePrivilege for the call when the token possesses it.
    if unsafe { FileTimeToSystemTime(&file, &mut utc) } == 0 || unsafe { SetSystemTime(&utc) } == 0
    {
        Err(format!(
            "设置系统时间失败（需要管理员或系统校时权限）：{}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
fn set_system_time(_: SystemTime) -> Result<(), String> {
    Err("此平台暂不支持设置系统时间".into())
}

pub fn display_time(time: SystemTime) -> String {
    let Ok(duration) = time.duration_since(UNIX_EPOCH) else {
        return "N/A".into();
    };
    // Gregorian civil date from Unix days, independent of the host timezone.
    let seconds = duration.as_secs();
    let days = (seconds / 86400) as i64 + 719468;
    let era = days.div_euclid(146097);
    let doe = days - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}.{:03} UTC",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60,
        duration.subsec_millis()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reply(t1: i128, t2: i128, t3: i128) -> [u8; 48] {
        let mut p = [0; 48];
        p[0] = 0x24;
        p[1] = 2;
        p[24..32].copy_from_slice(&timestamp(t1));
        p[32..40].copy_from_slice(&timestamp(t2));
        p[40..48].copy_from_slice(&timestamp(t3));
        p
    }
    #[test]
    fn offset_delay_era_and_invalid_responses() {
        let t1 = 2_200_000_000 * SECOND; // after the NTP era rollover in 2036.
        let mut p = reply(t1, t1 + 60_000_000, t1 + 70_000_000);
        let (_, offset, delay) = parse(&p, &timestamp(t1), t1, t1 + 30_000_000).unwrap();
        assert!((offset - 50_000_000).abs() <= 1);
        assert!((delay - 20_000_000).abs() <= 1);
        assert!(parse(&p[..47], &timestamp(t1), t1, t1).is_err());
        assert!(parse(&p, &timestamp(t1 + SECOND), t1, t1).is_err());
        p[0] |= 0xc0;
        assert!(parse(&p, &timestamp(t1), t1, t1).is_err());
        p[0] = 0x24;
        p[1] = 0;
        p[12..16].copy_from_slice(b"RATE");
        assert!(
            parse(&p, &timestamp(t1), t1, t1)
                .unwrap_err()
                .contains("RATE")
        );
    }
    #[test]
    fn confirmed_apply_uses_monotonic_elapsed_and_rejects_stale_sample() {
        let now = SystemTime::now();
        let mut sample = Sample {
            server: "test".into(),
            peer: "127.0.0.1:123".parse().unwrap(),
            stratum: 2,
            offset_ns: SECOND,
            delay_ns: 0,
            received: Instant::now() - Duration::from_secs(2),
            local_time: now - Duration::from_secs(2),
            corrected_time: now - Duration::from_secs(1),
        };
        apply_with(&sample, |target| {
            assert!(target >= now + Duration::from_secs(1));
            Ok(())
        })
        .unwrap();
        sample.received = Instant::now() - Duration::from_secs(31);
        assert!(apply_with(&sample, |_| panic!("must not set time for stale sample")).is_err());
        sample.received = Instant::now();
        sample.local_time = now - Duration::from_secs(10);
        assert!(apply_with(&sample, |_| panic!("must not set time after clock changed")).is_err());
    }
    #[test]
    fn query_local_ntp_server_without_changing_system_clock() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let address = server.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            let mut request = [0; 48];
            let (_, client) = server.recv_from(&mut request).unwrap();
            let now = nanos(SystemTime::now()).unwrap();
            let mut response = reply(now, now + SECOND, now + SECOND);
            response[24..32].copy_from_slice(&request[40..48]);
            server.send_to(&response, client).unwrap();
        });
        let sample = query(&address.to_string()).unwrap();
        worker.join().unwrap();
        assert!((sample.offset_ns - SECOND).abs() < SECOND / 4);
        assert_eq!(sample.peer, address);
        assert_eq!(display_time(UNIX_EPOCH), "1970-01-01 00:00:00.000 UTC");
        assert!(
            display_time(UNIX_EPOCH + Duration::from_secs(1709164800)).starts_with("2024-02-29")
        );
    }
}
