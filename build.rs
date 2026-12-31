use std::{
    env,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn run(command: &mut Command) {
    let status = command.status().expect("unable to start macOS C compiler");
    assert!(status.success(), "macOS SMART bridge compilation failed");
}

fn main() {
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let seconds = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before Unix epoch")
                .as_secs()
        });
    let mut remaining = seconds / 86_400;
    let mut year = 1970;
    loop {
        let year_days = if leap(year) { 366 } else { 365 };
        if remaining < year_days {
            break;
        }
        remaining -= year_days;
        year += 1;
    }
    let months = [
        31,
        if leap(year) { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1;
    for length in months {
        if remaining < length {
            break;
        }
        remaining -= length;
        month += 1;
    }
    let time = seconds % 86_400;
    println!(
        "cargo:rustc-env=LTASKMGR_BUILD_TIME_UTC={year:04}-{month:02}-{:02} {:02}:{:02}:{:02} UTC",
        remaining + 1,
        time / 3_600,
        time / 60 % 60,
        time % 60
    );
    println!("cargo:rerun-if-changed=src/smart/macos_bridge.c");
    println!("cargo:rerun-if-changed=src/smart/macos_nvme_compat.h");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let target = env::var("TARGET")
        .expect("TARGET")
        .replace("aarch64", "arm64");
    let object = out.join("macos_smart.o");
    run(Command::new("xcrun")
        .args([
            "clang",
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-Wno-deprecated-declarations",
            "-target",
            &target,
            "-c",
            "src/smart/macos_bridge.c",
            "-o",
        ])
        .arg(&object));
    run(Command::new("xcrun")
        .args(["libtool", "-static", "-o"])
        .arg(out.join("libltaskmgr_macos_smart.a"))
        .arg(object));
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=ltaskmgr_macos_smart");
    println!("cargo:rustc-link-lib=framework=IOKit");
    println!("cargo:rustc-link-lib=framework=CoreFoundation");
}

fn leap(year: u64) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}
