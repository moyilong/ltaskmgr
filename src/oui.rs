use std::{collections::HashMap, path::PathBuf};

pub struct Database(HashMap<(u32, u64), String>);

impl Database {
    pub fn new() -> Self {
        let mut db = Self(HashMap::new());
        // A small offline fallback; a local IEEE/manuf database expands coverage.
        for (prefix, name) in [
            ("000569", "VMware, Inc."),
            ("000C29", "VMware, Inc."),
            ("001C14", "VMware, Inc."),
            ("005056", "VMware, Inc."),
            ("00155D", "Microsoft Corporation"),
            ("001C42", "Parallels, Inc."),
            ("00163E", "Xensource, Inc."),
            ("080027", "PCS Systemtechnik GmbH"),
            ("001B21", "Intel Corporate"),
            ("00E04C", "REALTEK SEMICONDUCTOR CORP."),
        ] {
            db.insert(prefix, name);
        }
        let mut paths: Vec<PathBuf> = [
            "/usr/share/ieee-data/oui.txt",
            "/usr/share/misc/oui.txt",
            "/usr/share/hwdata/oui.txt",
            "/usr/share/wireshark/manuf",
            "/usr/share/nmap/nmap-mac-prefixes",
        ]
        .map(PathBuf::from)
        .into();
        if let Ok(exe) = std::env::current_exe()
            && let Some(parent) = exe.parent()
        {
            paths.extend(["oui.txt", "oui.csv", "manuf"].map(|name| parent.join(name)));
        }
        if let Some(path) = std::env::var_os("LTASKMGR_OUI_DB") {
            paths.push(path.into());
        }
        for path in paths {
            if std::fs::metadata(&path).is_ok_and(|m| m.len() <= 16 * 1024 * 1024)
                && let Ok(text) = std::fs::read_to_string(path)
            {
                db.parse(&text);
            }
        }
        db
    }

    fn insert(&mut self, prefix: &str, name: &str) {
        let (prefix, specified) = prefix
            .split_once('/')
            .map_or((prefix, None), |(p, n)| (p, n.parse::<u32>().ok()));
        let hex: String = prefix.chars().filter(|c| !matches!(c, ':' | '-')).collect();
        if !(6..=12).contains(&hex.len()) {
            return;
        }
        let bits = specified.unwrap_or(hex.len() as u32 * 4);
        if !matches!(bits, 24 | 28 | 36) || hex.len() * 4 < bits as usize || name.trim().is_empty()
        {
            return;
        }
        if let Ok(mut value) = u64::from_str_radix(&hex, 16) {
            value >>= hex.len() * 4 - bits as usize;
            self.0.insert((bits, value), name.trim().into());
        }
    }

    fn parse(&mut self, text: &str) {
        for line in text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            if line.starts_with("MA-L,") || line.starts_with("MA-M,") || line.starts_with("MA-S,") {
                let columns = csv_columns(line);
                if columns.len() >= 3 {
                    self.insert(&columns[1], &columns[2]);
                }
            } else if let Some((prefix, name)) = line.split_once("(hex)") {
                self.insert(prefix.trim(), name);
            } else if let Some(index) = line.find(char::is_whitespace) {
                let (prefix, name) = line.split_at(index);
                let name = name.trim();
                if !name.starts_with("(base 16)") {
                    // manuf separates abbreviated and full names with tabs.
                    let parts: Vec<_> = name.split('\t').filter(|s| !s.trim().is_empty()).collect();
                    self.insert(prefix, parts.last().copied().unwrap_or(name));
                }
            }
        }
    }

    pub fn vendor(&self, mac: [u8; 6]) -> String {
        if mac == [0; 6] {
            return "未知".into();
        }
        if mac[0] & 1 != 0 {
            return "组播地址".into();
        }
        if mac[0] & 2 != 0 {
            return "本地管理 / 随机 MAC".into();
        }
        let value = mac.into_iter().fold(0u64, |n, byte| (n << 8) | byte as u64);
        for bits in [36, 28, 24] {
            if let Some(name) = self.0.get(&(bits, value >> (48 - bits))) {
                return name.clone();
            }
        }
        "未知".into()
    }
}

fn csv_columns(line: &str) -> Vec<String> {
    let mut columns = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                current.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => columns.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    columns.push(current);
    columns
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn longest_ieee_prefix_wins_and_local_addresses_are_not_attributed() {
        let mut db = Database(HashMap::new());
        db.parse("MA-L,001122,Wide Vendor,address\nMA-M,0011223,\"Small, Inc.\",address\nMA-S,001122334,Smallest,address\n");
        assert_eq!(db.vendor([0, 0x11, 0x22, 0x33, 0x44, 0x55]), "Smallest");
        assert_eq!(db.vendor([0, 0x11, 0x22, 0x35, 0, 0]), "Small, Inc.");
        assert_eq!(db.vendor([0, 0x11, 0x22, 0x40, 0, 0]), "Wide Vendor");
        assert_eq!(
            db.vendor([2, 0x11, 0x22, 0x33, 0, 0]),
            "本地管理 / 随机 MAC"
        );
        assert_eq!(db.vendor([0; 6]), "未知");
        db.parse("00-50-56 (hex) VMware, Inc.\n00:15:5d\tMicrosoft\tMicrosoft Corporation\n");
        assert_eq!(db.vendor([0, 0x50, 0x56, 1, 2, 3]), "VMware, Inc.");
        assert_eq!(db.vendor([0, 0x15, 0x5d, 1, 2, 3]), "Microsoft Corporation");
    }
}
