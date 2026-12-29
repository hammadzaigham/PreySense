<div align="center">

<img src="PreySense.Frontend/appicon.svg" alt="PreySense" width="76" height="76">

# PreySense

**一款轻量级、原生的 Rust 版 Acer PredatorSense 替代工具。**

集性能调校、散热风扇控制、RGB 灯光、游戏配置与硬件监控于一体的单文件便携式 Windows 应用。

[**下载 PreySense**](https://github.com/hammadzaigham/PreySense/releases/latest) · [用户指南](docs/user-guide/README.md) · [更新日志](https://github.com/hammadzaigham/PreySense/releases) · [文档中心](docs/README.md) · [English](README.md)

[![Latest release](https://img.shields.io/github/v/release/hammadzaigham/PreySense?label=Release)](https://github.com/hammadzaigham/PreySense/releases/latest)
![Windows x64](https://img.shields.io/badge/Windows-10%20%2F%2011-0078D4)
![Native Rust](https://img.shields.io/badge/Built%20with-Native%20Rust-DEA584)
[![License](https://img.shields.io/github/license/hammadzaigham/PreySense)](LICENSE)

<img src="pics/v4.0.0/Dashboard-Graphite.png" alt="PreySense v4.0.0 石墨灰主题主面板" width="460">

</div>

## 快速开始

PreySense **v4.0.0** 已全面重写为原生 Rust 应用，仅需单个独立便携的 Windows x64 可执行文件——**无需安装 .NET 运行库或安装程序**。

主要基于 **Acer Predator Helios Neo 16S AI (PHN16S-71)** 开发与实机测试，同时为更多已验证的 Predator 与 Nitro 机型提供支持。应用会根据检测到的硬件与固件能力自动显示对应控制项。

1. 下载 **[PreySense.exe](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe)** 并放入 Windows 10 或 Windows 11 (x64) 上任意可写的本地目录。
2. 启动 PreySense 前请关闭官方 PredatorSense / NitroSense，以免同时抢占硬件控制接口。如有需要，仓库的 [OEM 服务辅助脚本](docs/scripts/) 中提供了可选工具。
3. 请以**管理员身份**运行 `PreySense.exe`，以启用完整的调校、风扇控制与硬件诊断功能。

所有配置保存在可执行文件同目录下的精简 **`preysense.json` (v5)** 中，日志保存在 `preysense.log` 中。已有 v4 配置会在首次启动时自动升级，并在同目录保留未修改的备份文件（`preysense.v4.bak.json`）。关闭主窗口后 PreySense 会继续驻留在系统托盘运行；可在托盘菜单点击 **Quit** 或在设置中点击 **Quit PreySense** 安全退出。

> 详细使用说明请参阅 [用户指南](docs/user-guide/README.md)，当前可下载版本的改动详情请参阅 [最新发布说明](https://github.com/hammadzaigham/PreySense/releases/latest)。

## v3.4.8.5 与 v4.0.0 对比

从 .NET/WPF 迁移至原生 Rust 大幅降低了内存占用、启动延迟与后台开销，同时完整保留了硬件控制与行为。

<p align="center">
  <img src="pics/v4.0.0/benchmark-memory.svg" alt="内存占用对比：PreySense v3.4.8.5 与 v4.0.0" width="48%">
  <img src="pics/v4.0.0/benchmark-runtime.svg" alt="启动时间、线程数、句柄数与托盘空闲 CPU 对比：PreySense v3.4.8.5 与 v4.0.0" width="48%">
</p>

| 指标 | v3.4.8.5 (.NET 10) | v4.0.0 (Native Rust) | 变化 |
| --- | ---: | ---: | --- |
| 可执行文件大小 | 7.81 MiB (8.19 MB) | 8.10 MiB (8.49 MB) | 增大 3.6% |
| 启动至首屏窗口 | 1,500.4 ms | 18.9 ms | 快 79.4× |
| 托盘空闲内存（私有 / 工作集） | 92.19 / 171.13 MiB | 4.95 / 25.80 MiB | 降低 18.6× / 6.6× |
| 托盘空闲线程 / 句柄 | 38.3 / 793.2 | 16.4 / 419.4 | 减少 57.2% / 47.1% |
| 托盘空闲 CPU | 0.44% | 0.01% | 更低的后台占用 |
| 主面板打开内存（私有 / 工作集） | 97.68 / 190.75 MiB | 48.48 / 76.05 MiB | 降低 2.0× / 2.5× |
| 主面板线程 / 句柄 | 38.4 / 825.6 | 32.7 / 558.9 | 减少 14.8% / 32.3% |
| 主面板 CPU | 0.16% | 0.43% | 含 60 Hz 实时动画 |

*在同一台 Windows 11 笔记本上使用独立临时配置实测。*

## 主要功能

- **固件与软件风扇曲线：** 原生风扇表写入（零轮询）、0 RPM 停转与 12 阶段编辑器。
- **硬核功耗与温度调校：** PL1/PL2（5–250 W）、Tau、PROCHOT、精确 GPU 瓦数上限、Intel EPO 频率覆盖与适配器预设。
- **实时显卡切换：** Auto、Optimus、仅核显、dGPU 与 BIOS dGPU Only。
- **统一灯光工作室：** 120+ 特效、音乐与按键律动、自定义动画，支持设备可达 60 FPS，并具备卡顿隔离保护。
- **开机外观自定义：** 在支持机型上的个性化 → 启动中开关**开机动画与启动音效**及设置**自定义开机 Logo**。
- **游戏启动器与自动调校：** 识别 Steam/Epic/GOG/Xbox，支持手柄（`Predator + G`），退出自动恢复设置。
- **轻量原生浮窗：** 全新 **Overlay Studio** 提供 18 种视觉布局、3 个分类页与九宫格定位，实时显示 FPS、帧时间、温度、频率、功耗、转速、显存、内存与电池状态。
- **屏幕与电池养护：** 刷新率切换（带单个**自动**开关及确认回退倒计时）、LCD Overdrive、80% 充电上限、USB 关机供电截止与电池校准。
- **流畅原生动画：** 60 Hz 弹性挤压拉伸开关、滚动数字里程表、标签滑块与微交互；遵循系统动画偏好，隐藏或空闲时零定时唤醒。
- **便携纯净：** 单个独立 ~8.1 MiB（8.49 MB）`PreySense.exe`（无需运行库或 `.pdb`），无需 Acer 服务，精简 `preysense.json` v5（自动备份 `preysense.v4.bak.json`），`preysense.log`，**14 套内置主题 + 自定义主题** 与 **7 种语言**。

## 界面预览

### 性能与系统

| 性能调校 | 监控浮窗设置 | 设置 |
| :---: | :---: | :---: |
| <img src="pics/v4.0.0/Tuning.png" alt="性能调校 (v4.0.0)" width="260"> | <img src="pics/v4.0.0/Overlay-Settings.png" alt="监控浮窗设置 (v4.0.0)" width="260"> | <img src="pics/v4.0.0/Settings.png" alt="设置 (v4.0.0)" width="260"> |

### 散热与风扇

| 风扇控制 (v4.0.0) | 软件风扇曲线 |
| :---: | :---: |
| <img src="pics/v4.0.0/Fans.png" alt="风扇控制 (v4.0.0)" width="320"> | <img src="pics/v4.0.0/Fans-Custom.png" alt="软件风扇曲线 (v4.0.0)" width="320"> |

| 固件原生风扇曲线 | 高级阶段编辑器 (v4.0.0) |
| :---: | :---: |
| <img src="pics/v3.4.8.2/Fans-Firmware.png" alt="固件原生风扇曲线 (v3.4.8.2)" width="320"> | <img src="pics/v4.0.0/Fans-Advanced-Stage-Editor.png" alt="高级阶段编辑器 (v4.0.0)" width="320"> |

### 灯光、个性化与主题

| 灯光工作室 (v4.0.0) | 个性化 (v4.0.0) | 效果库 |
| :---: | :---: | :---: |
| <img src="pics/v4.0.0/Lighting.png" alt="灯光工作室与实时预览 (v4.0.0)" width="260"> | <img src="pics/v4.0.0/Personalization.png" alt="个性化与启动设置 (v4.0.0)" width="260"> | <img src="pics/v3.4.5/Lighting-Gallery.png" alt="可搜索灯光效果库 (v3.4.5)" width="260"> |

| 自定义动画 | 顶盖 Logo | 掠夺者主题 |
| :---: | :---: | :---: |
| <img src="pics/v3.4.5/Lighting-Animations.png" alt="自定义动画时间轴编辑器 (v3.4.5)" width="260"> | <img src="pics/v3.4.5/Lighting-Cover-Logo.png" alt="顶盖 Logo 编辑器 (v3.4.5)" width="260"> | <img src="pics/Theme-Predator.png" alt="Predator 主题" width="260"> |

### 游戏

| 游戏库 (v4.0.0) | 游戏启动器 (v4.0.0) | 游戏独立调校 |
| :---: | :---: | :---: |
| <img src="pics/v4.0.0/Games.png" alt="游戏库 (v4.0.0)" width="260"> | <img src="pics/v4.0.0/Game-Launcher.png" alt="游戏启动器 (v4.0.0)" width="260"> | <img src="pics/v3.4.8.2/Game-Tuning.png" alt="游戏独立调校 (v3.4.8.2)" width="260"> |

> 未标注 `(v4.0.0)` 的截图暂保留自 `v3.4.x` 版本，待后续刷新。

## 硬件兼容性

PreySense 会先检测您的笔记本型号、BIOS/EC 版本与固件接口，再安全启用底层控制。即使某些固件写入功能暂时被安全锁定，只读硬件诊断通常仍可正常使用。

| 机型 | 已验证支持的功能 |
| --- | --- |
| **Predator PHN16S-71** | 固件与软件风扇曲线、零转速停转、高级阶段编辑器、功耗与温度调校、适配器功耗预设、RGB 灯光、显示与诊断。 |
| **Predator PHN16-73** | 固件与软件风扇曲线、零转速停转、高级阶段编辑器、功耗与温度调校、RGB 灯光以及只读适配器诊断。 |
| **Predator PHN16-71** | 固件与软件风扇曲线、高级阶段编辑器、功耗调校与诊断。 |
| **Predator PH16-71 / PH18-71** | 共享固件与软件风扇曲线、高级阶段编辑器、功耗调校与适配器预设（`PH18-71` 实机写入验证待完成）。 |
| **Predator PH16-73** | Turbo/AC 固件与软件风扇控制、零转速停转及适配器预设；其余模式在完成验证前保持安全锁定。 |
| **Predator PT314-51s** | 自动/最大/软件风扇控制、三分区 RGB 键盘、Turbo 键、四档性能调校、电池校准与刷新率切换。 |
| **其他 Predator 与 Nitro 机型** | 根据检测到的硬件支持情况，自动启用兼容的性能模式、灯光、功耗上限、电池控制与刷新率调节。 |

完整机型列表、固件版本与当前限制请参阅 [硬件兼容性列表](docs/hardware/compatibility-matrix.md)。Issue `#184`（睡眠唤醒后键盘灯光重置）仍处于开放状态；`#93`、`#94`、`#95`、`#99`、`#101`、`#185`、`#187`、`#188` 和 `#189` 已在 GitHub 关闭。

## 问题反馈

[应用 Bug](https://github.com/hammadzaigham/PreySense/issues/new?template=bug_report.yml) · [硬件问题或新机型](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml) · [功能建议](https://github.com/hammadzaigham/PreySense/issues/new?template=feature_request.yml)

按表单提示附上所需文件（硬件问题请用 [PreySense Probe](https://github.com/hammadzaigham/Acer-Firmware-Archive/releases/latest/download/PreySense-Probe.zip)）。**缺少必需文件的反馈将不会回复。** 切勿上传 `preysense.json` 或密钥。

## 从源码编译

需要 Windows x64、Rust（`x86_64-pc-windows-msvc`，版本固定于 `preysense-rs/rust-toolchain.toml`）和 Visual Studio C++ 生成工具。

```powershell
git clone https://github.com/hammadzaigham/PreySense.git; cd PreySense
cargo build --release --manifest-path preysense-rs/Cargo.toml --bin PreySense
cargo test --manifest-path preysense-rs/Cargo.toml --workspace
```

生成的独立可执行文件位于 `preysense-rs/target/release/PreySense.exe`。旧版 C#/.NET 解决方案（`PreySense.slnx`）暂保留在仓库中供参考。

详情见 [贡献指南](CONTRIBUTING.md) 与 [开发文档](docs/developer/README.md)。

## 开源致谢

- [RaptorSense](https://github.com/aaronparayil/RaptorSense)（`GPL-3.0-or-later`）：灯光引擎、特效、音乐/按键模式与动画系统。
- [TrueSense](https://github.com/Order52/truesense)（`MIT`）：`PH16-71` 键位映射（经由 RaptorSense）。
- [Faxcon](https://github.com/Faxcon)：[acer-nitro-power-limit-unlock](https://github.com/Faxcon/acer-nitro-power-limit-unlock) 研究。
- [Lucide](https://github.com/lucide-icons/lucide)：图标。

## 开源协议

采用 [GPL-3.0-or-later](LICENSE) 许可证。第三方致谢见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。与 Acer 无关。
