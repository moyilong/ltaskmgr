use std::process::Command;

#[test]
fn help_and_invalid_args_do_not_enter_raw_mode() {
    let help = Command::new(env!("CARGO_BIN_EXE_ltaskmgr"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--snapshot"));
    assert!(String::from_utf8_lossy(&help.stdout).contains("--jsonl"));
    assert!(!String::from_utf8_lossy(&help.stdout).contains("ltaskmgr pack"));
    for command in ["pack", "publish", "install", "update", "--package-help"] {
        let output = Command::new(env!("CARGO_BIN_EXE_ltaskmgr"))
            .arg(command)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{command}");
    }
    assert!(!help.stdout.contains(&0x1b));
    let bad = Command::new(env!("CARGO_BIN_EXE_ltaskmgr"))
        .args(["--interval", "0"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(!bad.stderr.is_empty());
}

#[test]
fn s3_copy_help_lists_native_options_without_contacting_s3() {
    let help = Command::new(env!("CARGO_BIN_EXE_ltaskmgr"))
        .args(["s3-cp", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).unwrap();
    for item in [
        "--recursive",
        "--region",
        "--profile",
        "--endpoint-url",
        "<SOURCE>",
        "<TARGET>",
    ] {
        assert!(text.contains(item), "missing {item}");
    }
    assert!(text.contains("无需 AWS CLI"));
    assert!(help.stderr.is_empty());
    let invalid = Command::new(env!("CARGO_BIN_EXE_ltaskmgr"))
        .args(["s3-cp", "file"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
}

#[test]
fn jsonl_stream_has_one_complete_snapshot_per_line() {
    let output = Command::new(env!("CARGO_BIN_EXE_ltaskmgr"))
        .args(["--jsonl", "--interval", "500", "--count", "2"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains('\x1b'));
    assert!(text.ends_with('\n'));
    let samples: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(samples.len(), 2);
    for sample in &samples {
        assert_eq!(sample["schema_version"], 1);
        assert!(sample["elapsed_ms"].as_f64().unwrap() >= 400.0);
        assert!(sample["memory"]["total_bytes"].as_u64().unwrap() > 0);
        for key in ["processes", "networks", "disks", "gpus", "sensors"] {
            assert!(sample[key].is_array(), "{key}");
        }
        assert!(sample["cpu"]["instruction_sets"].is_array());
        assert!(sample["smart"]["loading"].is_boolean());
        assert!(sample["buses"]["devices"].is_array());
    }
    assert!(samples[1]["timestamp_unix_ms"].as_u64() > samples[0]["timestamp_unix_ms"].as_u64());
}

#[test]
fn jsonl_rejects_invalid_count_and_conflicting_modes() {
    for args in [
        vec!["--count", "1"],
        vec!["--jsonl", "--count", "0"],
        vec!["--jsonl", "--count", "bad"],
        vec!["--jsonl", "--count"],
        vec!["--jsonl", "--snapshot"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_ltaskmgr"))
            .args(&args)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}

#[test]
fn snapshot_works_without_an_interactive_terminal() {
    let output = Command::new(env!("CARGO_BIN_EXE_ltaskmgr"))
        .args(["--snapshot", "--interval", "500"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    // Headless runners may have no GPU; the UI intentionally hides that section.
    for heading in ["CPU", "内存", "磁盘", "传感器"] {
        assert!(text.contains(heading), "missing {heading}");
    }
    assert!(!text.contains('\x1b'));
}
