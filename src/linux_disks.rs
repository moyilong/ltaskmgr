use crate::model::{Disk, rate};
use std::{collections::HashMap, time::Duration};

#[derive(Clone, Debug)]
struct Counters {
    device: String,
    name: String,
    read: u64,
    written: u64,
    read_ops: u64,
    write_ops: u64,
    busy: u64,
}

fn diskstats(text: &str) -> Vec<Counters> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<_> = line.split_whitespace().collect();
            let major: u32 = f.first()?.parse().ok()?;
            let minor: u32 = f.get(1)?.parse().ok()?;
            let name = *f.get(2)?;
            if name.contains('/') || name == "." || name == ".." {
                return None;
            }
            Some(Counters {
                device: format!("{major}:{minor}"),
                name: name.into(),
                // Linux diskstats sectors are always 512 bytes, including 4Kn disks.
                read: f.get(5)?.parse::<u64>().ok()?.checked_mul(512)?,
                written: f.get(9)?.parse::<u64>().ok()?.checked_mul(512)?,
                read_ops: f.get(3)?.parse().ok()?,
                write_ops: f.get(7)?.parse().ok()?,
                busy: f.get(12)?.parse().ok()?,
            })
        })
        .collect()
}

#[derive(Debug)]
struct Mount {
    device: String,
    path: String,
    #[cfg(target_os = "linux")]
    source: String,
}

fn unescape(text: &str) -> String {
    // mountinfo escapes whitespace/backslashes in octal. Decode once so a
    // literal "\134040" remains "\040" instead of becoming a space.
    let mut out = Vec::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && let Some(digits) = bytes.get(i + 1..i + 4)
            && digits.iter().all(|b| (b'0'..=b'7').contains(b))
        {
            let value = (digits[0] - b'0') as u16 * 64
                + (digits[1] - b'0') as u16 * 8
                + (digits[2] - b'0') as u16;
            if let Ok(value) = u8::try_from(value) {
                out.push(value);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn mountinfo(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            let (left, right) = line.split_once(" - ")?;
            let f: Vec<_> = left.split_whitespace().collect();
            let _source = right.split_whitespace().nth(1)?;
            let (major, minor) = f.get(2)?.split_once(':')?;
            let major: u32 = major.parse().ok()?;
            let minor: u32 = minor.parse().ok()?;
            Some(Mount {
                device: format!("{major}:{minor}"),
                path: unescape(f.get(4)?),
                #[cfg(target_os = "linux")]
                source: unescape(_source),
            })
        })
        .collect()
}

fn make_disk(
    current: &Counters,
    previous: Option<&Counters>,
    id: String,
    capacity: Option<u64>,
    mounts: &[Mount],
    elapsed: Duration,
    mut filesystem: impl FnMut(&str) -> Option<(u64, u64)>,
) -> Disk {
    let mut paths: Vec<_> = mounts
        .iter()
        .filter(|m| m.device == current.device)
        .map(|m| m.path.as_str())
        .collect();
    paths.sort_unstable();
    paths.dedup();
    let usage = paths.iter().find_map(|path| filesystem(path));
    let delta = |now: u64, before: Option<u64>| {
        before
            .filter(|&before| now >= before)
            .map(|before| rate(now, before, elapsed))
    };
    Disk {
        id,
        name: format!("/dev/{}", current.name),
        mount: paths.join(", "),
        capacity,
        filesystem: usage,
        read: delta(current.read, previous.map(|p| p.read)),
        write: delta(current.written, previous.map(|p| p.written)),
        read_iops: delta(current.read_ops, previous.map(|p| p.read_ops)),
        write_iops: delta(current.write_ops, previous.map(|p| p.write_ops)),
        busy: delta(current.busy, previous.map(|p| p.busy)).map(|v| (v / 10.0).clamp(0.0, 100.0)),
    }
}

#[cfg(target_os = "linux")]
mod live {
    use super::*;
    use std::{
        ffi::CString,
        fs,
        mem::MaybeUninit,
        os::unix::fs::{FileTypeExt, MetadataExt},
        path::Path,
        time::Instant,
    };

    fn number(path: &Path) -> Option<u64> {
        fs::read_to_string(path).ok()?.trim().parse().ok()
    }

    fn devices() -> Vec<(String, Counters, Option<u64>)> {
        diskstats(&fs::read_to_string("/proc/diskstats").unwrap_or_default())
            .into_iter()
            .filter_map(|c| {
                let sys = Path::new("/sys/dev/block").join(&c.device);
                if !sys.exists() {
                    return None;
                }
                let capacity = number(&sys.join("size")).and_then(|n| n.checked_mul(512));
                if capacity == Some(0)
                    && c.name.strip_prefix("loop").is_some_and(|index| {
                        !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit())
                    })
                {
                    return None;
                }
                let sequence = number(&sys.join("diskseq")).or_else(|| {
                    fs::canonicalize(&sys)
                        .ok()
                        .and_then(|p| number(&p.parent()?.join("diskseq")))
                });
                let id = format!("block:{}:{}:{}", c.device, c.name, sequence.unwrap_or(0));
                Some((id, c, capacity))
            })
            .collect()
    }

    fn mounts() -> Vec<Mount> {
        let mut mounts = mountinfo(&fs::read_to_string("/proc/self/mountinfo").unwrap_or_default());
        for mount in &mut mounts {
            // btrfs can report an anonymous superblock major:minor; resolving
            // its source also handles /dev/mapper and /dev/disk/by-* aliases.
            if mount.source.starts_with("/dev/")
                && let Ok(metadata) = fs::metadata(&mount.source)
                && metadata.file_type().is_block_device()
            {
                mount.device = format!(
                    "{}:{}",
                    libc::major(metadata.rdev()),
                    libc::minor(metadata.rdev()),
                );
            }
        }
        mounts
    }

    // libc field widths vary between 32-bit and 64-bit Linux.
    #[allow(clippy::useless_conversion)]
    fn filesystem(path: &str) -> Option<(u64, u64)> {
        let path = CString::new(path).ok()?;
        let mut value = MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: path is NUL terminated; value points to writable statvfs
        // storage and is only read after statvfs has initialized it.
        if unsafe { libc::statvfs(path.as_ptr(), value.as_mut_ptr()) } != 0 {
            return None;
        }
        let value = unsafe { value.assume_init() };
        let block = u64::from(value.f_frsize);
        Some((
            u64::from(value.f_blocks).checked_mul(block)?,
            u64::from(value.f_bavail).checked_mul(block)?,
        ))
    }

    pub struct Collector {
        previous: HashMap<String, Counters>,
        previous_at: Instant,
    }

    impl Collector {
        pub fn new() -> Self {
            Self {
                previous: devices().into_iter().map(|(id, c, _)| (id, c)).collect(),
                previous_at: Instant::now(),
            }
        }

        pub fn sample(&mut self) -> Vec<Disk> {
            let mounts = mounts();
            let samples = devices();
            let now = Instant::now();
            let elapsed = now.duration_since(self.previous_at);
            let mut next = HashMap::new();
            let mut disks = Vec::new();
            for (id, c, capacity) in samples {
                disks.push(make_disk(
                    &c,
                    self.previous.get(&id),
                    id.clone(),
                    capacity,
                    &mounts,
                    elapsed,
                    filesystem,
                ));
                next.insert(id, c);
            }
            self.previous = next;
            self.previous_at = now;
            disks
        }
    }
}

#[cfg(target_os = "linux")]
pub use live::Collector;

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTS: &str = concat!(
        "21 1 253:0 / / rw - ext4 /dev/mapper/root rw\n",
        "22 1 253:0 /home /bind\\040home rw - ext4 /dev/dm-0 rw\n",
        "23 1 253:0 /home /bind\\040home rw - ext4 /dev/dm-0 rw\n",
        "24 1 259:1 / /data rw shared:1 - ext4 /dev/nvme0n1p1 rw\n",
        "25 1 0:32 / /tmp rw - tmpfs tmpfs rw\n",
        "bad\n",
    );

    #[test]
    fn device_identity_unifies_aliases_and_bind_mounts() {
        let before = diskstats("253 0 dm-0 1 0 100 1 2 0 200 1 0 100 0").remove(0);
        let now = diskstats("253 0 dm-0 2 0 104 1 3 0 208 1 0 150 0").remove(0);
        let disk = make_disk(
            &now,
            Some(&before),
            "block:253:0".into(),
            Some(1_000_000),
            &mountinfo(MOUNTS),
            Duration::from_secs(2),
            |_| Some((1000, 400)),
        );
        assert_eq!(disk.name, "/dev/dm-0");
        assert_eq!(disk.mount, "/, /bind home");
        assert_eq!(disk.filesystem, Some((1000, 400)));
        assert_eq!(disk.read, Some(1024.0));
        assert_eq!(disk.write, Some(2048.0));
        assert_eq!(disk.read_iops, Some(0.5));
        assert_eq!(disk.write_iops, Some(0.5));
        assert_eq!(disk.busy, Some(2.5));
        // Mount changes don't reset the device's identity or double its rates.
        let other = make_disk(
            &now,
            Some(&before),
            disk.id.clone(),
            disk.capacity,
            &mountinfo("1 0 253:0 / /new rw - ext4 /dev/mapper/root rw"),
            Duration::from_secs(2),
            |_| Some((1000, 400)),
        );
        assert_eq!(disk.id, other.id);
        assert_eq!(disk.read, other.read);
    }

    #[test]
    fn sata_nvme_and_partitions_are_distinct_even_when_unmounted() {
        let counters = diskstats(concat!(
            "8 0 sda 1 0 4 0 1 0 8 0 0 10 0\n",
            "8 1 sda1 1 0 4 0 1 0 8 0 0 10 0\n",
            "259 0 nvme0n1 1 0 4 0 1 0 8 0 0 10 0\n",
            "259 1 nvme0n1p1 1 0 4 0 1 0 8 0 0 10 0\n",
            "invalid\n",
        ));
        let devices: HashMap<_, _> = counters.iter().map(|c| (&c.device, c)).collect();
        assert_eq!(devices.len(), 4);
        let disk = make_disk(
            &counters[0],
            None,
            counters[0].device.clone(),
            Some(1024),
            &mountinfo(MOUNTS),
            Duration::from_secs(1),
            |_| panic!("not mounted"),
        );
        assert_eq!(disk.capacity, Some(1024));
        assert_eq!(disk.filesystem, None);
        assert!(disk.mount.is_empty());
        assert_eq!(disk.read, None);
        assert_eq!(disk.read_iops, None);
        assert_eq!(disk.busy, None);
    }

    #[test]
    fn reset_counters_are_missing_instead_of_spiking() {
        let before = diskstats("8 0 sda 1 0 100 0 1 0 100 0 0 100 0").remove(0);
        let now = diskstats("8 0 sda 0 0 1 0 0 0 1 0 0 1 0").remove(0);
        let disk = make_disk(
            &now,
            Some(&before),
            now.device.clone(),
            None,
            &[],
            Duration::from_secs(1),
            |_| None,
        );
        assert_eq!((disk.read, disk.write, disk.busy), (None, None, None));
        assert_eq!(disk.read_iops, None);
    }

    #[test]
    fn mountinfo_escape_sequences_are_decoded_once() {
        assert_eq!(unescape(r"/a\040b\011c\134040"), "/a b\tc\\040");
        assert_eq!(unescape("/中文"), "/中文");
        assert_eq!(mountinfo(MOUNTS).len(), 5);
    }
}
