use super::{Device, Report};
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

#[cfg(target_os = "linux")]
pub(super) fn read(stop: &AtomicBool) -> Result<Report, String> {
    let mut report =
        discover(
            Path::new("/sys/class/tpm"),
            stop,
            |name, major, device| match Transport::open(name, stop) {
                Ok(mut transport) => {
                    super::protocol::query(device, major, stop, |command| transport.submit(command))
                }
                Err(error) => device.notes.push(error),
            },
        )?;
    if report.devices.len() == 1 {
        let path = Path::new("/sys/firmware/dmi/tables/DMI");
        if fs::metadata(path).is_ok_and(|m| m.len() <= 16 * 1024 * 1024)
            && let Ok(table) = fs::read(path)
        {
            super::apply_firmware(&mut report.devices[0], &super::smbios(&table));
        }
    }
    Ok(report)
}

fn discover(
    root: &Path,
    stop: &AtomicBool,
    mut query: impl FnMut(&str, u32, &mut Device),
) -> Result<Report, String> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Report {
                notes: vec!["未发现系统导出的 TPM 设备".into()],
                ..Report::default()
            });
        }
        Err(error) => return Err(format!("TPM 设备目录读取失败：{error}")),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name
            .strip_prefix("tpm")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            paths.push((name, entry.path()));
        }
    }
    paths.sort_by(|a, b| a.0.cmp(&b.0));
    let mut report = Report::default();
    if paths.is_empty() {
        report.notes.push("未发现系统导出的 TPM 设备".into());
    }
    if paths.len() > 16 {
        report.notes.push("仅展开前 16 个 TPM 设备".into());
    }
    for (name, path) in paths.into_iter().take(16) {
        if stop.load(Ordering::Relaxed) {
            report.notes.push("TPM 查询已取消".into());
            break;
        }
        let mut device = Device {
            name: name.clone(),
            ..Device::default()
        };
        device.set("设备节点", format!("/dev/{name}"));
        let major = attribute(&path, "tpm_version_major")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0);
        device.set(
            "TPM 版本",
            match major {
                1 => "1.2",
                2 => "2.0",
                _ => "未知",
            },
        );
        if let Ok(driver) = fs::read_link(path.join("device/driver"))
            && let Some(name) = driver.file_name()
        {
            device.set("内核驱动", name.to_string_lossy().into_owned());
        }
        for (file, label) in [("description", "设备描述"), ("modalias", "硬件标识")] {
            if let Some(value) = attribute(&path, file) {
                device.set(label, value);
            }
        }
        for (file, label) in [
            ("enabled", "已启用（sysfs）"),
            ("active", "已激活（sysfs）"),
            ("owned", "已拥有（sysfs）"),
            ("temp_deactivated", "临时停用（sysfs）"),
        ] {
            if let Some(value) = attribute(&path, file) {
                device.set(
                    label,
                    match value.as_str() {
                        "0" => "否",
                        "1" => "是",
                        _ => "未知",
                    },
                );
            }
        }
        if let Some(caps) = attribute(&path, "caps") {
            for line in caps.lines() {
                if let Some((label, value)) = line.split_once(':') {
                    device.set(&format!("{}（sysfs）", label.trim()), value.trim());
                }
            }
        }
        if major == 1 || major == 2 {
            query(&name, major, &mut device);
        } else {
            device
                .notes
                .push("TPM 协议版本未知，未发送 GetCapability 查询".into());
        }
        report.devices.push(device);
    }
    Ok(report)
}

fn attribute(path: &Path, name: &str) -> Option<String> {
    [path.join(name), path.join("device").join(name)]
        .into_iter()
        .find_map(|p| {
            fs::read_to_string(p)
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        })
}

#[cfg(target_os = "linux")]
struct Transport<'a> {
    file: fs::File,
    stop: &'a AtomicBool,
    deadline: std::time::Instant,
}
#[cfg(target_os = "linux")]
impl<'a> Transport<'a> {
    fn open(name: &str, stop: &'a AtomicBool) -> Result<Self, String> {
        use std::os::unix::fs::OpenOptionsExt;
        let rm = format!(
            "/dev/tpmrm{}",
            name.strip_prefix("tpm").ok_or("TPM 设备名无效")?
        );
        let open = |path| {
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(path)
        };
        let file = match open(&rm) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                open(&format!("/dev/{name}")).map_err(|e| format!("无法打开 /dev/{name}：{e}"))?
            }
            Err(error) => return Err(format!("无法打开 {rm}：{error}")),
        };
        Ok(Self {
            file,
            stop,
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(5),
        })
    }
    fn wait(&self, events: i16) -> Result<(), String> {
        use std::os::fd::AsRawFd;
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err("查询已取消".into());
            }
            if std::time::Instant::now() >= self.deadline {
                return Err("TPM 查询超过 5 秒".into());
            }
            let mut fd = libc::pollfd {
                fd: self.file.as_raw_fd(),
                events,
                revents: 0,
            };
            // SAFETY: poll receives a live descriptor and one writable pollfd.
            let result = unsafe { libc::poll(&mut fd, 1, 100) };
            if result < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error.to_string());
            }
            if fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                return Err("TPM 设备不可用".into());
            }
            if fd.revents & events != 0 {
                return Ok(());
            }
        }
    }
    fn submit(&mut self, command: &[u8]) -> Result<Vec<u8>, String> {
        use std::io::{ErrorKind, Read, Write};
        loop {
            self.wait(libc::POLLOUT)?;
            match self.file.write(command) {
                Ok(n) if n == command.len() => break,
                Ok(_) => return Err("TPM 命令未完整提交".into()),
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
                {
                    continue;
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        let mut bytes = vec![0; 4096];
        loop {
            self.wait(libc::POLLIN)?;
            match self.file.read(&mut bytes) {
                Ok(n) => {
                    bytes.truncate(n);
                    return Ok(bytes);
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) =>
                {
                    continue;
                }
                Err(error) => return Err(error.to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sysfs_versions_missing_fields_and_multiple_devices_are_independent() {
        let root = std::env::temp_dir().join(format!(
            "ltaskmgr-tpm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("tpm0/device")).unwrap();
        fs::create_dir_all(root.join("tpm1/device")).unwrap();
        fs::write(root.join("tpm0/tpm_version_major"), "2\n").unwrap();
        fs::write(root.join("tpm1/device/tpm_version_major"), "1\n").unwrap();
        fs::write(root.join("tpm1/device/enabled"), "0\n").unwrap();
        fs::write(
            root.join("tpm1/device/caps"),
            "Manufacturer: 0x49465800\nFirmware version: 5.62\n",
        )
        .unwrap();
        let report = discover(&root, &AtomicBool::new(false), |_, _, device| {
            device.notes.push("fixture: denied".into())
        })
        .unwrap();
        assert_eq!(report.devices.len(), 2);
        assert_eq!(report.devices[0].get("TPM 版本"), Some("2.0"));
        assert_eq!(report.devices[1].get("已启用（sysfs）"), Some("否"));
        assert_eq!(report.devices[0].get("已启用（sysfs）"), None);
        assert_eq!(
            report.devices[1].get("Firmware version（sysfs）"),
            Some("5.62")
        );
        assert!(
            report
                .devices
                .iter()
                .all(|d| d.notes[0] == "fixture: denied")
        );
        // Only remove files/directories created by this fixture, never a recursive target.
        for name in [
            "tpm0/tpm_version_major",
            "tpm1/device/tpm_version_major",
            "tpm1/device/enabled",
            "tpm1/device/caps",
        ] {
            fs::remove_file(root.join(name)).unwrap();
        }
        for name in ["tpm0/device", "tpm1/device", "tpm0", "tpm1"] {
            fs::remove_dir(root.join(name)).unwrap();
        }
        fs::remove_dir(&root).unwrap();
        assert!(
            discover(&root, &AtomicBool::new(false), |_, _, _| panic!())
                .unwrap()
                .devices
                .is_empty()
        );
    }
}
