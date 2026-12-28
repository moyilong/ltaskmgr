use std::process::Command;

#[test]
fn help_and_invalid_args_do_not_enter_raw_mode() {
    let help = Command::new(env!("CARGO_BIN_EXE_ltaskmgr"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--snapshot"));
    assert!(!help.stdout.contains(&0x1b));
    let bad = Command::new(env!("CARGO_BIN_EXE_ltaskmgr"))
        .args(["--interval", "0"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(!bad.stderr.is_empty());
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
    for heading in ["CPU", "内存", "GPU", "磁盘", "传感器"] {
        assert!(text.contains(heading), "missing {heading}");
    }
    assert!(!text.contains('\x1b'));
}
