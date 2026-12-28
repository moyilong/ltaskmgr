use crate::model::Sensor;
use std::{collections::HashMap, fs, path::Path};

fn number(path: &Path) -> Option<f64> {
    let number = fs::read_to_string(path).ok()?.trim().parse::<f64>().ok()?;
    number.is_finite().then_some(number)
}

fn label(path: &Path, fallback: &str) -> String {
    fs::read_to_string(path)
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|_| fallback.to_owned())
}

pub fn hwmon(root: &Path) -> Vec<Sensor> {
    let mut sensors = Vec::new();
    let Ok(chips) = fs::read_dir(root) else {
        return sensors;
    };
    for chip in chips.flatten() {
        let path = chip.path();
        let id = chip.file_name().to_string_lossy().into_owned();
        if !id.starts_with("hwmon") {
            continue;
        }
        let name = label(&path.join("name"), &id);
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let filename = entry.file_name().to_string_lossy().into_owned();
            let Some(stem) = filename.strip_suffix("_input") else {
                continue;
            };
            let Some(value) = number(&entry.path()) else {
                continue;
            };
            let kind = [
                ("temp", "温度", "°C", 1000.0),
                ("in", "电压", "V", 1000.0),
                ("curr", "电流", "A", 1000.0),
                ("power", "功率", "W", 1_000_000.0),
                ("fan", "风扇", "RPM", 1.0),
            ]
            .into_iter()
            .find(|(prefix, _, _, _)| {
                stem.strip_prefix(prefix).is_some_and(|index| {
                    !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit())
                })
            });
            let Some((_, kind, unit, scale)) = kind else {
                continue;
            };
            let sensor_label = label(&path.join(format!("{stem}_label")), stem);
            let limit = number(&path.join(format!("{stem}_crit")))
                .or_else(|| number(&path.join(format!("{stem}_max"))))
                .map(|v| v / scale);
            sensors.push(Sensor {
                name: format!("{name}/{id} · {sensor_label}"),
                kind,
                value: value / scale,
                unit,
                limit,
            });
        }
    }
    sensors.sort_by(|a, b| a.name.cmp(&b.name));
    sensors
}

pub fn parse_diskstats(text: &str) -> HashMap<String, u64> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            Some((fields.get(2)?.to_string(), fields.get(12)?.parse().ok()?))
        })
        .collect()
}

pub fn disk_busy_counters() -> HashMap<String, u64> {
    if cfg!(target_os = "linux") {
        fs::read_to_string("/proc/diskstats")
            .map(|s| parse_diskstats(&s))
            .unwrap_or_default()
    } else {
        HashMap::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diskstats_field_and_invalid_lines() {
        let counters = parse_diskstats("8 0 sda 1 2 3 4 5 6 7 8 9 123 456\ninvalid\n");
        assert_eq!(counters.get("sda"), Some(&123));
        assert_eq!(counters.len(), 1);
    }
    #[test]
    fn hwmon_units_and_missing_values() {
        let root = std::env::temp_dir().join(format!("ltaskmgr-test-{}", std::process::id()));
        let chip = root.join("hwmon0");
        fs::create_dir_all(&chip).unwrap();
        for (name, value) in [
            ("name", "test"),
            ("temp1_input", "62500"),
            ("temp1_crit", "95000"),
            ("in0_input", "12100"),
            ("curr1_input", "2500"),
            ("power1_input", "65000000"),
            ("fan1_input", "1200"),
            ("temp2_input", "NaN"),
        ] {
            fs::write(chip.join(name), value).unwrap();
        }
        let sensors = hwmon(&root);
        assert_eq!(sensors.len(), 5);
        for (kind, value) in [
            ("温度", 62.5),
            ("电压", 12.1),
            ("电流", 2.5),
            ("功率", 65.0),
            ("风扇", 1200.0),
        ] {
            assert_eq!(
                sensors.iter().find(|s| s.kind == kind).unwrap().value,
                value
            );
        }
        assert_eq!(
            sensors.iter().find(|s| s.kind == "温度").unwrap().limit,
            Some(95.0)
        );
        fs::remove_dir_all(root).unwrap();
    }
}
