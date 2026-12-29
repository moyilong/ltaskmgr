use ltaskmgr_updater::{self as updater, Package};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const HELP: &str = "用法:
  ltaskmgr pack --file FILE [--name NAME] [--target TARGET] [--date YYYYMMDD-HHMMSS] [--output DIR]
  ltaskmgr publish --archive FILE --endpoint S3_URL --bucket BUCKET --date DATE [--prefix PREFIX]
  ltaskmgr install [--base-url HTTP_URL] [--name NAME] [--target TARGET] [--date DATE] [--install-dir DIR]
  ltaskmgr update [--base-url HTTP_URL] [--name NAME] [--target TARGET] [--install-dir DIR]

pack 创建可执行文件归档和 SHA256SUMS.txt；publish 上传至 S3 并更新 latest。
install/update 通过 HTTP 下载、校验并安装，自动将安装目录加入当前用户 PATH。
默认值可由 LTASKMGR_BASE_URL、LTASKMGR_TARGET、LTASKMGR_INSTALL_DIR 环境变量指定；命令行参数优先。";

pub fn help(command: Option<&str>) -> &'static str {
    match command {
        Some("pack") => {
            "用法: ltaskmgr pack --file FILE [--name NAME] [--target TARGET] [--date YYYYMMDD-HHMMSS] [--output DIR]\n将指定可执行文件打包，并在输出目录生成 SHA256SUMS.txt。日期默认使用当前 UTC 时间。"
        }
        Some("publish") => {
            "用法: ltaskmgr publish --archive FILE --endpoint S3_URL --bucket BUCKET --date DATE [--prefix PREFIX]\n校验归档后上传到 S3 兼容存储；上传成功后更新 latest。使用 AWS CLI 的现有凭据。"
        }
        Some("install") => {
            "用法: ltaskmgr install [--base-url HTTP_URL] [--name NAME] [--target TARGET] [--date DATE] [--install-dir DIR]\n通过 HTTP 下载指定日期批次；省略 --date 时使用 latest。--base-url 可由 LTASKMGR_BASE_URL 提供。"
        }
        Some("update") => {
            "用法: ltaskmgr update [--base-url HTTP_URL] [--name NAME] [--target TARGET] [--install-dir DIR]\n从 latest 下载更新，校验后替换已安装的可执行文件。--base-url 可由 LTASKMGR_BASE_URL 提供。"
        }
        _ => HELP,
    }
}

fn options(args: impl Iterator<Item = String>) -> Result<HashMap<String, String>, String> {
    let mut options = HashMap::new();
    let mut args = args;
    while let Some(flag) = args.next() {
        if !flag.starts_with("--") {
            return Err(format!("无效参数: {flag}"));
        }
        let value = args.next().ok_or_else(|| format!("{flag} 缺少值"))?;
        if options.insert(flag.clone(), value).is_some() {
            return Err(format!("重复参数: {flag}"));
        }
    }
    Ok(options)
}

fn take(options: &mut HashMap<String, String>, key: &str) -> Result<String, String> {
    options.remove(key).ok_or_else(|| format!("缺少 {key}"))
}

fn option_or_env(options: &mut HashMap<String, String>, key: &str, env: &str) -> Option<String> {
    options.remove(key).or_else(|| std::env::var(env).ok())
}

fn default_target() -> Result<String, String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("x86_64-pc-windows-msvc".into()),
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-musl".into()),
        ("linux", "aarch64") => Ok("aarch64-unknown-linux-musl".into()),
        ("macos", "aarch64") => Ok("aarch64-apple-darwin".into()),
        _ => Err("请使用 --target 指定目标平台".into()),
    }
}

pub fn run(command: &str, args: impl Iterator<Item = String>) -> Result<(), String> {
    let args: Vec<_> = args.collect();
    if command == "package-help" || args == ["--help"] || args == ["-h"] {
        println!("{}", help(Some(command)));
        return Ok(());
    }
    let mut opts = options(args.into_iter())?;
    let name = opts.remove("--name").unwrap_or_else(|| "ltaskmgr".into());
    match command {
        "pack" => {
            let file = PathBuf::from(take(&mut opts, "--file")?);
            let tag = match opts.remove("--date") {
                Some(x) => x,
                None => updater::today_stamp().map_err(|e| e.to_string())?,
            };
            let target = match option_or_env(&mut opts, "--target", "LTASKMGR_TARGET") {
                Some(x) => x,
                None => default_target()?,
            };
            let output = PathBuf::from(opts.remove("--output").unwrap_or_else(|| "dist".into()));
            if !opts.is_empty() {
                return Err(format!("未知参数: {:?}", opts.keys()));
            }
            let archive = updater::package(
                &Package {
                    name,
                    tag,
                    target,
                    executable: file,
                },
                &output,
            )
            .map_err(|e| e.to_string())?;
            println!("已打包: {}", archive.display());
        }
        "publish" => {
            let archive = PathBuf::from(take(&mut opts, "--archive")?);
            let endpoint = take(&mut opts, "--endpoint")?;
            let bucket = take(&mut opts, "--bucket")?;
            let prefix = opts.remove("--prefix").unwrap_or_else(|| name.clone());
            let tag = take(&mut opts, "--date")?;
            if !opts.is_empty() {
                return Err(format!("未知参数: {:?}", opts.keys()));
            }
            updater::publish(&archive, &bucket, &prefix, &tag, &endpoint)
                .map_err(|e| e.to_string())?;
            println!("已发布: {prefix}/{tag}");
        }
        "install" | "update" => {
            let base = option_or_env(&mut opts, "--base-url", "LTASKMGR_BASE_URL")
                .ok_or("缺少 --base-url 或 LTASKMGR_BASE_URL")?;
            let target = match option_or_env(&mut opts, "--target", "LTASKMGR_TARGET") {
                Some(x) => x,
                None => default_target()?,
            };
            let tag = opts.remove("--date");
            if command == "update" && tag.is_some() {
                return Err("update 始终使用 latest，不接受 --date".into());
            }
            let directory = option_or_env(&mut opts, "--install-dir", "LTASKMGR_INSTALL_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    if cfg!(windows) {
                        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
                            .join("Programs")
                            .join(&name)
                    } else {
                        PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                            .join(".local/bin")
                    }
                });
            if !opts.is_empty() {
                return Err(format!("未知参数: {:?}", opts.keys()));
            }
            let installed = updater::install(&name, &target, &base, tag.as_deref(), &directory)
                .map_err(|e| e.to_string())?;
            updater::link_path(Path::new(&directory)).map_err(|e| e.to_string())?;
            println!("已安装: {}", installed.display());
        }
        _ => return Err(format!("未知命令: {command}")),
    }
    Ok(())
}
