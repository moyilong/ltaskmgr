# 内部可选工具（v0.3）

工具通过第 8 个 Tab 打开，由可执行程序管理。监控库、JSONL、快照和 C ABI 不执行工具操作或修改系统时间。工具不会自动安装依赖；除用户确认后的 Windows UAC helper 外，不会提权。

## SMB 本机服务端状态

- Linux/macOS：检测 `smbstatus` 可执行文件。入口只在依赖存在时显示，安装依赖后重新启动程序即可发现。
- 首选 `smbstatus --json`，整理会话、共享连接和文件打开记录；不支持 JSON 选项的旧版本回退到原始表格。
- Windows：使用 `NetSessionEnum`、`NetShareEnum`、`NetFileEnum`，读取本机 SMB 服务端。此页不是客户端网络盘列表。
- 进入 SMB 工具时读取，在页面可见且未暂停时每 5 秒自动刷新；`r` 手动刷新，`Esc` 返回工具列表。表格支持滚动；列宽随终端调整。
- Samba 查询最多运行 5 秒，标准输出最多 4 MiB、错误输出最多 64 KiB。查询在后台运行，不阻塞普通系统采集。
- 空列表表示没有相应连接/记录；服务未启动或权限不足则显示错误，不把查询失败当作空列表。

## Velopack VPK 安装工具

系统中存在 `dotnet` 命令时显示入口；安装 VPK CLI 需要 .NET SDK 和可访问的 NuGet 官方源。页面显示命令与当前 PATH 中的 `vpk` 检测结果。按 `s` 预览，再按 `y` 执行；工具先读取当前用户的 .NET 全局工具列表，已有 `vpk` 时直接报告，否则运行 `dotnet tool install --global vpk --source https://api.nuget.org/v3/index.json`。`Enter`、`n` 或 `Esc` 取消。工具在后台安装到当前用户的 .NET 全局工具目录，不自动安装 .NET SDK，也不提权。安装命令最长等待 10 分钟；失败时显示实际输出。成功后重新打开终端并运行 `vpk --version` 验证。

## Node.js / Python / Rust 安装工具

三个独立入口仅在本机已有受支持包管理器时显示。Windows 使用 Chocolatey；Linux 优先使用 APT，其次 DNF、pacman、APK、Zypper；macOS 使用 Homebrew。工具不安装包管理器、不自动提权、不自行下载并执行安装脚本。每个页面展示包管理器、包名、当前 PATH 检测结果和将运行的命令。按 `s` 预览，再按 `y` 执行；`Enter`、`n`、`Esc` 默认取消。打开页面或普通监控刷新都不会安装软件。

Windows 包名为 `nodejs-lts`、`python`、`rust`。Linux/macOS 按当前包管理器使用 Node.js、Python 和 Rust 的系统包；APT 的 Python 还安装 `python3-venv`，Rust 安装 `rustc` 与 `cargo`。安装在后台执行，最长等待 30 分钟，缺少管理员/root 权限、软件源不可访问或包不存在时保留实际错误。包管理器返回成功后应重新打开终端，再检查可执行程序和版本；当前进程的 PATH 不会自动更新。安装一旦开始，退出页面或程序不保证回滚系统包管理器已经执行的步骤。

## 空项目初始化工具

工具页按本机已有运行环境显示入口和语言选项：Node.js 检测 `node`，Python 检测 `python3`、`python` 或 `py`，Rust 检测 `cargo`。打开页面后用 `↑↓` 选择语言、`Enter` 编辑项目目录、`s` 预览将创建的内容，只有按 `y` 才执行；`Enter`、`n` 或 `Esc` 取消确认。目标目录必须不存在或为空，工具不覆盖已有项目，也不下载依赖或安装运行环境。

- Node.js：创建 `package.json`、`index.js` 和 `.gitignore`，可用 `node index.js` 运行。
- Python：调用 `python -m venv` 创建 `.venv`，并创建 `main.py`、`.gitignore`。如果系统 Python 缺少 venv 模块，会显示实际错误。
- Rust：创建 Rust 2024 edition 的 `Cargo.toml`、`src/main.rs` 和 `.gitignore`，可在项目目录运行 `cargo run`。

目录名用于项目名，须以英文字母开头，仅含英文字母、数字、`-` 或 `_`。初始化在后台执行；如果执行中失败或取消，已创建的部分文件会保留在目标目录，便于查看原因后自行处理。工具不会自动清理或覆盖这些文件。

## Kernel dmesg（Linux/macOS）

安装系统 `dmesg` 命令后，工具列表显示此入口。打开页面立即在后台读取，此后仅在页面可见且未暂停时约每秒刷新一次；`r` 手动刷新。`↑↓`、`PgUp/PgDn` 和 `Home` 滚动查看历史，滚动时停止自动跳到末尾；按 `End` 恢复跟随最新。页面保留最近 2000 条日志，刷新时只追加新内容，退出页面后不继续查询。

Linux 使用 `dmesg --time-format=iso --color=never` 显示系统给出的本地日期时间；macOS 保留 `dmesg` 原始时间字段，并在页首显示本次读取的本地时间，不把读取时间当成旧日志的发生时间。无法执行命令、无权限或输出超出限制时显示实际错误，不显示为空日志。工具只读取日志，不清空内核环形缓冲区，也不自动提权。

## 磁盘循环写入测试

在工具列表打开后填写已有的目标目录与每轮容量（默认 256 MiB，范围 1 MiB 到 64 GiB）。按 `w` 查看目标并按 `y` 确认后，后台反复写入、同步并逐字节验证测试文件，直到按 `x` 停止。按 `v` 可单独验证该目录已有的测试文件；按 `g` 将本次运行的写入速度样本保存为 CSV。入口不会自动开始写入。

测试文件只放在目标目录的 `.ltaskmgr-disk-test` 子目录中。`manifest.txt` 记录测试版本和预期大小，`data.bin` 保存测试数据；重测会替换这两个测试文件，不删除目标目录中的其他内容。已有测试文件长度或内容不符时显示失败偏移，读取或写入失败显示原始错误。CSV 保存在同一子目录的 `speed.csv`，列为轮数、已写入 MiB 和速度 MiB/s。停止在一轮中途时可能留下未完成的文件，独立验证会报告长度不符；重新运行写入可覆盖这组测试数据。写后读取可能受到操作系统缓存影响，不能单凭此结果判定介质的真实持久性。

## NTP 时间校对

1. 打开 NTP 工具，按 `e` 编辑服务器。默认字段为 `pool.ntp.org`，打开页面本身不会发出查询。
2. `Enter` / `r` 查询时间；默认使用 UDP 123。支持 IPv4、IPv6 和自定义端口。
3. 核对响应地址、服务器时间、偏差、时延和 Stratum。
4. 按 `s` 打开确认页面；只有 `y` 执行校时，`Enter` / `n` / `Esc` 取消。

使用 NTPv4 客户端请求，接受 v3/v4 服务端响应。校验响应长度、模式、源地址、原始请求时间戳、同步标志、层级和时间戳顺序；报告 KoD 拒绝消息。偏差采用四时间戳计算，处理 2036 年 NTP 时间戳回绕。每个解析到的地址最多等待 2 秒，最多尝试 4 个地址；主机名解析遵循系统 DNS 超时。

设置时用单调时钟补偿查询后经过的时间，拒绝超过 30 秒的结果，或查询后已被其他服务调整的系统时间。界面统一显示 UTC；Linux/macOS 调用 `clock_settime(CLOCK_REALTIME)`，Windows 调用 `SetSystemTime`。校时是立即调整系统时钟，已有系统时间同步服务可能随后继续校正。

查询是普通、未认证的 NTP，不提供 NTS；它是手动校对工具，不替代长期运行的系统时间同步服务。使用可信的 NTP 服务器。普通用户通常可查询，设置时间需 root/CAP_SYS_TIME 或 Windows 管理员/校时权限。

## WOL 网络唤醒

原生 UDP 实现，Linux、Windows、macOS 均可使用，不需要 `wakeonlan` / `etherwake` 等外部命令。

1. 在工具列表打开「WOL 唤醒」。`↑↓` 选择字段，`Enter` / `e` 编辑；编辑中的 `Enter` 只保存，`Esc` 丢弃修改。
2. 填写目标网卡的 MAC，支持 `AA:BB:CC:DD:EE:FF`、`AA-BB-CC-DD-EE-FF` 或连续 12 位十六进制；拒绝全零、广播和组播 MAC。
3. 目标 IPv4 默认为 `255.255.255.255`，UDP 端口默认为 `9`（也可指定 `7` 等端口）。多网卡时可设置子网广播地址，例如 `192.168.1.255`，并填写本机网卡 IPv4；`0.0.0.0` 或留空表示自动选路。也支持已知目标 IPv4 的 UDP 单播。
4. 按 `s` 才发送一次标准 Magic Packet：6 字节 `FF` 加目标 MAC 重复 16 次，共 102 字节。发送在后台执行，超时或绑定失败显示实际错误。页面打开、`r` 和自动刷新均不发送。

WOL 没有响应确认，“已发送”不表示设备已开机。目标固件/网卡必须启用 WOL，并能在关机/睡眠状态收包；通常使用同一局域网广播，跨网段需要网络设备允许相应转发。工具不更改本机或目标的 WOL 配置。字段保留到本次程序退出，`PgUp/PgDn` 可滚动查看结果。

## TPM 信息（系统信息页）

TPM 信息显示在第 6 个「系统信息」Tab。启动采集器时读取一次，不在页面中轮询，也不需要安装 `tpm2-tools`。

- Windows：`Tbsi_GetDeviceInfo` 读取 TPM 版本和接口类型；通过 TBS 提交 TPM 1.2/2.0 `GetCapability`，读取厂商、规范修订、固件和状态属性。TBS 失败时仍尝试显示 SMBIOS 固件记录，明确标记来源，不据此断言 TPM 当前已启用。
- Linux：枚举 `/sys/class/tpm/tpmN`，保留驱动、硬件标识及已导出的状态；优先通过 `/dev/tpmrmN` 查询，节点不存在时使用 `/dev/tpmN`。节点权限不足时仍显示已有的 sysfs 信息。设备查询可取消，每个设备设 5 秒期限。
- 型号优先呈现 TPM 的厂商描述和 SMBIOS Type 43 的型号描述。固件表字段明确标记来源；多设备无法匹配、型号未导出时不猜测具体芯片。TPM 2.0 固件两个 32 位字段保留十六进制原始值，避免套用不适合该厂商的版本号拆分规则。
- 状态包括系统实际返回的所有者/背书授权是否设置、层级启用和锁定状态；没有返回的字段不默认为“否”或“健康”。Windows 同时显示 TBS 接口类型，Linux 可显示内核的 enabled/active/owned 等属性。
- macOS 未提供标准 TPM 查询接口。Secure Enclave 不等同于 TPM，页面说明此平台限制。

只使用查询命令，不初始化/清除 TPM、不创建密钥、不修改授权或固件设置，也不读取密钥和证明身份材料。此信息页不会给出系统是否满足 Windows 11、BitLocker 或安全启动要求的推断。

## Windows 系统工具

仅在 Windows 且系统 Windows PowerShell 存在时显示。打开页面后台读取当前用户、管理员权限、Windows 版本、WSL/虚拟机组件、WSL 应用包、远程桌面与可选应用状态；`r` 手动刷新，不自动轮询。权限不足显示实际错误，不把未读取当作未启用。

`↑↓` / `PgUp/PgDn` 选择操作，`Enter` 打开目标和影响预览，只有 `y` 才执行，`Enter` / `n` / `Esc` 取消。`d` 查看完整状态、所选应用包及操作输出，在详情页用方向键和翻页键滚动。切换全局 Tab 会取消待确认的操作。

| 操作 | 行为 |
| --- | --- |
| 启用 WSL2 组件 | 启用 Windows Subsystem for Linux、Virtual Machine Platform，禁止自动重启；可能需要手动重启和在固件中开启 CPU 虚拟化。 |
| 安装 WSL | 调用系统 `wsl --install --no-distribution`，不附带 Linux 发行版。 |
| 设置默认 WSL2 | 调用 `wsl --set-default-version 2`，不转换已有发行版。 |
| 安装 Ubuntu | 检查所需组件已启用，设置默认 WSL2，再安装 Ubuntu；不自动启动，首次打开 Ubuntu 时创建 Linux 用户。 |
| 开启远程桌面 | 检查支持远程桌面主机的 Windows 版本，开启 NLA、TermService 和内置 TCP/UDP 规则；规则限定域/专用网络、本地子网，不开放公用网络。家庭版不绕过系统限制。 |
| 关闭远程桌面 | 禁止远程桌面连接并关闭对应内置规则；可能断开当前远程会话。 |
| 删除所有垃圾应用 | 按同一白名单批量处理当前用户的 Copilot、微软电脑管家、Clipchamp、资讯、天气、纸牌、Xbox Game Bar、Microsoft 365 / Office Hub Appx 包。 |
| 卸载可选应用 | 逐项卸载当前用户的 Copilot、微软电脑管家、Clipchamp、资讯、天气、纸牌、Xbox Game Bar、Microsoft 365 / Office Hub Appx 包。 |

WSL 和远程桌面操作需要管理员权限。若 LTaskMgr 当前不是管理员，确认执行后会弹出 UAC，启动短时管理员 helper 执行固定操作，并把结果写回当前终端 UI；不会重新启动整个 TUI，也不会切换到 conhost。远程登录仍要求用户权限和凭据；域策略或其他自定义防火墙规则可能影响实际可达性。WSL 下载依赖网络与系统版本，旧版系统若不支持相应 `wsl` 参数会保留原始错误，不擅自换用第三方安装来源。

卸载按固定、精确 Appx 名称匹配，并在执行时重新查询当前用户的完整包标识；批量删除只是在同一白名单上逐项执行，不使用通配符、不操作其他用户、不删除系统预配包，也不移除 Edge、Microsoft Store 或系统安全组件。电脑管家等 Win32 安装版需通过 Windows「已安装的应用」卸载；Copilot 项不代表关闭 Microsoft 365 内置 Copilot。卸载可能丢失应用数据，可按需从 Microsoft Store 重新安装。

状态查询最多 60 秒；确认后的操作在后台运行，最多等待 30 分钟，输出受大小限制。请等待操作完成再退出：退出页面/程序不是回滚或取消已开始的系统操作，超时或失败也可能已执行部分步骤，应刷新状态后处理。不会自动重启系统。CLI JSONL、快照和 C ABI 均不执行这些操作。

后端脚本嵌入 Rust 程序，不需要在安装目录额外放置 `.ps1` 文件。`scripts/check-windows-tools.ps1` 通过模拟命令验证操作范围、管理员限制、WSL 参数与防火墙配置，不修改测试机系统。

## Windows 许可与激活

仅在 Windows 且系统自带 `cscript.exe`、`slmgr.vbs` 存在时显示。页面不会自动运行命令。选择 `/dli` 查看许可摘要、`/dlv` 查看详细状态与系统报告的激活计数、`/xpr` 查看激活到期时间，按 `Enter` 查询。计数是否出现取决于许可类型和 Windows 返回内容；工具保留原始输出，不把未返回的计数显示为零。

选择 KMS 主机或产品密钥后按 `Enter` 编辑，按 `s` 预览操作，再按 `y` 执行；选择激活后按 `Enter` 预览、`y` 执行 `/ato`。`Enter`、`n` 或 `Esc` 取消确认。对应命令为 `/skms`、`/ipk`、`/ato`，使用系统 `slmgr.vbs`，后台运行且每次最多等待 60 秒。实际设置和激活可能需要管理员权限及有效许可或网络连接，失败时显示命令输出。产品密钥输入在页面中掩码，操作完成后从表单清除；传给 `cscript.exe` 的参数仍可能被有权限查看进程命令行的用户看到。

## Windows 远程桌面证书

仅在 Windows 且系统 PowerShell 存在时显示。用于 Windows 内置 RDP-Tcp 侦听器，不配置 xrdp 或其他 TLS 服务。打开时查询当前绑定的证书指纹和主体；`r` 刷新。设置操作需要以管理员身份运行 LTaskMgr。

1. 选择 PFX 或 PEM。PFX 填证书文件及密码；PEM 填证书（可为 Nginx 使用的 fullchain PEM）和对应私钥文件，需本机能找到 `openssl.exe`。PEM 私钥目前需为未加密格式。
2. 按 `p` 预览主体、指纹和到期时间。工具检查私钥、有效期及证书的服务器身份验证用途；有 EKU 但不包含服务器身份验证的证书会被拒绝。
3. 按 `s` 查看影响，再按 `y` 将证书导入 `LocalMachine\My`、授予 `NETWORK SERVICE` 读取私钥的权限，并把证书指纹绑定到 RDP-Tcp。`Enter` / `n` / `Esc` 取消。执行前会再次读取证书并对比预览指纹。

密码通过子进程标准输入传递，不放入命令行；界面仅显示掩码。工具不启用远程桌面、不调整防火墙，也不删除旧证书。PEM 转换会在临时目录短暂生成 PFX 文件并在读取后删除。工具只导入并绑定叶证书；中间证书需已存在于系统证书库中。若导入或绑定中途失败，已导入的证书可能保留；请刷新状态确认。证书主机名须与客户端连接所用名称匹配，否则客户端仍可能提示身份不匹配。

## ZFS 存储

依赖 `zpool` 和 `zfs`，在 PATH、常见 sbin/bin 目录中检测。Linux/macOS/Windows 构建均可探测命令；实际查询需要对应平台的 OpenZFS 和已导入的池。未安装依赖时不显示入口。

- `zpool status -P -v`：池 → vdev（mirror、raidz1/2/3、dRAID 等）→ 设备的树形关系；保留 logs、cache、spares、special 等分类。显示各节点状态、READ/WRITE/CKSUM 错误计数、scrub/resilver 进度、诊断建议和永久错误对象。
- `zfs list -H -p -t filesystem,volume -o name,type,used,avail,refer,mountpoint`：单独显示数据集/卷层级、容量和挂载位置。数据集使用池空间，不伪造数据集与某个 vdev 的固定绑定。
- 只显示已导入池，不自动执行 import、scrub、clear 或修复。

## Btrfs 存储（Linux）

依赖 `btrfs`（btrfs-progs）。按 `filesystem show --raw` 的 UUID 识别文件系统，展示成员 devid、设备路径、容量、已分配空间和缺盘信息。结合 `/proc/self/mountinfo` 查找可访问的挂载点，以 UUID 合并同一文件系统的多个挂载。

- `filesystem usage`：保留 Data、Metadata、System（以及混合块组）的各自 RAID profile 和设备分配量；不会把整个文件系统强行标成一个 RAID 等级，也不会推断不存在的固定镜像配对。
- `device stats`：累计读写、flush、校验和 generation 错误计数，非零值突出显示。
- `scrub status`：读取最近一次 scrub 状态与错误，不启动 scrub 或清零计数。
- `subvolume list -a -p -u`：按 Parent ID 展示子卷树和 UUID；子卷包含关系不等同于快照来源关系。
- 未挂载的文件系统仍显示设备关系；依赖挂载点的详情标为未读取。权限错误保留原始诊断，未知状态不会显示为健康。

## MD RAID / mdadm（Linux）

依赖 `mdadm`。读取 `/proc/mdstat` 的阵列、成员角色、在线位图和 recovery/resync/reshape/check 进度；嵌套 MD 阵列展开成树。通过 sysfs 补充 RAID 级别、缺失成员数、元数据格式、同步扇区、校验不一致扇区数，以及成员 state/errors。

对每个阵列调用 `mdadm --detail /dev/md…`，显示 UUID、布局、chunk、成员槽位和错误状态。故障 `(F)`、备用 `(S)` 等角色标记予以保留。降级、故障、移除和非零错误突出显示；未能读取的详情保留错误。不会执行 assemble、create、manage、repair 或任何修改阵列的操作。

三种存储页均支持 `r` 刷新、`↑↓` / `PgUp/PgDn` 滚动、`Esc` 返回；长路径和诊断换行显示。后台单条命令超时 5 秒，标准输出上限 4 MiB、错误输出上限 64 KiB；一轮 30 秒后不再启动新查询。查询完成后等待 5 秒再自动刷新，仅在页面可见且未暂停时执行。大型列表设有展开上限，超限会显示诊断。

## S3 文件浏览器与 s3-cp

安装并配置 AWS CLI 后，工具列表出现「S3 文件浏览器」。打开时查询可访问的存储桶；`↑↓` 选择、`Enter` 进入存储桶或目录、`←` / `Esc` 返回上级、`r` 刷新、`n` 读取下一页。对象只显示路径与字节数，浏览器不会修改远端数据。查询在后台运行，单次超时 20 秒；权限或网络失败会显示 AWS CLI 的诊断。列表按页显示，进入目录后从第一页开始。

复制命令：`ltaskmgr s3-cp <源> <目标> [AWS s3 cp 选项]`。源和目标可以是本地路径或 `s3://存储桶/键`；例如 `ltaskmgr s3-cp ./backup.tar s3://my-bucket/backup.tar`，目录复制可附加 `--recursive`。命令直接调用 AWS CLI `s3 cp`，使用该 CLI 的凭据、区域与端点配置；错误退出状态会传回 LTaskMgr。缺少 AWS CLI 时命令报错，浏览器入口隐藏。CLI 复制不会由监控采样或打开浏览器自动触发。

## 扩展内部工具

`src/tools/mod.rs` 保存工具注册信息、可用性探测、独立界面状态和后台任务。新增工具时：

1. 在独立模块中实现依赖检测与操作，将可用工具加入注册列表；缺少可选依赖时不添加入口。
2. 只在用户打开/执行工具后启动操作，查询通过后台任务返回结果；外部程序使用固定参数列表，设置超时与输出上限，不通过 shell 拼接用户输入。
3. 界面操作与后端结果分离；会修改系统状态的操作必须在界面中显示具体目标，再由用户确认执行。
4. 为协议解析、异常响应、取消和修改前的校验编写测试；开发测试不修改真实系统时间。

当前工具随可执行文件编译，未定义外部动态库插件 ABI。扩展无需修改监控 JSON schema 或 C ABI。
