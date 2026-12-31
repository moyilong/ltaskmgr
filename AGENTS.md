# LTaskMgr 开发约定

本文件适用于整个仓库。用户当前明确要求优先；修改前先查看相关代码和文档，不把旧实现、示例版本号或某台机器的检测结果当作固定事实。

## 项目定位

- Rust 控制台任务与系统资源管理器，保留 Linux、Windows、macOS 兼容。不引入 Python、Qt 或图形桌面框架。
- 使用 Rust 2024 edition；最低 Rust 版本以 [Cargo.toml](Cargo.toml) 的 `rust-version` 为准。不要无意提高 MSRV。
- CLI、Rust 监控库和 C ABI 共用采集模型；内部可选工具属于可执行程序，不是外部动态库插件 ABI。
- 核心采集优先使用系统原生接口和现有依赖。内部工具允许调用外部程序，但依赖不存在时静默隐藏相应入口，不自动安装依赖或提权。
- UI 与用户文档主要使用中文。协议名、厂商原始字段和代码标识保持准确。

## 代码入口

| 范围 | 位置 |
| --- | --- |
| CLI 参数、初始化与事件循环 | [src/main.rs](src/main.rs)、[src/splash.rs](src/splash.rs) |
| 终端模式、按键与退出恢复 | [src/terminal.rs](src/terminal.rs) |
| Tab、布局、图表和键盘交互 | [src/ui.rs](src/ui.rs) |
| 采集器与快照/历史模型 | [src/collector.rs](src/collector.rs)、[src/model.rs](src/model.rs) |
| CPU、内存条、漏洞与缓解 | [src/hardware_info.rs](src/hardware_info.rs) |
| Linux 磁盘、GPU 和传感器 | `src/linux_disks.rs`、`src/gpu_sysfs.rs`、`src/gpu_dbus.rs`、`src/hardware.rs`、`src/vcgencmd.rs` |
| Windows GPU 温度、网卡厂商 | `src/gpu_temperature.rs`、`src/oui.rs` |
| SMART 平台后端与公共解析 | [src/smart.rs](src/smart.rs)、[src/smart/](src/smart/) |
| 总线设备树与 PCIe 属性 | [src/buses/](src/buses/) |
| 内部工具注册、任务与交互 | [src/tools/mod.rs](src/tools/mod.rs) |
| 外部命令发现、超时与取消 | [src/tools/command.rs](src/tools/command.rs) |
| 监控库、JSON 与 C ABI | [src/lib.rs](src/lib.rs)、[src/json.rs](src/json.rs)、[src/ffi.rs](src/ffi.rs) |
| C 头文件与示例 | [include/ltaskmgr.h](include/ltaskmgr.h)、[examples/monitor.c](examples/monitor.c) |
| 测试与发布脚本 | [tests/](tests/)、[scripts/](scripts/)、[.github/workflows/](.github/workflows/) |

用户说明见 [README.md](README.md)；工具行为见 [docs/tools.md](docs/tools.md)；输出接口见 [docs/json-api.md](docs/json-api.md)；发布与安装见 [docs/packaging.md](docs/packaging.md)。

## 数据与采集约定

- 保留未知、未导出、权限不足和真实零值之间的区别。不得把缺失值填成 0、把查询失败显示成“健康”或“无错误”。诊断应说明实际失败的来源。
- 硬件名称、型号、版本与能力来自真实接口；无法确认时显示未知或 N/A。固件表记录保留来源，不替代当前设备的运行状态。
- 累计计数器转换速率时处理首次采样、计数器重置、设备变化和实际经过时间。历史中的缺测保持断线，不凭空补点或跨暂停连接。
- Linux 磁盘按真实 block device 身份区分，结合主次设备号、别名和挂载信息去重，不以 mountpoint 作为磁盘身份。隐藏容量为 0 的 loop 磁盘。
- 网卡分别采集与展示，不把所有接口合并。OUI 匹配保留最长前缀语义，本地管理地址不冒充厂商全球分配地址。
- Linux GPU 的 DRM/sysfs 枚举、PCI 去重和 hwmon 温度关联独立于 Vulkan/D-Bus 是否可用。补充来源不覆盖已有有效原生读数；不假定 switcheroo-control 导出利用率。
- Linux 检测到 `vcgencmd` 时在后台采集树莓派固件的只读信息，放在传感器页，不新增独立工具或全局 Tab。温度、时钟和电压按真实单位作为数值读数；节流、内存分配、配置、版本和编解码器等保留来源与原始结果。不支持的查询或失败应显示实际返回信息，不把缺失解释成正常值；命令缺失时静默跳过，不安装或提权。限制查询时间与频率，避免阻塞常规采集和界面。
- SMART 保留 SATA/NVMe 与厂商属性的真实单位。读写总量使用合适的 K/M/G/T 单位显示；未知厂商计数器不能擅自套用扇区大小。
- 漏洞缓解状态来自操作系统报告。CPU 指令集表示当前进程可检测的支持情况，不据此推断硬件在所有运行环境下的能力。

## 界面约定

- 现有八个 Tab 为进程、系统资源、传感器、网卡、硬盘、系统信息、总线、工具。新增内部工具放在工具列表中，避免随意改变全局 Tab 顺序和快捷键。
- Tab 栏与内容之间空一行，内容与底部快捷键之间也空一行。不同资源使用清晰的框；不要重新加入采样率显示或常驻的平台实现说明。
- 首页 Tab 栏用白底黑字标识选中项、黑底白字标识其余项。普通文本优先使用白色；警告、关键状态、进程状态等确有语义的内容可保留区分色。切换、窄终端截断和 Unicode 宽度下仍须清楚显示选中范围。
- 工具列表每项一行：名称与介绍并排，介绍按列对齐。增加条目时同步考虑小窗口选择、滚动和页脚提示。
- CPU 指令集分为“支持”和“不支持”两组，各显示数量；只对支持项添加 `✔`，不支持项不加叉号。
- 内存条速率、型号和容量放在系统信息页，格式保持 `DIMM x  速率：… MT/s  型号：…  容量：…` 的信息结构。
- 网卡图表标注 RX/TX；MAC、厂家、连接速率放在同一行。磁盘页不增加无意义的“未挂载”占位提示。
- SMART 标签和值分别对齐。ZFS 相邻 pool 之间空一行。长路径、错误与缓解状态需要换行或滚动可读。
- 总线树保持父子关系、折叠与搜索状态，展示实际 PCIe 版本/宽度。刷新后按设备身份恢复选择，不按旧数组位置误选。
- 进程状态颜色与选中样式应同时可辨。结束进程仍须校验 PID 与启动时间，防止 PID 复用导致误操作。
- 按终端显示宽度处理 Unicode，过滤控制字符；交互模式退出/异常时恢复终端。启动 Logo 使用白色，只在交互初始化时显示；Logo 下方提示当前步骤（检查可用工具、启动系统采集、采集首个快照），首次快照到达后进入主界面。JSONL 和文本快照不显示 Logo 或初始化提示。

## 内部工具约定

- 工具的可用性检测、后台任务和页面状态在 `src/tools/` 内实现。新增工具同步更新注册、按键、页脚、CLI 帮助和工具文档。
- 使用后台查询，保持普通采集与 UI 响应。通过现有命令封装传递固定参数列表，不经 shell 拼接用户输入；保留超时、输出限制、取消及子进程回收。
- 只读监控工具与显式操作分开调度。自动刷新采用明确允许列表，不能因为新增了工具枚举值就自动执行它。
- SMB 显示本机服务端会话/共享/打开文件；Windows 使用 NetAPI，Linux/macOS 按需使用 `smbstatus`。
- ZFS、Btrfs、mdadm 查询只读状态。不要在查询中导入/挂载/修复卷、启动 scrub、重置错误计数或调整 RAID。Btrfs 的 Data/Metadata/System profile 分别展示，不虚构固定镜像配对。
- NTP 打开页面不自动查询；设置时间保留目标预览及 `y` 确认，Enter 默认取消。保留时间戳、响应来源、有效期和本机时钟变化校验。
- WOL 打开、编辑、保存、刷新均不发送；仅明确按 `s` 发送一次。成功表示 UDP 包已发出，不能显示为“设备已开机”。
- TPM 打开时查询，之后手动刷新，不自动轮询。仅使用 GetCapability/sysfs/固件表等只读路径；不初始化、清除、创建密钥或修改授权。macOS Secure Enclave 不作为 TPM 展示。
- CLI JSONL、快照和 C ABI 不启动这些工具操作，不触发 NTP 校时或 WOL 发送。

## 跨平台与原生接口

- 按操作系统和架构使用精确的 `cfg`；共享解析尽量独立于平台，使非目标平台也能运行夹具测试。至少考虑 x86_64、aarch64、GNU/musl 和 macOS SDK 差异。
- AArch64 检测宏只使用当前 MSRV 实际接受的名字。现有实现使用 `lse`、`rand`，通过 `sha3` 检测项展示 SHA3/SHA512；不要重新引入曾导致编译失败的 `atomics`、`rng` 或独立 `sha512` 宏参数。
- Linux `libc::ioctl` request 参数在 glibc/musl 下类型不同；保留从 `u32` 到推导 ABI 类型的转换，不固定写成 `c_ulong`，也不对高位 request 做会 panic 的有符号转换。
- SMART 使用原生 Linux ioctl、Windows DeviceIoControl 和 macOS IOKit。不要重新引入 smartctl/libatasmart 作为核心 SMART 后端依赖。
- macOS NVMe SDK 缺少头文件时使用已有兼容声明。接口布局、UUID、方法名与插件生命周期必须符合 SDK；SMART 接口使用完成前不能提前销毁插件。
- 每个 `unsafe` 块说明缓冲区、结构布局、句柄或生命周期依据。先验证响应长度、数量、偏移、字节序和返回码，再解释数据。
- 平台 API 不可用时保留可用的其他来源，不把系统/权限错误包装成硬件结论。

## JSON 与 C ABI

- 以 `src/json.rs` 和 [docs/json-api.md](docs/json-api.md) 为 schema 来源。保留整数精度、单位、`null` 语义和 JSONL 每行一个完整对象；stdout 不输出日志或 ANSI。
- C 导出、头文件、文档和示例需要一起维护。不要无意改变现有函数签名、调用约定、状态码或版本语义。
- 句柄遵循现有线程归属规则；库分配的字符串用 `ltaskmgr_string_free` 释放，不能交给 C `free`。保留空指针、输出指针别名、错误路径和释放行为的验证。
- 工具扩展通常不需要修改监控 schema 或 C ABI。需要改变接口时明确说明兼容性影响。

## 构建与验证

从仓库根目录执行。代码改动按影响范围选择测试；共享采集、平台接口或较大交互改动完成后运行完整检查：

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
git diff --check
```

- 开发中使用 `cargo fmt --all` 格式化。网络不可用且依赖已缓存时可加 `--offline`；不要为了绕过下载问题擅自更新依赖或锁文件。
- 小范围改动可先运行 `cargo test --locked --bin ltaskmgr tools::`、`cargo test --locked --bin ltaskmgr ui::tests` 或对应模块测试。纯文档/低影响布局改动不要求添加机械重复实现的测试。
- 协议和硬件解析测试覆盖截断、非法长度、错误码、缺失字段与单位；跨平台后端用夹具验证，明确区分解析测试、编译验证和真实硬件验证。
- NTP 测试使用本机 UDP 服务和注入的校时函数，不修改开发机器时间；WOL 测试发往 loopback，不唤醒局域网设备。进程操作测试只操作测试创建的子进程。
- C ABI 改动：构建 release 后运行 `bash scripts/check-c-api.sh` 或 PowerShell `./scripts/check-c-api.ps1`。
- 打包改动：运行 `./scripts/check-packaging.ps1`；工作流改动使用可用的 Actionlint。平台 ABI 与 macOS C 桥接命令以 [.github/workflows/ci.yml](.github/workflows/ci.yml) 为准。
- Windows 使用 MSVC/Visual Studio C++ 工具链；macOS 使用 Xcode Command Line Tools；musl 需要对应目标与链接器。默认静态 musl 的 `dropping unsupported crate type cdylib` 不表示 CLI 构建失败，musl 包不混入 glibc `.so`。
- 不声称未运行的 CI 或未接触的硬件已通过。受限会话、缺少驱动、Docker 或交叉工具链时，汇报已验证范围和剩余限制。

## 打包与发布

- [.github/workflows/release.yml](.github/workflows/release.yml) 的 tag 必须与 Cargo 包版本一致。开发版本和发布版本以 Cargo 元数据为准，不在多个地方维护独立版本号。
- `main` 上 `Cargo.toml` 包版本变化时，由 [.github/workflows/tag-version.yml](.github/workflows/tag-version.yml) 创建并推送对应 `v版本号` tag，再显式调度发布工作流；已有 tag 不移动，Cargo 版本未变时不打 tag。手动推送匹配的 tag 仍可发布。`GITHUB_TOKEN` 推送的 tag 不应依赖普通 push 事件触发下游工作流。
- [scripts/package-release.ps1](scripts/package-release.ps1) 生成 nFPM 规格、Homebrew formula 与 WinGet 清单；归档路径、架构和 SHA256 必须对应实际构建产物，缺失产物应失败，不填占位哈希。
- APK 指 Alpine 包，使用静态 musl CLI；DEB/RPM 使用 GNU 构建并声明相应 glibc 基线。保留包内 CLI、动态库、头文件和文档的归属约定。
- Homebrew/WinGet 元数据生成与向 tap/公共仓库提交是不同步骤。准备发布文件不等于已经发布；推送 tag、Release 或外部仓库提交须属于用户已授权范围。
- 生成产物放在 `dist/`、`target/` 或 `artifacts/` 等已忽略目录，不提交二进制、缓存或测试夹具输出。打包规则变更同步更新 [docs/packaging.md](docs/packaging.md)。

## 协作方式

- 开始前查看 `git status --short` 和相关 diff，保留用户已有修改、暂存内容与并行提交；不随意 reset、clean 或覆盖无关文件。
- 常规可逆修改直接完成并验证，不为已经授权的实现反复索要确认。汇报重点是改动、验证结果和实际限制。
- 使用仓库相对路径写文档，避免记录某位开发者的磁盘路径、临时会话、固定测试数量或短期机器错误。
- 改动功能或命令时维护相应文档入口，保持本文件为开发约定，不复制整份用户操作手册。

## 环境工具

以下为已有环境说明；不构成本项目的构建或运行依赖。

<!-- postman-cli:installation:start -->
Postman CLI is installed on this device, and can be used for API Engineering work.
<!-- postman-cli:installation:end -->
