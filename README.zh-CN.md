<div align="center">

<img src="PreySense.Frontend/appicon.svg" alt="PreySense" width="76" height="76">

# PreySense

**一款轻量级、原生的 Acer PredatorSense 替代工具。**

集性能调校、散热风扇控制、RGB 灯光、游戏配置与硬件监控于一体的便携式 Windows 应用。

[**下载 PreySense**](https://github.com/hammadzaigham/PreySense/releases/latest) · [用户指南](docs/user-guide/README.md) · [更新日志](https://github.com/hammadzaigham/PreySense/releases) · [文档中心](docs/README.md) · [English](README.md)

[![Latest release](https://img.shields.io/github/v/release/hammadzaigham/PreySense?label=Release)](https://github.com/hammadzaigham/PreySense/releases/latest)
![Windows x64](https://img.shields.io/badge/Windows-10%20%2F%2011-0078D4)
![.NET](https://img.shields.io/badge/.NET-10-512BD4)
[![License](https://img.shields.io/github/license/hammadzaigham/PreySense)](LICENSE)

<img src="pics/v3.4.8.2/Dashboard-Graphite.png" alt="PreySense v3.4.8.2 石墨灰主题主面板" width="460">

</div>

## 快速开始

PreySense 主要基于 **Acer Predator Helios Neo 16S AI (PHN16S-71)** 开发与实机测试，同时为更多已验证的 Predator 与 Nitro 机型提供支持。应用会根据检测到的硬件与固件能力自动显示对应控制项。

1. 在 Windows 10 或 Windows 11 (x64) 上安装 [.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/download/dotnet/10.0)。
2. 下载 **[PreySense.exe](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe)** 并放入任意可写的本地目录。
3. 启动 PreySense 前请关闭或卸载官方 PredatorSense / NitroSense，以免同时抢占硬件控制接口。如有需要，仓库的 [OEM 服务辅助脚本](docs/scripts/) 中提供了可选工具。
4. 请以**管理员身份**运行 `PreySense.exe`，以启用完整的驱动/固件调校、风扇控制与硬件诊断功能。

无需安装。所有配置保存在可执行文件同目录下的 `preysense.json` 中，日志保存在 `preysense.log` 中。关闭主窗口后 PreySense 会继续驻留在系统托盘运行；可在托盘菜单点击 **Quit** 或在设置中点击 **Quit PreySense** 安全退出。

> 详细使用说明请参阅 [用户指南](docs/user-guide/README.md)，当前可下载版本的改动详情请参阅 [最新发布说明](https://github.com/hammadzaigham/PreySense/releases/latest)。

## 为什么选择 PreySense？

把 PredatorSense 和 NitroSense 隐藏或阉割的功能，装进 **一个仅 8 MB 的绿色单文件应用**，零后台全家桶。

| | |
| :--- | :--- |
| **真正的风扇控制**<br>在支持机型上可将自定义曲线直接写入笔记本固件风扇表（无需后台轮询），或使用带滞后、降速延迟与零转速停转（0 RPM）的软件实时曲线，并提供 12 阶段 **高级阶段编辑器**。 | **硬核功耗与温度调校**<br>分模式设置 CPU PL1/PL2（5–250 W）与 Tau、全局 CPU 温度墙（PROCHOT/TCC）、**精确 GPU 瓦数上限**、Intel EPO 频率覆盖、显卡模式切换（MUX / Advanced Optimus / 仅核显）以及适配器功耗预设。 |
| **统一灯光工作室**<br>内置 120+ 动态特效、音乐律动、按键响应与自定义动画时间轴，支持单键/四区/三区键盘、灯条、顶盖/机身 Logo 与模式键。在支持的 USB/HID 设备上可达 60 FPS，并可随性能模式自动同步配色。 | **游戏启动器与自动调校**<br>自动识别 Steam、Epic、GOG、Xbox 游戏库，配齐 2:3 竖版封面并支持手柄操控（`Predator + G`）。启动游戏自动切换性能、功耗与风扇方案，退出自动恢复原设置。 |
| **原生性能监控浮窗**<br>轻量级置顶监控浮窗，实时显示 FPS、帧时间、CPU/GPU 温度、频率、功耗、风扇转速、显存、内存与电池状态，零网页内核开销。 | **屏幕与电池养护**<br>支持内外屏刷新率切换、内置屏幕离电自动 60 Hz、LCD Overdrive 过驱、80% 充电上限、关机 USB 供电截止电量与固件电池校准。 |
| **轻量、便携与安全**<br>单个 `PreySense.exe` 免安装运行，无需任何官方后台服务。所有配置存于同目录 `preysense.json`（API 密钥经 Windows 加密保护），内置 9 套主题与自定义配色编辑器，支持 7 种语言。 | **透明硬件诊断**<br>内置硬件诊断窗口清晰展示机型支持情况，区分实时读数与已下发请求，并可导出已去除个人信息的诊断摘要。 |

## 界面预览

### 性能与系统

| 性能调校 | 监控浮窗设置 | 设置 |
| :---: | :---: | :---: |
| <img src="pics/v3.4.8.2/Tuning.png" alt="性能调校" width="260"> | <img src="pics/v3.4.8.2/Overlay-Settings.png" alt="监控浮窗设置" width="260"> | <img src="pics/v3.4.8.2/Settings.png" alt="设置" width="260"> |

### 游戏

| 游戏库 | 游戏启动器 | 游戏独立调校 |
| :---: | :---: | :---: |
| <img src="pics/v3.4.8.2/Games.png" alt="游戏库" width="260"> | <img src="pics/v3.4.8.2/Game-Launcher.png" alt="游戏启动器" width="260"> | <img src="pics/v3.4.8.2/Game-Tuning.png" alt="游戏独立调校" width="260"> |

### 散热与风扇

| 软件风扇曲线 | 固件原生风扇曲线 | 高级阶段编辑器 |
| :---: | :---: | :---: |
| <img src="pics/v3.4.8.2/Fans-Software-Custom.png" alt="软件风扇曲线" width="260"> | <img src="pics/v3.4.8.2/Fans-Firmware.png" alt="固件原生风扇曲线" width="260"> | <img src="pics/v3.4.8.2/Fans-Advanced-Stage-Editor.png" alt="高级阶段编辑器" width="260"> |

### 灯光与主题

| 灯光工作室 | 效果库 | 自定义动画 |
| :---: | :---: | :---: |
| <img src="pics/v3.4.5/Lighting.png" alt="灯光工作室与实时预览" width="260"> | <img src="pics/v3.4.5/Lighting-Gallery.png" alt="可搜索灯光效果库" width="260"> | <img src="pics/v3.4.5/Lighting-Animations.png" alt="自定义动画时间轴编辑器" width="260"> |

| 纯色与分区控制 | 顶盖 Logo | 掠夺者主题 |
| :---: | :---: | :---: |
| <img src="pics/v3.4.5/Lighting-Static.png" alt="静态纯色与分区涂色" width="260"> | <img src="pics/v3.4.5/Lighting-Cover-Logo.png" alt="顶盖 Logo 编辑器" width="260"> | <img src="pics/Theme-Predator.png" alt="Predator 主题" width="260"> |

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

完整机型列表、固件版本与当前限制请参阅 [硬件兼容性列表](docs/hardware/compatibility-matrix.md)。

## 问题反馈与硬件适配提交

请先查看 [现有 Issue](https://github.com/hammadzaigham/PreySense/issues)。**缺少必需文件或复现步骤的反馈将不会收到回复。**

- [反馈应用 Bug](https://github.com/hammadzaigham/PreySense/issues/new?template=bug_report.yml)：说明机型、PreySense 版本、操作步骤和结果，并附上 `preysense.log`（位于 `PreySense.exe` 同目录或 `%LOCALAPPDATA%\PreySense`）。
- [反馈硬件问题或请求适配新机型](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml)：附上 `preysense.log` 以及由 [PreySense Probe](https://github.com/hammadzaigham/Acer-Firmware-Archive/releases/latest/download/PreySense-Probe.zip) 生成的 ZIP 报告（解压后双击 **Create Report**，见 [快速开始](tools/hardware-research/USER-GUIDE.md#quick-start)）。仅粘贴应用内摘要不足以排查问题。
- [提交功能建议](https://github.com/hammadzaigham/PreySense/issues/new?template=feature_request.yml)：描述你想改进的功能。

上传前请检查文件是否包含个人信息，请直接拖拽附件上传，切勿上传 `preysense.json` 或任何密钥。

## 从源码编译

环境要求：Windows x64、PowerShell、[.NET 10 SDK](https://dotnet.microsoft.com/download/dotnet/10.0) 以及 Python 3.12+（用于 Probe 测试）。

```powershell
git clone https://github.com/hammadzaigham/PreySense.git
cd PreySense

# 编译便携版应用（输出至 dist\PreySense.exe）
powershell -NoProfile -ExecutionPolicy Bypass -File .github\publish.ps1

# 运行自动化测试
dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --filter "TestCategory!=Hardware" --blame-hang-timeout 15s
python -m unittest discover -s tools/hardware-research -p "test_*.py"
```

开发者可继续阅读 [开发文档](docs/developer/README.md)、[架构概览](docs/developer/architecture.md) 与 [添加硬件支持](docs/developer/adding-hardware-support.md)。

## 开源致谢

- **[RaptorSense](https://github.com/aaronparayil/RaptorSense)** by [aaronparayil](https://github.com/aaronparayil) 与贡献者（`GPL-3.0-or-later`）：提供软件灯光引擎、120+ 灯光特效、WASAPI 音频频谱与节拍检测、纯按键扫描码捕获钩子、物理键位几何布局以及 JSON 动画/配置方案系统。
- **[TrueSense](https://github.com/Order52/truesense)**（`MIT`）：`PH16-71` 单键键位映射表（`KeyMap.cs`，经由 RaptorSense 集成）。
- **[Faxcon](https://github.com/Faxcon)**：提供 Acer 固件适配器功耗上限与 ACTP 相关研究（包括 [acer-nitro-power-limit-unlock](https://github.com/Faxcon/acer-nitro-power-limit-unlock)）。
- **[Lucide](https://github.com/lucide-icons/lucide)**：应用矢量图标几何图形。
- 感谢所有提交诊断报告、参与测试、提供反馈与贡献代码的社区用户。

## 开源协议

自 **v3.4.5** 起，PreySense 作为自由及开源软件，依据 **GNU 通用公共许可证 v3.0 或更高版本（`GPL-3.0-or-later`）** 发布。详情请见 [LICENSE](LICENSE) 与 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。此前公开发布的版本（v3.4.3 及更早版本）仍按原发布时的 MIT 许可证授权。

PreySense 为独立开源项目，与 Acer（宏碁）官方无任何关联。
