//! Portable package publishing and installation using an S3 compatible store.
//! External `aws` and `curl` commands are used so this crate has no SDK runtime dependency.
use std::fs::{self};
use std::path::{Path, PathBuf};
use std::process::Command;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    pub tag: String,
    pub target: String,
    pub executable: PathBuf,
}

fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && value != "."
        && value != ".."
        && !value.contains("..")
}

fn validate(value: &str, kind: &str) -> Result<()> {
    if valid_component(value) {
        Ok(())
    } else {
        Err(format!("invalid {kind}: {value}").into())
    }
}

fn run(command: &mut Command) -> Result<()> {
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("command failed: {status}").into())
    }
}

fn hash(path: &Path) -> Result<String> {
    // Use the platform hash utility, and validate its output before publishing it.
    let output = if cfg!(windows) {
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "(Get-FileHash -LiteralPath $env:UPDATER_FILE -Algorithm SHA256).Hash",
            ])
            .env("UPDATER_FILE", path)
            .output()?
    } else {
        Command::new("sha256sum").arg(path).output()?
    };
    if !output.status.success() {
        return Err("SHA256 calculation failed".into());
    }
    let token = String::from_utf8(output.stdout)?
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid SHA256 output".into());
    }
    Ok(token)
}

pub fn archive_name(package: &Package) -> Result<String> {
    for (value, kind) in [
        (&package.name, "name"),
        (&package.tag, "tag"),
        (&package.target, "target"),
    ] {
        validate(value, kind)?;
    }
    let ext = if package.target.contains("windows") {
        "zip"
    } else {
        "tar.gz"
    };
    Ok(format!(
        "{}-{}-{}.{}",
        package.name, package.tag, package.target, ext
    ))
}

/// Make a release archive and SHA256SUMS.txt in `output`.
pub fn package(spec: &Package, output: &Path) -> Result<PathBuf> {
    let filename = archive_name(spec)?;
    if !spec.executable.is_file() {
        return Err("executable does not exist".into());
    }
    fs::create_dir_all(output)?;
    let archive = output.join(&filename);
    let folder = format!("{}-{}-{}", spec.name, spec.tag, spec.target);
    let stage = output.join(&folder);
    if stage.exists() {
        return Err("staging directory already exists".into());
    }
    fs::create_dir(&stage)?;
    let executable_name = if spec.target.contains("windows") {
        format!("{}.exe", spec.name)
    } else {
        spec.name.clone()
    };
    fs::copy(&spec.executable, stage.join(&executable_name))?;
    let result = if spec.target.contains("windows") {
        if !cfg!(windows) {
            Err("ZIP packaging currently requires Windows".into())
        } else {
            run(Command::new("powershell").args(["-NoProfile", "-Command", "Compress-Archive -LiteralPath $env:UPDATER_STAGE -DestinationPath $env:UPDATER_ARCHIVE"]).env("UPDATER_STAGE", &stage).env("UPDATER_ARCHIVE", &archive))
        }
    } else {
        run(Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(output)
            .arg(&folder))
    };
    fs::remove_dir_all(&stage)?;
    result?;
    let digest = hash(&archive)?;
    fs::write(
        output.join("SHA256SUMS.txt"),
        format!("{digest}  {filename}\n"),
    )?;
    Ok(archive)
}

/// Upload archive and checksum first; switch `latest` only when all uploads succeed.
pub fn publish(
    archive: &Path,
    bucket: &str,
    prefix: &str,
    tag: &str,
    endpoint: &str,
) -> Result<()> {
    for (value, kind) in [(bucket, "bucket"), (tag, "tag")] {
        validate(value, kind)?;
    }
    if prefix.split('/').any(|part| !valid_component(part)) {
        return Err("invalid prefix".into());
    }
    if !(endpoint.starts_with("https://") || endpoint.starts_with("http://")) {
        return Err("invalid S3 endpoint".into());
    }
    let checksum = archive
        .parent()
        .ok_or("archive has no parent")?
        .join("SHA256SUMS.txt");
    if !archive.is_file() || !checksum.is_file() {
        return Err("archive or checksum is missing".into());
    }
    let filename = archive
        .file_name()
        .and_then(|x| x.to_str())
        .ok_or("invalid archive filename")?;
    if !filename.contains(&format!("-{tag}-")) {
        return Err("archive date does not match --date".into());
    }
    let expected = fs::read_to_string(&checksum)?;
    let matches: Vec<_> = expected
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let digest = fields.next()?;
            let file = fields.next()?.trim_start_matches('*');
            (file == filename).then_some(digest.to_ascii_lowercase())
        })
        .collect();
    if matches.len() != 1 || matches[0] != hash(archive)? {
        return Err("archive checksum mismatch".into());
    }
    for source in [archive, checksum.as_path()] {
        let key = source
            .file_name()
            .ok_or("invalid source filename")?
            .to_str()
            .ok_or("non-UTF8 filename")?;
        let dest = format!("s3://{bucket}/{prefix}/{tag}/{key}");
        run(Command::new("aws")
            .args(["s3", "cp"])
            .arg(source)
            .arg(dest)
            .args(["--endpoint-url", endpoint, "--no-progress"]))?;
    }
    let latest = format!("s3://{bucket}/{prefix}/latest");
    let mut child = Command::new("aws")
        .args(["s3", "cp", "-"])
        .arg(latest)
        .args([
            "--endpoint-url",
            endpoint,
            "--content-type",
            "text/plain",
            "--no-progress",
        ])
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    use std::io::Write;
    child
        .stdin
        .take()
        .ok_or("cannot write latest pointer")?
        .write_all(format!("{tag}\n").as_bytes())?;
    if !child.wait()?.success() {
        return Err("failed to publish latest pointer".into());
    }
    Ok(())
}

fn download(url: &str, destination: &Path) -> Result<()> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("invalid HTTP URL".into());
    }
    run(Command::new("curl")
        .args([
            "--fail",
            "--location",
            "--silent",
            "--show-error",
            "--retry",
            "3",
            "--output",
        ])
        .arg(destination)
        .arg(url))
}

fn read_tag(base: &str) -> Result<String> {
    let temp = std::env::temp_dir().join(format!("updater-latest-{}", std::process::id()));
    download(&format!("{base}/latest"), &temp)?;
    let tag = fs::read_to_string(&temp)?.trim().to_string();
    fs::remove_file(temp)?;
    validate(&tag, "tag")?;
    Ok(tag)
}

/// Download, verify and install one executable; `tag=None` follows `latest`.
pub fn install(
    name: &str,
    target: &str,
    base_url: &str,
    tag: Option<&str>,
    install_dir: &Path,
) -> Result<PathBuf> {
    validate(name, "name")?;
    validate(target, "target")?;
    let base = base_url.trim_end_matches('/');
    let tag = match tag {
        Some(tag) => {
            validate(tag, "tag")?;
            tag.to_string()
        }
        None => read_tag(base)?,
    };
    let spec = Package {
        name: name.into(),
        tag: tag.clone(),
        target: target.into(),
        executable: PathBuf::new(),
    };
    let filename = archive_name(&spec)?;
    let work = std::env::temp_dir().join(format!("updater-{}-{}", std::process::id(), tag));
    fs::create_dir(&work)?;
    let result = (|| {
        let archive = work.join(&filename);
        let checksums = work.join("SHA256SUMS.txt");
        download(&format!("{base}/{tag}/SHA256SUMS.txt"), &checksums)?;
        download(&format!("{base}/{tag}/{filename}"), &archive)?;
        let entries: Vec<_> = fs::read_to_string(checksums)?
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                let digest = fields.next()?;
                let file = fields.next()?.trim_start_matches('*');
                (file == filename).then_some(digest.to_ascii_lowercase())
            })
            .collect();
        if entries.len() != 1 || entries[0] != hash(&archive)? {
            return Err("SHA256 mismatch or missing checksum".into());
        }
        let folder = format!("{name}-{tag}-{target}");
        let exe = if target.contains("windows") {
            format!("{name}.exe")
        } else {
            name.to_string()
        };
        let member = format!("{folder}/{exe}");
        let staged = work.join(&exe);
        if target.contains("windows") {
            if !cfg!(windows) {
                return Err("ZIP installation currently requires Windows".into());
            }
            run(Command::new("powershell").args(["-NoProfile", "-Command", "Add-Type -AssemblyName System.IO.Compression.FileSystem; $z=[IO.Compression.ZipFile]::OpenRead($env:UPDATER_ARCHIVE); try { $e=@($z.Entries | Where-Object { $_.FullName.Replace('\\','/') -ceq $env:UPDATER_MEMBER }); if ($e.Count -ne 1) { throw 'Missing executable' }; [IO.Compression.ZipFileExtensions]::ExtractToFile($e[0],$env:UPDATER_STAGED,$true) } finally { $z.Dispose() }"]).env("UPDATER_ARCHIVE", &archive).env("UPDATER_MEMBER", &member).env("UPDATER_STAGED", &staged))?;
        } else {
            let output = Command::new("tar")
                .arg("-xOzf")
                .arg(&archive)
                .arg(&member)
                .output()?;
            if !output.status.success() {
                return Err("archive does not contain executable".into());
            }
            fs::write(&staged, output.stdout)?;
        }
        if fs::metadata(&staged)?.len() == 0 {
            return Err("empty executable".into());
        }
        fs::create_dir_all(install_dir)?;
        let destination = install_dir.join(exe);
        if destination
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink() || m.is_dir())
        {
            return Err("destination is a link or directory".into());
        }
        let temporary = install_dir.join(format!(".{name}.new"));
        fs::copy(&staged, &temporary)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temporary, fs::Permissions::from_mode(0o755))?;
        }
        let backup = install_dir.join(format!(".{name}.old"));
        if destination.exists() {
            fs::rename(&destination, &backup)?;
        }
        if let Err(error) = fs::rename(&temporary, &destination) {
            if backup.exists() {
                let _ = fs::rename(&backup, &destination);
            }
            return Err(error.into());
        }
        if backup.exists() {
            fs::remove_file(backup)?;
        }
        Ok(destination)
    })();
    let _ = fs::remove_dir_all(work);
    result
}

/// Add an installation directory to the current user's PATH for new sessions.
pub fn link_path(install_dir: &Path) -> Result<()> {
    let path = install_dir.canonicalize()?;
    if cfg!(windows) {
        run(Command::new("powershell").args(["-NoProfile", "-Command", "$p=$env:UPDATER_PATH; $old=[Environment]::GetEnvironmentVariable('Path','User'); if (($old -split ';') -notcontains $p) { [Environment]::SetEnvironmentVariable('Path',(($old.TrimEnd(';')+';'+$p).TrimStart(';')),'User') }"]).env("UPDATER_PATH", path))
    } else {
        let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
        let profile = PathBuf::from(home).join(".profile");
        let quoted = path
            .to_string_lossy()
            .replace('"', "\\\"")
            .replace('$', "\\$")
            .replace('`', "\\`");
        let line = format!("\nexport PATH=\"{quoted}:$PATH\"\n");
        let existing = fs::read_to_string(&profile).unwrap_or_default();
        if !existing.contains(line.trim()) {
            use std::io::Write;
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(profile)?
                .write_all(line.as_bytes())?;
        }
        Ok(())
    }
}

/// UTC date stamp for new release batches, independent of the Cargo package version.
pub fn today_stamp() -> Result<String> {
    let output = if cfg!(windows) {
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "(Get-Date).ToUniversalTime().ToString('yyyyMMdd-HHmmss')",
            ])
            .output()?
    } else {
        Command::new("date")
            .args(["-u", "+%Y%m%d-%H%M%S"])
            .output()?
    };
    if !output.status.success() {
        return Err("cannot read UTC date".into());
    }
    let value = String::from_utf8(output.stdout)?.trim().to_string();
    validate(&value, "date")?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn archive_names_validate_components_and_platform() {
        let mut spec = Package {
            name: "demo".into(),
            tag: "20261229-120000".into(),
            target: "x86_64-pc-windows-msvc".into(),
            executable: PathBuf::new(),
        };
        assert_eq!(
            archive_name(&spec).unwrap(),
            "demo-20261229-120000-x86_64-pc-windows-msvc.zip"
        );
        spec.target = "x86_64-unknown-linux-musl".into();
        assert!(archive_name(&spec).unwrap().ends_with(".tar.gz"));
        spec.name = "../demo".into();
        assert!(archive_name(&spec).is_err());
    }

    #[test]
    fn installs_latest_over_local_http() {
        let root = std::env::temp_dir().join(format!("updater-test-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let executable = root.join("source");
        fs::write(&executable, b"test executable").unwrap();
        let target = if cfg!(windows) {
            "x86_64-pc-windows-msvc"
        } else {
            "x86_64-unknown-linux-musl"
        };
        let tag = "20261229-120000";
        let package = Package {
            name: "example".into(),
            tag: tag.into(),
            target: target.into(),
            executable,
        };
        let archive = super::package(&package, &root).unwrap();
        let filename = archive.file_name().unwrap().to_string_lossy().into_owned();
        let checksum = fs::read(root.join("SHA256SUMS.txt")).unwrap();
        let data = fs::read(archive).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/example", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0u8; 2048];
                let len = stream.read(&mut request).unwrap();
                let first = String::from_utf8_lossy(&request[..len]);
                let body: &[u8] = if first.starts_with("GET /example/latest ") {
                    b"20261229-120000\n"
                } else if first.starts_with("GET /example/20261229-120000/SHA256SUMS.txt ") {
                    &checksum
                } else if first.starts_with(&format!("GET /example/20261229-120000/{filename} ")) {
                    &data
                } else {
                    panic!("unexpected request: {first}")
                };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(body).unwrap();
            }
        });
        let destination = super::install("example", target, &url, None, &root.join("bin")).unwrap();
        assert_eq!(fs::read(destination).unwrap(), b"test executable");
        server.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
