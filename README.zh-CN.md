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

<img src="pics/v3.3.1/Dashboard-Graphite.png" alt="PreySense 石墨灰主题主面板" width="450">

</div>

## 快速开始

PreySense 主要基于 **Acer Predator Helios Neo 16S AI (PHN16S-71)** 开发与实机测试，同时为更多已验证的 Predator 与 Nitro 机型提供支持。应用会根据检测到的硬件与固件能力自动显示对应控制项。

1. 在 Windows 10 或 Windows 11 (x64) 上安装 [.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/download/dotnet/10.0)。
2. 下载 **[PreySense.exe](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe)** 并放入任意可写的本地目录。
3. 启动 PreySense 前请关闭或卸载官方 PredatorSense / NitroSense，以免同时抢占硬件控制接口。如有需要，仓库的 [OEM 服务辅助脚本](docs/scripts/) 中提供了可选工具。
4. 请以**管理员身份**运行 `PreySense.exe`，以启用完整的驱动/固件调校、风扇控制与硬件诊断功能。

无需安装。所有配置保存在可执行文件同目录下的 `preysense.json` 中，日志保存在 `preysense.log` 中。关闭主窗口后 PreySense 会继续驻留在系统托盘运行；可在托盘菜单点击 **Quit** 或在设置中点击 **Quit PreySense** 安全退出。

> 详细使用说明请参阅 [用户指南](docs/user-guide/README.md)，当前可下载版本的改动详情请参阅 [最新发布说明](https://github.com/hammadzaigham/PreySense/releases/latest)。

## 主要功能

- **性能与功耗：** 支持节能（Eco）、安静（Quiet）、平衡（Balanced）、性能（Performance）与极速（Turbo）模式（视电源状态与固件支持情况而定），支持分模式 CPU PL1/PL2/Tau 与温度墙调节、GPU 功耗上限、显卡直连 MUX / NVIDIA Advanced Optimus 切换以及已验证的电源适配器功耗预设。
- **散热与风扇：** 支持分模式的 **自动（Auto）**、**最大（Max）** 与 **自定义（Custom）** 风扇控制，提供软件线性风扇曲线（可调滞后与降速延迟）、已验证机型的固件原生 EC 曲线与高级阶段编辑器（Advanced Stage Editor），并在支持的机型上提供零转速（Zero-RPM）停转支持。
- **灯光与个性化：** 支持单键独立 RGB、四分区与三分区 RGB 键盘、灯条、顶盖/机身 Logo 及模式键灯效控制，内置丰富动态特效、音乐频谱律动、按键响应与分模式配色方案；提供 9 款应用主题（默认石墨灰 Graphite）及 7 种界面语言。
- **显示与电池：** 支持屏幕刷新率切换与内置面板离电自动 60 Hz 策略、LCD Overdrive 过驱响应、80% 电池充电限制、关机 USB 对外供电截止电量以及固件电池校准。
- **游戏与性能浮窗：** 自动扫描发现游戏库（Steam、Epic、GOG、Xbox 及自定义文件夹），内置支持手柄操控的游戏启动器（Game Launcher），支持按游戏自动应用性能/风扇方案并在退出游戏后自动恢复原有设置，提供可自定义的置顶性能监控浮窗。
- **硬件诊断：** 内置硬件诊断窗口，支持导出脱敏后的 Markdown 诊断报告。

## 界面预览

<details>
<summary>展开查看截图（主面板、风扇、游戏、灯光、性能浮窗、主题）</summary>

| 软件风扇曲线 | 固件原生风扇曲线 | 高级阶段编辑器 |
| :---: | :---: | :---: |
| <img src="pics/v3.3.4.3/Fans-Software-Custom.png" alt="软件风扇曲线" width="260"> | <img src="pics/v3.3.4.3/Fans-Firmware.png" alt="固件原生风扇曲线" width="260"> | <img src="pics/v3.3.4.3/Fans-Advanced-Stage-Editor.png" alt="高级阶段编辑器" width="260"> |

| 游戏库 | 游戏启动器 | 游戏独立调校 |
| :---: | :---: | :---: |
| <img src="pics/v3.3.1/Games.png" alt="游戏库" width="260"> | <img src="pics/v3.3.1/Game-Launcher.png" alt="游戏启动器" width="260"> | <img src="pics/v3.3.1/Game-Tuning.png" alt="游戏独立调校" width="260"> |

| 灯光工作室 | 效果库 | 自定义动画 |
| :---: | :---: | :---: |
| <img src="pics/v3.4.5/Lighting.png" alt="灯光工作室与实时预览" width="260"> | <img src="pics/v3.4.5/Lighting-Gallery.png" alt="可搜索灯光效果库" width="260"> | <img src="pics/v3.4.5/Lighting-Animations.png" alt="自定义动画时间轴编辑器" width="260"> |

| 纯色与分区控制 | Turbo 键灯效 | 顶盖 Logo |
| :---: | :---: | :---: |
| <img src="pics/v3.4.5/Lighting-Static.png" alt="静态纯色与分区涂色" width="260"> | <img src="pics/v3.4.5/Lighting-Turbo-Key.png" alt="Turbo 键灯效编辑器" width="260"> | <img src="pics/v3.4.5/Lighting-Cover-Logo.png" alt="顶盖 Logo 编辑器" width="260"> |

| 硬件调校 | 硬件诊断 | 掠夺者主题（Graphite / Light / Glass / Predator） |
| :---: | :---: | :---: |
| <img src="pics/v3.3.1/Tuning-UsbC.png" alt="硬件调校（支持 USB-C 供电显示）" width="260"> | <img src="pics/v3.3.1/Hardware-Diagnostics.png" alt="硬件诊断" width="260"> | <img src="pics/Theme-Predator.png" alt="Predator 主题" width="260"> |

| 性能监控浮窗 | 浮窗设置 | |
| :---: | :---: | :---: |
| <img src="pics/Overlay.png" alt="性能监控浮窗" width="260"> | <img src="pics/Overlay-Settings.png" alt="浮窗设置" width="260"> | |

</details>

## 硬件兼容性

PreySense 会先检测您的笔记本型号、BIOS/EC 版本与固件接口，再安全启用底层控制。即使某些固件写入功能暂时被安全锁定，只读硬件诊断通常仍可正常使用。

| 机型 | 已验证支持的功能 |
| --- | --- |
| **Predator PHN16S-71** | 主要参考平台：固件与软件风扇曲线、零转速停转、高级阶段编辑器、功耗与温度调校、适配器功耗预设、RGB 灯光、显示与诊断。 |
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

- **[RaptorSense](https://github.com/aaronparayil/RaptorSense)** by [aaronparayil](https://github.com/aaronparayil) 与贡献者（`GPL-3.0-or-later`）—— 提供软件灯光引擎、120+ 灯光特效、WASAPI 音频频谱与节拍检测、纯按键扫描码捕获钩子、物理键位几何布局以及 JSON 动画/配置方案系统。
- **[TrueSense](https://github.com/Order52/truesense)**（`MIT`）—— `PH16-71` 单键键位映射表（`KeyMap.cs`，经由 RaptorSense 集成）。
- **[Faxcon](https://github.com/Faxcon)** —— 提供 Acer 固件适配器功耗上限与 ACTP 相关研究（包括 [acer-nitro-power-limit-unlock](https://github.com/Faxcon/acer-nitro-power-limit-unlock)）。
- **[Lucide](https://github.com/lucide-icons/lucide)** —— 应用矢量图标几何图形。
- 感谢所有提交诊断报告、参与测试、提供反馈与贡献代码的社区用户。

## 开源协议

自 **v3.4.5** 起，PreySense 作为自由及开源软件，依据 **GNU 通用公共许可证 v3.0 或更高版本（`GPL-3.0-or-later`）** 发布。详情请见 [LICENSE](LICENSE) 与 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。此前公开发布的版本（v3.4.3 及更早版本）仍按原发布时的 MIT 许可证授权。

PreySense 为独立开源项目，与 Acer（宏碁）官方无任何关联。
