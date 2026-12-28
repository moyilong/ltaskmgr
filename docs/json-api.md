# JSONL 与 C ABI

CLI、Rust 库和 C 动态库共用采集代码及 schema version 1。不会进入终端模式或输出 ANSI 控制序列；无新增 Rust 依赖。

## CLI

```sh
ltaskmgr --jsonl --interval 1000 > monitor.jsonl
ltaskmgr --jsonl --interval 500 --count 2
```

每次采集输出一个完整的 UTF-8 JSON 对象，并以换行结尾、立即刷新 stdout。默认持续采集，Ctrl+C 停止；`--count N` 指定正整数次数。第一条等待一个采样周期，CPU 和 I/O 才能使用前后增量。间隔支持 500、1000、2000、5000 毫秒。`--snapshot` 是原有文本报告，与 `--jsonl` 互斥；单次 JSON 用 `--count 1`。错误写入 stderr，管道接收端关闭时正常退出。

## JSON 字段

| 顶层字段 | 内容 |
| --- | --- |
| `schema_version` | 当前为 1；消费者应允许增加新字段 |
| `application_version`, `platform` | 程序版本、操作系统 |
| `timestamp_unix_ms`, `elapsed_ms` | 输出快照的 Unix 毫秒时间戳、两次采集间的实际毫秒数 |
| `cpu` | 总使用率、每核心使用率、CPU 身份、频率、指令集支持、漏洞缓解状态 |
| `memory` | 已用/总/可用内存、交换空间、各内存条的速率/型号/容量 |
| `processes` | PID、启动时间、名称、用户、状态、命令行、CPU 使用率、内存 |
| `networks` | 每张网卡的 MAC/IP/厂商、链路速率、RX/TX 吞吐率 |
| `disks` | 块设备身份、挂载点、设备容量、文件系统空间、读写速率、活动/空闲百分比 |
| `gpus` | GPU 身份、使用率、显存、温度、默认/独立显卡标志 |
| `sensors` | 名称、类型、数值、单位、上限 |
| `smart` | `loading`、状态消息、设备、健康状态、指标、ATA 属性及错误 |
| `tpm` | TPM 设备、字段列表和读取诊断；不可用时为空列表或 notes |
| `buses` | `devices` 设备列表、枚举错误；每个设备含 `id` / `parent_id`、名称、型号、硬件 ID、驱动、总线、类型及 PCIe 当前/最大链路 |
| `notes` | 部分采集源不可用等诊断信息 |

容量和内存以整数 bytes 输出，吞吐量为 bytes/s，网卡连接速率为 bits/s，CPU 频率为 MHz，温度为摄氏度，百分比为 0–100。字段名注明单位；内存条 `speed` 保留系统报告的带单位字符串，例如 `5200 MT/s`。不具备数据的可选值为 `null`，集合无条目时为 `[]`。部分系统状态文字沿用原有报告。传感器单位在 `unit` 中；SMART 的 `values` 和 `attributes` 保留文本、设备原始含义及已经换算的单位，不保证所有厂商的计数器可统一为数值。

SMART 在后台更新，首条可能仍为 `loading: true`，无需阻塞整个采集。SMART 权限和后端与 TUI 一致：Linux 使用 SG_IO / NVMe ioctl，Windows 使用 DeviceIoControl，macOS 使用 IOKit SMART 接口；不调用外部 SMART 工具。macOS SDK 缺少 NVMe SMART 头文件时使用内置兼容声明，运行时仍需要驱动提供 SMART 接口。进程命令行、网卡地址及磁盘序列号也是采集输出的一部分。ATA 扩展错误/自检日志与设备统计页尚未接入，未知单位的厂商计数器只保留原始值。

总线拓扑每 10 秒刷新一次，`id` 与 `parent_id` 用于重建设备树；父设备不可见时可将该设备作为根节点。`pcie_current` / `pcie_maximum` 为可空对象，包含 `generation`（如 4）、`width`（如 16）和 `speed_gt_per_second`（如 16）。缺失链路信息为 null，不能据此判定设备属于传统 PCI。macOS 当前未读取 PCIe 链路状态。

TPM 信息在采集器创建时读取一次，使用与 TUI 系统信息页相同的只读后端。Windows 使用 TPM Base Services，Linux 使用 sysfs 和 TPM 设备节点；macOS 没有标准 TPM 查询接口时通过 notes 说明。字段值保留系统报告的文本和原始固件表来源，不推断 Windows 11、BitLocker 或安全启动结论。

## 构建与 C 调用

```sh
cargo build --release --locked
```

产物：Windows `ltaskmgr_monitor.dll` 和 MSVC 导入库 `ltaskmgr_monitor.dll.lib`；Linux `libltaskmgr_monitor.so`；macOS `libltaskmgr_monitor.dylib`。同一次构建也生成 CLI。

头文件为 `include/ltaskmgr.h`，完整示例为 `examples/monitor.c`。

```c
ltaskmgr_monitor *monitor = NULL;
char *json = NULL, *error = NULL;
if (ltaskmgr_create(1000, &monitor, &error) == LTASKMGR_OK) {
    if (ltaskmgr_sample_json(monitor, &json, &error) == LTASKMGR_OK) {
        puts(json);
        ltaskmgr_string_free(json);
    }
    ltaskmgr_destroy(monitor);
}
ltaskmgr_string_free(error);
```

`ltaskmgr_abi_version()` 返回 1。接口使用 C calling convention；状态码定义见头文件。`create` 初始化基线，`sample_json` 等待下一个间隔后采集，返回无末尾换行、NUL 结尾的 UTF-8 JSON。应复用采集器以保持 CPU/I/O 的增量。每个句柄只能在创建线程使用，不可并发调用；多个句柄彼此独立。

JSON 和错误字符串由库分配，必须分别调用 `ltaskmgr_string_free` 释放，不能用 C `free`。输出指针地址必须有效且互不重叠；调用前释放上次的输出，避免覆盖指针。错误参数可为 NULL。字符串有效期独立于句柄，直到主动释放。释放函数和 destroy 接受 NULL。销毁会取消并等待后台采集线程退出；所有句柄和字符串释放后才能卸载动态库。不要从 DllMain 中创建或销毁采集器。

在 Visual Studio 开发者命令提示符中：

```bat
cl /nologo /W4 /TC /Iinclude examples\monitor.c /Fetarget\release\monitor-c.exe /link target\release\ltaskmgr_monitor.dll.lib
target\release\monitor-c.exe
```

Linux：

```sh
cc -std=c11 -Iinclude examples/monitor.c -Ltarget/release -lltaskmgr_monitor -Wl,-rpath,'$ORIGIN' -o target/release/monitor-c
./target/release/monitor-c
```

macOS 的 rpath 改为 `-Wl,-rpath,@loader_path`。也可运行 `bash scripts/check-c-api.sh` 或 PowerShell `./scripts/check-c-api.ps1`，编译并验证 C 示例。

Rust 调用使用同一 library target：`ltaskmgr_monitor::Monitor::new(Duration::from_millis(1000))`，然后重复调用 `sample_json()`。
