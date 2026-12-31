use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const DATABASES: [(&str, &str); 5] = [
    ("pci.ids", "https://pci-ids.ucw.cz/v2.2/pci.ids"),
    (
        "usb.ids",
        "https://raw.githubusercontent.com/vcrhonek/hwdata/master/usb.ids",
    ),
    ("oui.csv", "https://standards-oui.ieee.org/oui/oui.csv"),
    ("mam.csv", "https://standards-oui.ieee.org/oui28/mam.csv"),
    (
        "oui36.csv",
        "https://standards-oui.ieee.org/oui36/oui36.csv",
    ),
];

fn download_ids(output: &Path) {
    println!("cargo:rerun-if-env-changed=LTASKMGR_IDS_DIR");
    let source = env::var_os("LTASKMGR_IDS_DIR").map(PathBuf::from);
    for (name, url) in DATABASES {
        let destination = output.join(name);
        if let Some(source) = &source {
            let path = source.join(name);
            println!("cargo:rerun-if-changed={}", path.display());
            fs::copy(&path, &destination)
                .unwrap_or_else(|error| panic!("cannot copy {}: {error}", path.display()));
        } else {
            let _ = fs::remove_file(&destination);
            let status = Command::new("curl")
                .args([
                    "--fail",
                    "--location",
                    "--silent",
                    "--show-error",
                    "--retry",
                    "3",
                    "--continue-at",
                    "-",
                    "--max-time",
                    "180",
                    "--output",
                ])
                .arg(&destination)
                .arg(url)
                .status()
                .unwrap_or_else(|error| panic!("cannot run curl for {url}: {error}"));
            assert!(
                status.success(),
                "cannot download {url}: curl exited with {status}"
            );
        }
        let data = fs::read(&destination).expect("downloaded IDs database must be readable");
        let text = std::str::from_utf8(&data).expect("IDs database must be UTF-8");
        let expected = if name.ends_with(".csv") {
            "Registry,Assignment,Organization Name"
        } else {
            "\t"
        };
        assert!(
            data.len() > 1000 && text.contains(expected),
            "invalid IDs database: {name}"
        );
    }
}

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
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    download_ids(&out);
    println!("cargo:rerun-if-changed=src/smart/macos_bridge.c");
    println!("cargo:rerun-if-changed=src/smart/macos_nvme_compat.h");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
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
