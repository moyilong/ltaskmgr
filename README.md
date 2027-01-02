# LTaskMgr

Rust 编写的**控制台任务管理器（TUI）**，支持 Linux、Windows 和 macOS，不依赖 Python、Qt 或图形桌面。使用原生终端输入、ANSI 彩色界面和 Unicode 图表；可在本地终端或 SSH 会话中运行。

交互启动时全屏居中显示 ELONE 飞鸟 Logo 字符画，随终端尺寸缩小；首次系统采集完成后自动进入主界面，无额外等待。初始化期间支持 `q` / `Ctrl+C` 退出。字符画由 `assets/logo.png` 转换为 `assets/logo.txt` 并内嵌到程序中，运行时无需联网或读取图片。JSONL、快照和 C 接口不显示启动画面。

界面包含八个 Tab：

- **进程管理**：名称 / PID / 用户 / 命令行搜索，CPU / 内存 / 名称 / PID 排序，结束、强制结束、暂停与恢复进程。操作前确认并重新校验 PID 和启动时间。
- **系统资源**：CPU 和内存 60 秒曲线、每个逻辑核心进度条、GPU 使用率、显存与温度。
- **传感器**：温度 / 电压 / 电流 / 功率 / 风扇读数，以及上限进度条和超限提示。支持独立滚动，切换页面保留各页位置。
- **网卡**：按接口分别显示 MAC、IPv4/IPv6、OUI 厂商、连接速率和 RX/TX 收发曲线。
- **硬盘**：磁盘容量与空闲空间、读写曲线，以及按物理磁盘展示的 SATA SMART 属性表和 NVMe 健康日志，包括温度、通电时间、累计读写量、寿命用量、备用空间、介质错误、错误日志与原始属性。
- **系统信息**：CPU 型号、厂商、架构、物理/逻辑核心数、系统报告的逐核心频率、内存速率、型号和容量（系统提供时）、TPM 设备/固件信息，以及 Spectre / Meltdown 等漏洞的系统缓解状态。每条内存、每个漏洞采用同行显示，较长的缓解状态自动换行。指令集列出当前架构全部已接入的检测项，仅支持的项目显示 ✔，不支持的保留名称，并汇总数量；结果以当前进程可用性为准。
- **总线**：按系统报告的父子关系绘制设备树，显示名称、型号、硬件 ID、设备地址、驱动和类型。PCIe 设备显示当前协商代际/通道数与最大能力，例如 `PCIe 4.0 ×16`，同时保留 GT/s 原始链路速率。
- **工具**：内置 SMB、NTP、WOL、ZFS、Btrfs、MD RAID（mdadm）、SSL/TLS 端口检查、磁盘写入测试、空项目初始化、Node.js/Python/Rust 安装和 Velopack VPK 安装工具，以及 Linux/macOS Kernel dmesg。显示本机连接、存储池/卷/设备关系、RAID 布局和错误状态；工具按需打开，缺少外部依赖时自动隐藏对应入口。Windows SMB 使用原生接口；NTP 支持预览偏差并确认设置系统时间，WOL 支持按 MAC 发送网络唤醒包。dmesg 页面持续更新并支持滚动查看。

采样在后台线程执行；界面可独立响应输入。资源页支持滚动，不限制磁盘、GPU 或传感器数量。无权限或驱动未提供的数据会显示 `N/A` 或说明，不生成模拟读数。

进程行按状态着色：运行/唤醒为绿色，休眠为蓝色，空闲为灰色，暂停/停驻为黄色，不可中断磁盘等待/锁阻塞为青色，调试跟踪为紫色，僵尸/终止为红色，未知为默认文字色。选中行增加背景高亮并保留状态颜色及 `›` 标记；颜色依据系统返回的状态，不根据 CPU 占用率推断。

系统资源页按 CPU（含核心明细）、内存（含交换空间）和 GPU 分框显示；传感器、网卡、硬盘各有独立 Tab，SMART 位于硬盘页。各页独立保留滚动位置。曲线采用 Braille 字符的 2×4 点阵连接真实采样点，在终端列之间做线性插值；暂停、缺失读数和长时间中断保持断线，启动前的历史区域保持空白。

总线页通过 Linux sysfs、Windows Configuration Manager 和 macOS IOKit 读取设备树，不调用 lspci、lsusb 或 system_profiler。Linux 型号优先读取设备属性，再查询构建时嵌入的 pci.ids / usb.ids。拓扑与链路信息每 10 秒刷新一次；PCIe 当前值与最大能力分别读取，不把设备能力当作当前协商状态。Linux/Windows 读取系统导出的 PCIe 链路属性；macOS 当前只接入设备树和身份属性。缺失字段显示 N/A，未知型号不猜测。JSONL 与 C ABI 的 `buses` 字段同步提供这些数据。

总线树支持展开/折叠：`↑↓` 选择节点，`←` 折叠（已折叠时返回父节点），`→` 展开（已展开时进入子节点），`Enter` 切换，`c` 全部折叠，`e` 全部展开。按 `a` 查看全部、`p` 单独查看 PCI/PCIe、`u` 单独查看 USB；筛选保留各视图的选择和共用折叠状态。PCI/PCIe 筛选依据系统报告的 PCI 总线类型，未报告 PCIe 链路属性的设备不擅自标成 PCIe。折叠会隐藏该节点的详情与子设备；展开状态按设备 ID 保留，刷新和切换 Tab 不重置。按 `/` 搜索名称、型号、ID、驱动、类型或 PCIe 信息，支持中文和大小写不敏感的子串匹配。搜索时保留筛选结果内匹配项的父节点并临时展开路径；`Enter` 完成输入，`Esc` 清除搜索并恢复原折叠状态。

网络按网卡名称分别显示，每张网卡都有独立速率和 60 秒历史曲线；左侧标注 **RX · 接收**，右侧标注 **TX · 发送**，纵轴按该网卡的数据自动缩放。接口顺序变化不影响曲线归属，接口移除后清除对应历史。

连接速率使用 bit/s、Mbit/s、Gbit/s，与实际吞吐量的 B/s 分开显示。厂商按 MAC OUI 查询，本地管理或随机 MAC 不推断硬件厂商。IEEE MA-L / MA-M / MA-S 数据在构建时下载并嵌入程序，支持最长前缀匹配；无匹配时显示未知，不发送 MAC 到在线查询服务。

内存型号（料号）、速率和容量通过 Windows 固件表、Linux SMBIOS 表或 macOS IOKit 获取，不调用 dmidecode、WMI 命令或 system_profiler。系统信息页按内存条、速率、型号和容量分列显示，窄窗口下逐项显示，缺失字段显示 N/A。SMBIOS 优先显示配置速率（MT/s），其次显示标称速率；容量按每条内存的实际报告值读取，支持扩展容量字段，不用总内存平均推算。Linux 固件表可能需要适当读取权限。

CPU 信息使用现有系统采集和 Rust 原生指令检测，不增加依赖包或外部命令。Linux 漏洞状态直接读取内核 vulnerabilities 目录，展示该内核实际公开的条目。Windows 使用原生系统查询读取 Spectre v2 / Meltdown 缓解状态；查询未返回任何项目时隐藏整个“漏洞与缓解”区域。macOS 暂未接入该状态，因此也隐藏此区域；不通过型号猜测安全性。显示缓解状态不等同于安全审计。

系统信息页显示系统实际导出的 TPM 型号/厂商描述、TPM 1.2/2.0 版本、规范修订、固件版本和授权/启用状态。Windows 使用 TPM Base Services，Linux 使用 sysfs 与 TPM 设备节点，型号结合 SMBIOS Type 43；不依赖外部工具。启动采集器时读取一次，不在系统信息页轮询。权限不足或字段未导出时保留未知状态；macOS 没有标准 TPM 查询接口，Secure Enclave 不作为 TPM 展示。

Linux GPU 后台尝试通过系统 D-Bus 查询 switcheroo-control，读取 GPU 列表、默认 GPU 和服务提供的属性，通过 PCI 地址匹配设备。动态使用系统现有的 libsystemd，不需要 D-Bus Rust 包或命令行工具；服务/库缺失时继续使用原有采集。switcheroo-control 通常不提供使用率和温度，这些指标仍从原有系统接口读取。

Linux 检测到 `vcgencmd` 时，传感器页后台读取树莓派固件可提供的频率、电压和 PMIC 电流读数。不同设备与固件支持的项目不同；不可用的读数保持缺测，不在系统资源页显示固件采集状态。每次查询有超时，最多每 5 秒启动一轮，不需要安装依赖或提权。

Linux 还会直接枚举 DRM/sysfs 的 card 和 render 节点，按 PCI 地址合并，补齐 Intel i915/xe 等设备，包含 Arc A770。显卡列表不依赖 Vulkan、D-Bus 或利用率指标可用；温度关联该设备自身的 hwmon 目录，避免混用多张显卡的读数。i915/xe 显存通过 DRM 内存区域查询补齐；i915 使用率优先读取驱动导出的全卡 PMU 忙碌计数器，无法访问时尝试当前用户可读的 DRM fdinfo 客户端计数器。首次采样、权限不足或驱动未导出的指标显示 N/A。型号优先使用嵌入的 pci.ids，不以零代替缺测。

Linux 磁盘按真实块设备的主、次设备号区分，包含整盘、分区和 device-mapper 设备；同一设备的多个挂载点、bind mount 和设备别名合并展示，I/O 只读取一次。硬盘页在设备名旁显示容量和可确认的型号，下一行显示读写速率、IOPS 与空闲率，并用横线分隔不同整盘；NVMe 分区排在所属整盘下方，整盘和分区保留各自的 I/O 曲线。未挂载设备仍显示设备容量与 I/O；文件系统容量和剩余空间单独展示，不把未挂载设备视为全部空闲。挂载点变化不重置设备曲线，设备重新插入或计数器重置时不产生速率尖峰。

## 构建与启动

安装 Rust **1.95 或更新版本**及对应平台的本地编译工具，然后在项目目录运行：

```sh
cargo run --release
```

或者构建后直接运行，不需要 Rust 运行时：

```sh
cargo build --release --locked
# Linux / macOS
./target/release/ltaskmgr
# Windows PowerShell
.\target\release\ltaskmgr.exe
```

- Linux：需要 C 链接器，Debian/Ubuntu 通常由 `build-essential` 提供。
- Alpine 源码构建：安装 `gcc`（`apk add --no-cache gcc`）。即使最终 CLI 静态链接，编译期的 Rust proc-macro 仍需链接 `libgcc_s.so`；只有运行库 `libgcc_s.so.1` 不够。
- macOS：需要 Xcode Command Line Tools (`xcode-select --install`)。
- Windows：使用 MSVC Rust 工具链和 Visual Studio Build Tools 的 C++ 桌面开发组件。推荐 Windows Terminal / PowerShell；程序启动后会启用 UTF-8 和 VT 输出，退出时恢复原设置。
- 构建时需要 `curl` 和网络连接，以下载 PCI IDs、USB IDs 与 IEEE OUI 数据并嵌入程序。设置 `LTASKMGR_IDS_DIR` 后，构建会复用目录中有效的数据文件，并下载缺失项；目录内五份文件齐全时可离线构建。运行时不读取这些文件。
- 建议终端尺寸 **100 × 30** 或更大；最低 **60 × 16**。使用支持中文和方块字符的等宽终端字体。

```sh
ltaskmgr --interval 500    # 500 / 1000 / 2000 / 5000 毫秒
ltaskmgr --snapshot        # 输出一次真实资源报告；支持重定向与非交互终端
ltaskmgr --jsonl --interval 1000          # 持续输出 JSON Lines
ltaskmgr --jsonl --count 1               # 输出一次 JSON 快照
ltaskmgr --help
ltaskmgr s3-cp --help                    # 查看 S3 复制选项
```

`--snapshot` 会等待一个采样周期以计算 CPU 和 I/O 增量；它只包含当前观测点，不会生成历史曲线数据。

同一次构建会生成 `ltaskmgr_monitor` 动态库，提供 C ABI：创建采集器、获取监控 JSON、释放字符串、销毁采集器。Windows 输出 DLL 和 MSVC 导入库，Linux/macOS 分别输出 `.so` / `.dylib`。详见 [JSONL 与 C 接口文档](docs/json-api.md)、[C 头文件](include/ltaskmgr.h)和[调用示例](examples/monitor.c)。CLI 和动态库使用相同的 JSON schema，涵盖全部采集类别。

Linux musl 目标默认静态链接，构建时可能提示 `dropping unsupported crate type cdylib`：这表示跳过动态库，不影响控制台程序生成。需要 `.so` 时应使用动态链接配置；发布包中的 Linux `.so` 使用 GNU/glibc。

## 安装脚本

从当前源码安装到 `/usr/local/bin` 可运行 `sudo make install`。该目标执行 `cargo install --path . --locked --bin ltaskmgr --root /usr/local --force`；如需其他前缀，可用 `make install PREFIX="$HOME/.local"`。这只安装 CLI，不安装监控动态库和头文件。启动 Logo 下方显示该二进制的 UTC 编译时间。

Linux/macOS 可运行 `sh scripts/install.sh`，Windows 可运行 `.\scripts\install.ps1`。默认下载最新正式 Release，校验 SHA256 后安装到用户目录；支持指定版本和安装路径。Linux 支持 x86_64/ARM64，macOS 支持 Apple Silicon，Windows 支持 x64。打包与发布流程见 [打包与分发](docs/packaging.md)。

## Tag 发布

修改 `Cargo.toml` 的包版本并推送到 `main` 后，`.github/workflows/tag-version.yml` 会核对 Cargo 元数据，在版本确实变化且对应 tag 不存在时自动创建并推送 `v版本号` tag，然后启动发布工作流。已有 tag 不会被移动；若需要重跑发布任务，应重跑对应工作流。手动推送与版本匹配的 tag 仍可启动发布。

`.github/workflows/release.yml` 会校验版本，并分别在原生 runner 上执行格式检查、Clippy、测试和 release 构建，生成以下产物：

| 平台 | 架构 | 压缩格式 |
| --- | --- | --- |
| Linux | x86_64、aarch64 | tar.gz |
| Alpine Linux | x86_64、aarch64 | musl tar.gz、APK |
| Debian / Ubuntu | amd64、arm64 | DEB |
| Fedora / DNF | x86_64、aarch64 | RPM |
| Windows | x86_64 MSVC | zip |
| macOS | Apple Silicon aarch64 | tar.gz |

GNU Linux、macOS 和 Windows 压缩包包含可执行文件、监控动态库、C 头文件、调用示例和文档，Windows 还包含 MSVC 导入库，名称为 ltaskmgr-v版本号-目标平台；musl 归档提供静态 CLI。发布前会编译运行真实 C 调用示例，并在干净 Linux 容器中安装验证 DEB/RPM/APK。所有平台成功后，CI 根据实际归档生成 Homebrew formula、WinGet 清单与 SHA256SUMS.txt，上传全部文件后正式发布 GitHub Release。带预发布版本号的 tag（如 v0.3.0-rc.1）会标记为 Pre-release，Cargo.toml 也必须使用同一版本号。失败任务可重新运行，不需要移动 tag。

自动打 tag 的工作流使用 GitHub 自动提供的 `GITHUB_TOKEN` 写入 tag 并显式调度发布工作流；发布任务也使用该 token 创建 Release，无需额外 token。普通分支和 PR 检查打包生成器。Homebrew tap 与 WinGet 公共仓库需另外提交生成文件，详见 [打包与分发](docs/packaging.md)，包括安装命令、glibc 基线和本地验证方式。

## 快捷键

| 场景 | 按键 | 功能 |
| --- | --- | --- |
| 全局 | `Tab` / `1`–`8` / `F1`–`F8` | 循环切换 / 打开进程、系统资源、传感器、网卡、硬盘、系统信息、总线、工具 Tab |
| 全局 | `Space` | 暂停 / 恢复采样显示 |
| 全局 | `+` / `-` | 加快 / 减慢刷新 |
| 全局 | `?` | 帮助；任意键返回 |
| 全局 | `q` / `Ctrl+C` | 退出并恢复终端 |
| 各页面 | `↑` / `↓` | 选择进程或硬盘 / 滚动其他页面 |
| 各页面 | `PgUp` / `PgDn` / `Home` / `End` | 翻页 / 跳到开头或结尾 |
| 进程 | `/`，然后输入 | 搜索；`Enter` 完成，`Esc` 清除 |
| 进程 | `c` / `m` / `n` / `i` | 按 CPU / 内存 / 名称 / PID 排序 |
| 进程 | `o` | 反转排序方向 |
| 进程 | `t` / `k` | 请求结束 / 强制结束 |
| 进程 | `p` / `r` | 暂停 / 恢复进程 |
| 确认 | `y` | 执行已捕获的进程操作 |
| 确认 | `n` / `Esc` / `Enter` | 取消（默认） |
| 资源 | `c` / `m` / `g` | 跳到 CPU / 内存 / GPU |
| 硬盘 | `↑` / `↓` / `Enter` / `Esc` | 选择整盘 / 打开 SMART 详情 / 返回列表 |
| 硬盘 | `R` | 手动刷新 SMART |
| 总线 | `↑` / `↓` | 选择可见节点 |
| 总线 | `←` / `→` / `Enter` | 折叠或返回父节点 / 展开或进入子节点 / 切换展开状态 |
| 总线 | `c` / `e` | 全部折叠 / 全部展开 |
| 总线 | `a` / `p` / `u` | 全部 / PCI 与 PCIe / USB 设备筛选 |
| 总线 | `/` / `Enter` / `Esc` | 输入搜索 / 完成输入 / 清除搜索 |
| 总线 | `PgUp` / `PgDn` / `Home` / `End` | 翻页查看详情 / 选择首尾节点 |
| 工具 | `↑` / `↓` / `Enter` | 选择 / 打开工具 |
| S3 文件浏览器 | `↑↓` / `Enter` / `←` / `r` / `n` / `e` | 填写连接设置 / 进入 / 返回上级 / 刷新 / 下一页 / 编辑连接 |
| SMB | `r` / `Esc` | 刷新 / 返回工具列表 |
| SSL/TLS 端口检查 | e / s / r / ↑↓ / Esc | 编辑目标 / 检查 / 重试 / 滚动 / 返回 |
| 路径追踪 | `e` / `s` / `r` / `↑↓` / `Esc` | 编辑目标 / 追踪 / 重试 / 滚动 / 返回 |
| 本机路由表 | `r` / `↑↓` / `PgUp/PgDn` / `Esc` | 刷新 / 滚动 / 翻页 / 返回 |
| Docker 容器 | `r` / `↑↓` / `PgUp/PgDn` / `Esc` | 刷新名称、Compose 项目、网络、volume 和 CPU/内存占用 / 滚动 / 返回 |
| ZFS / Btrfs / MD RAID | `r` / `↑↓` / `PgUp/PgDn` / `Esc` | 刷新 / 滚动 / 翻页 / 返回工具列表 |
| NTP | `e` / `Enter` / `r` | 编辑服务器 / 查询 / 重新查询 |
| NTP | `s`，然后 `y` | 预览目标时间，再确认修改系统时间 |
| NTP 确认 | `Enter` / `n` / `Esc` | 取消修改 |
| WOL | `↑↓` / `Enter` / `e` | 选择 / 编辑 MAC、目标 IPv4、端口或本机 IPv4 |
| Windows 系统工具 | `↑↓` / `Enter` / `y` | 选择操作 / 预览 / 确认执行 WSL2、远程桌面或单项/批量应用卸载 |
| Windows 系统工具 | `r` / `d` / `Esc` | 刷新状态 / 完整详情与输出 / 返回；确认页 Enter 取消 |
| 远程桌面证书（Windows） | `Enter` / `p` / `s` / `y` | 编辑 PFX 或 PEM 路径和密码 / 预览 / 确认设置 |
| WOL | `s` / `Esc` | 发送一次唤醒包 / 返回工具列表 |

搜索和确认时，普通字母按当前输入模式处理；`Ctrl+C` 始终退出。进程选择按 PID + 启动时间保持，避免排序刷新时误操作邻近行。

## 可选工具

工具页的 S3 浏览器打开后会提示输入 EP、AK、SK 和区域；SK 显示为掩码。留空可使用本机 AWS 配置，无需 AWS CLI。复制使用 `ltaskmgr s3-cp <源> <目标>`，例如 `ltaskmgr s3-cp ./file s3://my-bucket/file`；目录复制加 `--recursive`，还支持 `--region`、`--profile` 与 `--endpoint-url`。浏览器只读，复制命令须明确执行。详见 [工具说明](docs/tools.md)。

WOL 工具使用原生 UDP，兼容 Linux、Windows、macOS，无外部依赖。填写目标网卡 MAC（冒号、短横线或连续 12 位十六进制），默认目标 `255.255.255.255:9`；可改为子网广播地址，并指定本机网卡 IPv4。`Enter` 保存字段，`s` 才发送一次 Magic Packet，打开页面和刷新不会发送。成功提示只表示数据包已发出，不能确认设备已经开机；目标设备需要启用固件/网卡 WOL，广播需能到达目标网络。

ZFS 工具检测 `zpool` 和 `zfs`，显示已导入池的 vdev/RAID/成员树、数据集和卷层级、读写/校验错误及 scrub 状态。Linux Btrfs 工具检测 `btrfs`，按文件系统 UUID 归并设备与挂载点，显示子卷父子关系、Data/Metadata/System 各自的 RAID profile、设备错误计数和 scrub 状态。Linux MD RAID 工具检测 `mdadm`，结合 `/proc/mdstat`、sysfs 和 `mdadm --detail` 展示阵列堆叠、成员槽位、降级/故障和重建/校验进度。三者只读状态，不创建、挂载、导入或修复卷；缺少命令时隐藏入口。进入页面后查询，完成后每 5 秒刷新，离开或暂停时停止自动刷新。

按 `8` 打开工具页。Linux/macOS 检测 PATH 和常见安装路径中的 `smbstatus`，不存在时静默隐藏 SMB 入口；存在时优先解析 JSON，旧版本不支持 JSON 时显示原始表格。Windows 使用本机 NetAPI 读取会话、共享与打开的文件，不需要 Samba。SMB 页每 5 秒刷新，离开该页或暂停采样时停止自动刷新；`r` 可手动读取。权限不足时显示实际错误。

NTP 工具使用原生 UDP，不依赖外部命令。`e` 编辑服务器，可输入主机名、IP 或 `主机:端口`（IPv6 带端口时使用 `[地址]:端口`），然后 `Enter` 查询。界面显示 UTC 时间、偏差、往返延迟、响应地址和层级。按 `s` 查看目标时间，再按 `y` 修改系统时间；默认取消。Unix 使用 `clock_settime`，Windows 使用 `SetSystemTime`，需要系统授予校时权限。查询结果 30 秒内有效，期间本机时间被其他服务修改时要求重新查询。详见 [工具说明与扩展约定](docs/tools.md)。

## SMART 设置

SMART 使用各平台原生接口，不再依赖 libatasmart、smartctl 或 nvme-cli；`LTASKMGR_SMARTCTL` 不再使用。

- Linux：SATA/ATA 通过 `SG_IO` 的只读 ATA PASS-THROUGH 查询，NVMe 通过 `NVME_IOCTL_ADMIN_CMD` 读取健康日志。
- Windows：通过 `DeviceIoControl` 查询物理磁盘；SATA 使用 ATA PASS-THROUGH，失败时尝试 SCSI/SAT 直通，NVMe 使用存储协议属性查询。
- macOS：通过 IOKit SMART 插件读取。ATA 使用 Xcode/Command Line Tools 的 SDK 声明；NVMe 优先使用 SDK 的 `NVMeSMARTLibExternal.h` / `NVMeSMARTLib.h`，缺少时使用内置兼容声明。兼容声明保留接口 UUID、COM 前缀、版本字段和保留槽，并在编译时检查 64 位布局。不需要安装 smartctl，也不需要修改系统 SDK。驱动未导出接口的设备保留读取错误与未知状态。

macOS 会沿磁盘的 IOKit 父节点继续查找 SMART 插件，不在第一个存储节点停止。NVMe 后端始终编入；读取失败时区分插件创建失败、接口查询失败和日志读取失败，并保留系统错误码。SDK 没有 NVMe 头文件不再导致后端被排除；是否能读取具体设备仍取决于驱动导出的接口和运行权限。

Windows 通常需要以管理员身份启动，Linux/macOS 通常需要 root 或适当设备访问权限。USB 转接盒、RAID 和部分控制器能否透传 SMART，取决于所用后端和设备支持。Linux 枚举物理 ATA/SCSI 块设备与 NVMe 控制器，不把分区重复显示为磁盘；NVMe 每个控制器读取一次健康日志。

程序仅执行只读扫描与查询，不启用 SMART、不启动自检、不修改磁盘设置。SMART 使用独立后台任务并缓存结果，自动更新和按 R 更新均不会阻塞普通系统采集。Linux NVMe/ATA 与 Windows ATA/SAT 命令设置 2 秒超时；Windows 存储属性查询与 macOS IOKit 调用遵循系统超时。原生调用不能像子进程一样强制终止，销毁采集器会等待当前调用返回。非交互快照最多额外等待 10 秒获取结果，查询未完成时显示读取状态。

SATA 显示 ID、属性名、归一化当前值、最差值、阈值和原始值，并校验数据页长度与校验和。可从 IDENTIFY 获取型号、固件与容量，从属性获取温度与通电计数。三平台共用解析器；读取不到健康状态时保持未知，不根据正常属性猜测健康。当前未接入 ATA 扩展错误/自检日志和设备统计页；厂商计数器保留原始值，不猜测属性 241/242 的单位，属性 9 显示原始计数，避免把厂商采用的分钟等单位误当作小时。

硬盘页只在对应整盘的速率行下方显示实际 SMART 警告；回车打开详情后固定显示累计写入量和坏块相关计数：ATA 属性 5 为已重映射扇区，属性 198 为离线扫描发现的无法纠正扇区；“纠正坏块数量”没有可靠的独立计数时显示 N/A。累计写入量未导出可靠单位时显示 N/A。NVMe 的介质/数据完整性错误另行显示，不换算为坏块数。详情中非零坏块计数、异常健康状态与故障属性使用红底白字；出现非零无法纠正扇区或 NVMe 介质错误、NVMe 估算剩余寿命低于 20%（已用寿命高于 80%）、温度达到 60 °C 时，对应整盘信息下方和 SMART 详情中使用红底白字告警。60 °C 是界面固定提示阈值，不代表设备厂商的安全上限；未导出或读取失败的数值不显示为零。

NVMe 显示关键警告、已用寿命、备用空间、累计读写量、介质错误与非正常关机等字段。16 字节计数器按 u128 读取；数据单元按每单位 512,000 字节换算。累计读写量按十进制自动换算为 B / KB / MB / GB / TB，保留两位小数，命令次数仍显示次数。未提供的数据不填零。健康状态保留设备报告，同时将已用寿命达到 100%、介质错误等情况标为“注意”。

## 跨平台能力

| 项目 | Linux | Windows | macOS |
| --- | --- | --- | --- |
| CPU、内存、进程、磁盘容量、网络 | 支持 | 支持 | 支持 |
| GPU 使用率 / 显存 | 驱动提供时支持 | 系统计数器提供时支持 | 系统提供时支持；统一内存显存容量可能为 N/A |
| 磁盘读写速率 | 支持 | 支持 | 支持 |
| 磁盘活动 / 空闲时间比例 | `/proc/diskstats` | 当前 N/A | 当前 N/A |
| SATA / NVMe SMART | 原生 SG_IO / NVMe ioctl | 原生 ATA、SAT / NVMe 存储协议查询 | IOKit SMART；NVMe 内置兼容声明，依赖驱动支持 |
| 温度 | hwmon；sysinfo thermal 回退 | 系统温度传感器、WDDM GPU 温度及 WMI ACPI 热区，设备依赖 | 系统 SMC / HID 接口，设备依赖 |
| 电压 / 电流 / 功率 / 风扇 | hwmon 导出时可用 | 系统通用 WMI 未提供可靠读数 | 当前未接入 |
| 请求结束 / 暂停 / 恢复 | 支持，受权限限制 | 当前不支持 | 支持，受权限限制 |
| 强制结束 | 支持，受权限限制 | 支持，受权限限制 | 支持，受权限限制 |

基础采集由 `sysinfo` 实现，Linux 扩展读取 `/sys/class/hwmon` 与 `/proc/diskstats`。Windows GPU 温度使用原生 `D3DKMTQueryAdapterInfo` 读取，通过 PCI 地址匹配显卡；支持提供该指标的 NVIDIA、AMD 等驱动。Windows 另在后台通过系统 PowerShell 查询 `root/wmi` 的 `MSAcpi_ThermalZoneTemperature`，只展示固件实际导出的 ACPI 热区温度和有效临界阈值；这些读数不等同于 CPU 核心温度。系统通用 WMI 没有可靠的风扇转速、电压、电流或功率接口，因此不会凭空显示这些值。GPU 能否显示占用和温度取决于硬件与驱动；程序不会安装驱动、自动提权或修改系统配置。缺少某项硬件接口不影响其余页面。

CPU 进程占用按整机总算力归一化为 0–100%；进程内存为 RSS，共享页可能重复计数。系统已用内存按总量减可用量计算。磁盘容量的“空闲空间”与设备“空闲时间比例”分别显示。分区/设备 I/O 可能重叠，不进行磁盘全局求和。

曲线按真实时间显示最近 60 秒，采样前和暂停期间不填造数据。刷新间隔是目标值；采集耗时也计入 I/O 速率。正常退出、Ctrl+C 和 Rust 错误返回会恢复终端模式；不可捕获的强制终止无法保证清理。

## 验证

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

测试覆盖真实系统采集、hwmon 单位换算、磁盘计数器、历史时间窗口、Unicode 终端裁剪、进程身份保护与操作确认、CLI 参数以及非交互快照。`.github/workflows/ci.yml` 配置了 Linux / Windows / macOS 的编译、测试与二进制产物；需要在远端实际运行后才能确认对应平台的结果。

## 结构

```text
src/main.rs       启动参数和事件循环
src/lib.rs        可复用的监控采集库
src/json.rs       CLI / C ABI 共用的 JSON schema
src/ffi.rs        C ABI 句柄、JSON 输出与内存释放
src/terminal.rs   Windows Console / Unix termios 与终端恢复
src/ui.rs         八个 Tab、键盘操作、图表和布局
src/tools/        内部可选工具注册、异步查询、SMB、NTP、WOL、S3、RDP 证书、ZFS、Btrfs 与 MD RAID
src/buses/        原生总线设备树与 PCIe 链路属性
src/collector.rs  跨平台采集线程与进程操作
src/hardware.rs   Linux hwmon
src/hardware_info.rs  内存型号与速度、CPU 信息和漏洞缓解状态
src/oui.rs        离线 OUI 数据库与最长前缀匹配
src/linux_disks.rs  Linux 块设备、挂载信息和磁盘 I/O
src/gpu_temperature.rs  Windows GPU 温度
src/gpu_dbus.rs   Linux D-Bus GPU 属性与后台缓存
src/gpu_sysfs.rs  Linux DRM GPU 枚举、PCI 去重和设备温度
src/smart.rs      SATA / NVMe SMART 扫描、解析与后台缓存
src/smart/raw.rs    共用 ATA / NVMe 日志解析与单位换算
src/smart/linux.rs  Linux ATA 只读直通与 NVMe 原生健康日志
src/smart/windows.rs  Windows DeviceIoControl SMART
src/smart/macos.rs  macOS IOKit SMART（SDK C 桥接）
src/model.rs      快照、速率与 60 秒历史
tests/cli.rs      可执行程序冒烟测试
```
"# ltaskmgr" 
