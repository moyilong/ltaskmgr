# 打包与分发

## 内置日期批次发布工具

`ltaskmgr` 现在提供独立的 `ltaskmgr-updater` Rust 库支持的 `pack`、`publish`、`install`、`update` 子命令。运行 `ltaskmgr --package-help` 查看参数。此流程使用 UTC 日期时间批次标识（默认 `YYYYMMDD-HHMMSS`），与 Cargo 包版本号无关；原有 GitHub Release 打包工作流仍按 tag 运行。

```sh
# 将指定可执行文件打成平台归档，并在 dist/ 生成 SHA256SUMS.txt
ltaskmgr pack --file target/release/ltaskmgr --name ltaskmgr --target x86_64-unknown-linux-musl --date 20261229-120000

# 使用 AWS CLI 凭据向 S3 兼容存储上传；成功后更新 ltaskmgr/latest
ltaskmgr publish --archive dist/ltaskmgr-20261229-120000-x86_64-unknown-linux-musl.tar.gz --date 20261229-120000 --endpoint https://s3.example.com --bucket public-lfs --prefix ltaskmgr

# 从公开 HTTP 地址下载 latest 或指定日期批次，校验 SHA256 后安装
ltaskmgr install --base-url https://download.example.com/public-lfs/ltaskmgr --date 20261229-120000
ltaskmgr update --base-url https://download.example.com/public-lfs/ltaskmgr
```

`--base-url` 可省略，改用 `LTASKMGR_BASE_URL` 环境变量指定公开 HTTP 下载根地址；未设置时会报错，因为仓库没有固定的公开下载域名。`--target` 可由 `LTASKMGR_TARGET` 指定；未设置时按当前系统和架构选择（Linux 默认 musl）。`--install-dir` 可由 `LTASKMGR_INSTALL_DIR` 指定；未设置时 Windows 使用 `%LOCALAPPDATA%/Programs/ltaskmgr`，Linux/macOS 使用 `~/.local/bin`。命令行参数优先于环境变量。

`pack` 默认使用当前 UTC 日期时间；`publish` 必须明确传入相同的 `--date`。`--file` 可以指向任意指定的可执行文件，`--name` 控制归档和安装后的命令名，`--target` 控制平台归档格式。S3 通过已安装的 AWS CLI 及其标准凭据配置访问，下载使用 `curl`；Unix 打包和安装需要 `tar`、`sha256sum`。安装默认放入当前用户目录，自动把目录加入用户 PATH；新终端会话生效。Windows 使用 PowerShell 的 ZIP 和 SHA256 功能。没有自动安装外部命令或提权。

发布工作流在生成 `SHA256SUMS.txt` 后，将 GitHub Release 的同一批文件同步到 RustFS 的 `public-lfs` bucket，键前缀为 `ltaskmgr/<tag>/`（例如 `ltaskmgr/v1.2.3/`）。上传完成后写入 `ltaskmgr/latest`，其文本内容为本次发布的 tag（例如 `v1.2.3`）。工作流需要配置仓库 Secrets：`S3_ENDPOINT`（含协议的 S3 API 地址）、`S3_ACCESS_KEY` 和 `S3_ACCESS_SECRET`。同步失败会使发布任务失败；上传使用 S3 路径式寻址。

发布入口是 `.github/workflows/release.yml`。推送与 `Cargo.toml` 一致的 `v版本号` tag 后，CI 构建、测试并向 GitHub Release 上传以下产物。

| 渠道 | 架构 | 产物 |
| --- | --- | --- |
| Debian / Ubuntu | amd64、arm64 | `ltaskmgr_版本_架构.deb` |
| Fedora / DNF | x86_64、aarch64 | `ltaskmgr-版本-1.架构.rpm` |
| Alpine APK | x86_64、aarch64 | `ltaskmgr-版本-r0-架构.apk` |
| Homebrew | macOS ARM64；Linux Intel / ARM64 | `ltaskmgr.rb`，以及清单归档内的 `homebrew/Formula/ltaskmgr.rb` |
| WinGet | Windows x64 | 清单归档内的 `winget/manifests/m/Moyilong/LTaskMgr/版本/` |

这里 APK 指 Alpine Linux 软件包。Homebrew formula、WinGet 清单打包为 `ltaskmgr-v版本-packaging.tar.gz`。原有 Windows ZIP、macOS/GNU Linux tar.gz 继续提供，另增加两种架构的 musl tar.gz。`SHA256SUMS.txt` 覆盖归档、软件包和 formula。

## 包内容与系统要求

- DEB/RPM 安装 CLI、监控动态库、C 头文件、示例和文档；可执行文件位于 `/usr/bin/ltaskmgr`，头文件位于 `/usr/include/ltaskmgr.h`。DEB 库位于 `/usr/lib`，RPM 位于 `/usr/lib64`。
- GNU x86_64 使用 Ubuntu 22.04 runner，声明 glibc ≥ 2.35；GNU ARM64 使用 Ubuntu 24.04 runner，声明 glibc ≥ 2.39。RPM 安装时同样检查 glibc 版本。需要更老发行版时，应在较老 glibc 构建环境重新编译。
- APK 使用静态 musl CLI，不混入 GNU/glibc `.so`。Linux Homebrew 使用同一 musl 归档；这两个渠道提供 CLI，C ABI 开发使用 GNU 包/归档。macOS Homebrew 安装 CLI 和 dylib/头文件。
- x86_64/aarch64 musl 构建由 `.cargo/config.toml` 统一使用 Rust 自带的 `rust-lld` 与 musl CRT/libc，不需要安装 `musl-tools`。不要用 `CARGO_TARGET_*_LINKER=musl-gcc` 覆盖这套配置，以免混用系统与 Rust 自带的运行库。CI 先检查测试程序启动，再执行完整测试；发布时检查 CLI 无动态加载器/共享库依赖。静态 musl 丢弃 `cdylib` 的警告不影响 CLI，GNU/macOS/Windows 继续构建监控动态库。
- WinGet 使用现有 ZIP 的 portable 安装方式，创建 `ltaskmgr` 命令别名，声明 x64 VC++ 运行库依赖；监控 DLL/C 开发文件可从完整 ZIP 获取。
- SMB/ZFS/Btrfs/mdadm 等工具依赖仍是可选项，不强制安装；程序缺少依赖时隐藏相应入口。

## 安装脚本

仓库提供 `scripts/install.sh`（Linux/macOS）和 `scripts/install.ps1`（Windows）。默认获取最新正式 Release，也可指定版本（包括预发布版本）。脚本只安装 CLI；Linux 使用静态 musl 归档，macOS 支持 Apple Silicon ARM64，Windows 支持 x64。C ABI 库、头文件和示例请使用完整归档或对应软件包。

从仓库运行：

```sh
# Linux/macOS：默认安装到 ~/.local/bin
sh scripts/install.sh
sh scripts/install.sh --version 0.3.0 --install-dir "$HOME/bin"
```

```powershell
# Windows：默认安装到 %LOCALAPPDATA%\Programs\ltaskmgr
.\scripts\install.ps1
.\scripts\install.ps1 -Version 0.3.0 -InstallDir "$HOME\bin"
```

下一次通过更新后的 tag 工作流发布时，Release 将同时附带安装脚本。之后可直接下载运行：

```sh
curl -fL https://github.com/moyilong/ltaskmgr/releases/latest/download/install.sh -o install.sh
sh install.sh
```

```powershell
Invoke-WebRequest -UseBasicParsing https://github.com/moyilong/ltaskmgr/releases/latest/download/install.ps1 -OutFile install.ps1
.\install.ps1
```

Linux/macOS 需要 `curl`、`tar` 和 `sha256sum` 或 `shasum`；Windows 使用 PowerShell 5.1/7 与系统 .NET ZIP 支持。脚本按固定版本下载归档和 `SHA256SUMS.txt`，校验通过后才安装；下载、校验或解包失败会保留原有程序。重复运行即可更新，不自动提权、不安装可选工具依赖，也不修改 PATH；将输出的安装目录加入 PATH 即可执行 `ltaskmgr`。卸载时删除安装目录内的 `ltaskmgr` / `ltaskmgr.exe`。

可运行 `sh scripts/check-install.sh` 或 Windows 下的 `./scripts/check-install.ps1` 进行离线夹具验证，不访问 GitHub、不安装到真实用户目录；CI 同时覆盖 Linux、macOS 和 Windows。

## 本地软件包安装

以下以 0.3.0 为例，文件名替换成下载的实际版本与架构：

```sh
# Debian / Ubuntu
sudo apt install ./ltaskmgr_0.3.0_amd64.deb

# Fedora / DNF
sudo dnf install ./ltaskmgr-0.3.0-1.x86_64.rpm

# Alpine：当前 APK 未配置仓库签名，先核对 Release 的 SHA256
sudo apk add --allow-untrusted ./ltaskmgr-0.3.0-r0-x86_64.apk

ltaskmgr --help
```

CI 会分别在 Ubuntu、Fedora 和 Alpine 干净容器内安装生成的软件包，执行 `--help` / `--snapshot`，并检查 GNU 动态库与头文件的安装路径。这些检查失败时不发布 Release。

## Homebrew tap

生成的 formula 包含对应 Release 的真实 URL 和 SHA256。将 `homebrew/Formula/ltaskmgr.rb` 放入自己的 `homebrew-tap` 仓库的 `Formula/`，提交发布后即可用 `brew tap 所有者/tap`、`brew install 所有者/tap/ltaskmgr` 安装。

在 tap 中可运行：

```sh
brew install 所有者/tap/ltaskmgr
brew test 所有者/tap/ltaskmgr
```

CI 提供 formula 和 Ruby 语法检查；tap 仓库的创建、提交和审核属于独立的分发步骤。

## WinGet 清单

包标识使用 `Moyilong.LTaskMgr`。生成器校验 ZIP 内的实际 EXE 路径，计算整个 ZIP 的 SHA256，生成 version、installer、en-US locale 三份清单。CI 使用微软官方 1.6.0 JSON Schema 校验对应清单对象。

```powershell
winget validate --manifest .\winget\manifests\m\Moyilong\LTaskMgr\0.3.0
# 启用了 LocalManifestFiles 的测试环境中：
winget install --manifest .\winget\manifests\m\Moyilong\LTaskMgr\0.3.0
```

Release 上线后，将生成目录提交到 `microsoft/winget-pkgs`。公共仓库审核合并后，用户可通过 `winget install --id Moyilong.LTaskMgr --exact` 安装。当前工作流生成清单，不自动向公共仓库发送 PR。

## 手动生成与检查

PowerShell 7 可在 Linux/macOS/Windows 上运行生成脚本；本地 Windows PowerShell 5.1 也可生成与检查文件。Linux 软件包使用固定版本 nFPM v2.41.3。

```powershell
# 已完成对应 target 的 cargo release 构建后
./scripts/package-release.ps1 -Mode Linux -Version 0.3.0 -Target x86_64-unknown-linux-gnu
nfpm package --packager deb --config dist/packaging/nfpm-deb-amd64.json --target dist/ltaskmgr_0.3.0_amd64.deb
nfpm package --packager rpm --config dist/packaging/nfpm-rpm-amd64.json --target dist/ltaskmgr-0.3.0-1.x86_64.rpm

# 把三份 macOS/musl tar.gz 和 Windows ZIP 放进 dist 后
./scripts/package-release.ps1 -Mode Metadata -Version 0.3.0

# 独立测试：版本、SHA、ZIP 路径、架构、库归属、安装目录和非法输入
./scripts/check-packaging.ps1
```

`-Repository owner/repo` 可调整 Release URL；`-BuildDirectory` 可指定 Linux 二进制目录；`-Artifacts` 和 `-Output` 分别指定输入归档与生成文件目录。所有生成文件放在 `dist`，测试夹具放在 `target`。包版本来自 tag，缺失或损坏的归档会导致生成失败，不填占位 SHA。
