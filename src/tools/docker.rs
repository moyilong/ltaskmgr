//! Read-only Docker container inventory and one-shot resource usage.
use super::command;
use serde_json::Value;
use std::{path::Path, sync::atomic::AtomicBool};

pub fn detect() -> Option<std::path::PathBuf> {
    command::find("docker")
}

pub struct Report {
    pub containers: Vec<Container>,
    pub note: Option<String>,
}

pub struct Container {
    pub name: String,
    pub state: String,
    pub project: Option<String>,
    pub networks: Vec<String>,
    pub volumes: Vec<String>,
    pub cpu: Option<String>,
    pub memory: Option<String>,
}

fn run(path: &Path, args: &[&str], stop: &AtomicBool) -> Result<String, String> {
    let output = command::command(path, args, stop)?;
    if output.success {
        Ok(output.stdout)
    } else {
        Err(format!("docker {}：{}", args[0], output.stderr.trim()))
    }
}

pub fn read(path: &Path, stop: &AtomicBool) -> Result<Report, String> {
    let ids = run(path, &["ps", "-aq", "--no-trunc"], stop)?;
    let ids: Vec<_> = ids.lines().filter(|id| !id.trim().is_empty()).collect();
    if ids.is_empty() {
        return Ok(Report {
            containers: Vec::new(),
            note: None,
        });
    }
    let mut args = vec!["inspect"];
    args.extend(ids.iter().copied());
    let inspect = run(path, &args, stop)?;
    let values: Vec<Value> =
        serde_json::from_str(&inspect).map_err(|e| format!("无法解析 docker inspect 输出：{e}"))?;
    let stats = run(
        path,
        &["stats", "--all", "--no-stream", "--format", "{{json .}}"],
        stop,
    );
    Ok(parse(values, stats))
}

fn parse(values: Vec<Value>, stats: Result<String, String>) -> Report {
    let note = stats.as_ref().err().cloned();
    let samples: Vec<Value> = stats
        .ok()
        .into_iter()
        .flat_map(|text| {
            text.lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect::<Vec<_>>()
        })
        .collect();
    let containers = values
        .into_iter()
        .map(|value| {
            let id = string(&value, "/Id").unwrap_or_default();
            let name = string(&value, "/Name")
                .unwrap_or("未知")
                .trim_start_matches('/')
                .to_owned();
            let sample = samples.iter().find(|sample| {
                let sid = string(sample, "/ID").unwrap_or_default();
                !sid.is_empty() && id.starts_with(sid)
            });
            let mut networks: Vec<_> = value
                .pointer("/NetworkSettings/Networks")
                .and_then(Value::as_object)
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            networks.sort();
            let mut volumes: Vec<_> = value
                .pointer("/Mounts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|mount| mount.pointer("/Type").and_then(Value::as_str) == Some("volume"))
                .map(|mount| {
                    let source = string(mount, "/Name").unwrap_or("未知");
                    let destination = string(mount, "/Destination").unwrap_or("未知");
                    format!("{source} → {destination}")
                })
                .collect();
            volumes.sort();
            Container {
                name,
                state: string(&value, "/State/Status").unwrap_or("未知").to_owned(),
                project: string(&value, "/Config/Labels/com.docker.compose.project")
                    .map(str::to_owned),
                networks,
                volumes,
                cpu: sample
                    .and_then(|v| string(v, "/CPUPerc"))
                    .map(str::to_owned),
                memory: sample
                    .and_then(|v| string(v, "/MemUsage"))
                    .map(str::to_owned),
            }
        })
        .collect();
    Report { containers, note }
}

fn string<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_network_volume_and_stats() {
        let inspect = serde_json::json!({"Id":"abcdef123456", "Name":"/web", "State":{"Status":"running"},
            "Config":{"Labels":{"com.docker.compose.project":"site"}},
            "NetworkSettings":{"Networks":{"site_default":{}}},
            "Mounts":[{"Type":"volume","Name":"site_data","Destination":"/data"},
                      {"Type":"bind","Source":"/host","Destination":"/host"}]});
        let report = parse(
            vec![inspect],
            Ok(
                "{\"ID\":\"abcdef123456\",\"CPUPerc\":\"1.2%\",\"MemUsage\":\"10MiB / 1GiB\"}"
                    .into(),
            ),
        );
        let c = &report.containers[0];
        assert_eq!(c.project.as_deref(), Some("site"));
        assert_eq!(c.networks, ["site_default"]);
        assert_eq!(c.volumes, ["site_data → /data"]);
        assert_eq!(c.cpu.as_deref(), Some("1.2%"));
        assert_eq!(c.memory.as_deref(), Some("10MiB / 1GiB"));
    }
}
