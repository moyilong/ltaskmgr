//! Versioned JSON wire format shared by the CLI and dynamic library.
use crate::{model::Snapshot, smart::Health};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Serializes a collected snapshot. Units are part of field names where practical.
pub fn snapshot(data: &Snapshot, elapsed: Duration) -> Value {
    let cpu = &data.cpu_info;
    json!({
        "schema_version": 1,
        "application_version": env!("CARGO_PKG_VERSION"),
        "platform": std::env::consts::OS,
        "timestamp_unix_ms": SystemTime::now().duration_since(UNIX_EPOCH)
            .ok().map(|d| d.as_millis() as u64),
        "elapsed_ms": elapsed.as_secs_f64() * 1000.0,
        "cpu": {
            "usage_percent": data.cpu,
            "cores_usage_percent": data.cores,
            "brand": cpu.brand,
            "vendor": cpu.vendor,
            "architecture": cpu.architecture,
            "physical_cores": cpu.physical_cores,
            "logical_cores": cpu.logical_cores,
            "base_frequency_mhz": cpu.base_mhz,
            "maximum_frequency_mhz": cpu.maximum_mhz,
            "signature": cpu.signature,
            "frequencies": cpu.frequencies.iter().map(|(name, frequency)| json!({
                "name": name, "frequency_mhz": (*frequency > 0).then_some(*frequency)
            })).collect::<Vec<_>>(),
            "instruction_sets": cpu.features.iter().map(|(name, supported)| json!({
                "name": name, "supported": supported
            })).collect::<Vec<_>>(),
            "vulnerabilities": cpu.vulnerabilities.iter().map(|(name, status)| json!({
                "name": name, "status": status
            })).collect::<Vec<_>>()
        },
        "memory": {
            "used_bytes": data.memory_used,
            "total_bytes": data.memory_total,
            "available_bytes": data.memory_total.saturating_sub(data.memory_used),
            "swap_used_bytes": data.swap_used,
            "swap_total_bytes": data.swap_total,
            "modules": data.memory_modules.iter().map(|m| json!({
                "name": m.name,
                "part_number": m.part_number,
                "speed": (!m.speed.is_empty()).then_some(&m.speed),
                "capacity_bytes": m.capacity
            })).collect::<Vec<_>>()
        },
        "processes": data.processes.iter().map(|p| json!({
            "pid": p.identity.pid, "start_time_unix_seconds": p.identity.start,
            "name": p.name, "user": p.user, "status": p.status, "command": p.command,
            "cpu_usage_percent": p.cpu, "memory_bytes": p.memory
        })).collect::<Vec<_>>(),
        "networks": data.networks.iter().map(|n| json!({
            "name": n.name, "mac": (n.mac != "N/A").then_some(&n.mac),
            "ips": n.ips, "vendor": n.vendor,
            "receive_link_bits_per_second": n.receive_link,
            "transmit_link_bits_per_second": n.transmit_link,
            "rx_bytes_per_second": n.recv, "tx_bytes_per_second": n.sent
        })).collect::<Vec<_>>(),
        "disks": data.disks.iter().map(|d| json!({
            "id": d.id, "name": d.name, "mount": d.mount,
            "capacity_bytes": d.capacity,
            "filesystem": d.filesystem.map(|(total, available)| json!({
                "total_bytes": total, "available_bytes": available
            })),
            "read_bytes_per_second": d.read, "write_bytes_per_second": d.write,
            "busy_percent": d.busy, "idle_percent": d.busy.map(|v| (100.0 - v).clamp(0.0, 100.0))
        })).collect::<Vec<_>>(),
        "gpus": data.gpus.iter().map(|g| json!({
            "id": g.id, "name": g.name, "usage_percent": g.usage,
            "memory_used_bytes": g.used, "memory_total_bytes": g.total,
            "temperature_celsius": g.temperature,
            "default_adapter": g.default_adapter, "discrete": g.discrete
        })).collect::<Vec<_>>(),
        "sensors": data.sensors.iter().map(|s| json!({
            "name": s.name, "kind": s.kind, "value": s.value, "unit": s.unit, "limit": s.limit
        })).collect::<Vec<_>>(),
        "smart": {
            "loading": data.smart.loading, "message": data.smart.message,
            "devices": data.smart.devices.iter().map(|d| json!({
                "path": d.path, "model": d.model, "serial": d.serial, "protocol": d.protocol,
                "health": match d.health {
                    Health::Passed => "passed", Health::Warning => "warning",
                    Health::Failed => "failed", Health::Unknown => "unknown"
                },
                "values": d.values.iter().map(|(name, value)| json!({
                    "name": name, "value": value
                })).collect::<Vec<_>>(),
                "attributes": d.attributes.iter().map(|a| json!({
                    "id": a.id, "name": a.name, "value": a.value, "worst": a.worst,
                    "threshold": a.threshold, "raw": a.raw, "failed": a.failed
                })).collect::<Vec<_>>(),
                "error": d.error
            })).collect::<Vec<_>>()
        },
        "tpm": {
            "devices": data.tpm.devices.iter().map(|device| json!({
                "name": device.name,
                "fields": device.fields.iter().map(|(name, value)| json!({
                    "name": name, "value": value
                })).collect::<Vec<_>>(),
                "notes": device.notes
            })).collect::<Vec<_>>(),
            "notes": data.tpm.notes
        },
        "notes": data.notes,
        "buses": {
            "error": data.buses.error,
            "devices": data.buses.devices.iter().map(|d| json!({
                "id": d.id, "parent_id": d.parent_id, "name": d.name,
                "model": d.model, "hardware_id": d.hardware_id,
                "driver": d.driver, "bus": d.bus, "device_type": d.device_type,
                "pcie_current": d.pcie_current.as_ref().map(pcie_link),
                "pcie_maximum": d.pcie_maximum.as_ref().map(pcie_link)
            })).collect::<Vec<_>>()
        }
    })
}

fn pcie_link(link: &crate::buses::PcieLink) -> Value {
    json!({"generation": link.generation, "speed_gt_per_second": link.speed_gt_per_second, "width": link.width})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Disk, Gpu, Identity, Process};
    use std::time::Instant;

    #[test]
    fn json_preserves_large_integers_nulls_and_escaped_process_text() {
        let command = "程序 \"quoted\"\nsecond line\u{0}";
        let data = Snapshot {
            at: Instant::now(),
            cpu: 0.0,
            cores: vec![],
            cpu_info: Default::default(),
            memory_modules: vec![],
            memory_used: 0,
            memory_total: u64::MAX,
            swap_used: 0,
            swap_total: 0,
            networks: vec![],
            sensors: vec![],
            processes: vec![Process {
                identity: Identity {
                    pid: 42,
                    start: 123,
                },
                name: "程序".into(),
                user: "user".into(),
                status: "Running".into(),
                command: command.into(),
                cpu: 0.0,
                memory: u64::MAX,
            }],
            disks: vec![Disk {
                capacity: Some(u64::MAX),
                ..Default::default()
            }],
            gpus: vec![Gpu::default()],
            notes: vec![],
            smart: Default::default(),
            tpm: Default::default(),
            buses: Default::default(),
        };
        let text = snapshot(&data, Duration::from_millis(500)).to_string();
        assert!(!text.contains(['\n', '\0']));
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["processes"][0]["command"], command);
        assert_eq!(
            parsed["disks"][0]["capacity_bytes"].as_u64(),
            Some(u64::MAX)
        );
        assert_eq!(parsed["memory"]["total_bytes"].as_u64(), Some(u64::MAX));
        assert!(parsed["gpus"][0]["temperature_celsius"].is_null());
        assert!(parsed["disks"][0]["read_bytes_per_second"].is_null());
        assert_eq!(parsed["cpu"]["usage_percent"], 0.0);
    }
}
