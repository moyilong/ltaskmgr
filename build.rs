use std::{env, path::PathBuf, process::Command};

fn run(command: &mut Command) {
    let status = command.status().expect("unable to start macOS C compiler");
    assert!(status.success(), "macOS SMART bridge compilation failed");
}
fn main() {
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
