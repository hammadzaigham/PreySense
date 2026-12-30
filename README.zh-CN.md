<div align="center">

<img src="assets/appicon.svg" alt="" width="72">

# PreySense

用一款便携式原生 Rust 应用，在 Windows 上管理宏碁 Predator 和 Nitro 笔记本的性能、散热、灯光和游戏配置。

[![Release](https://img.shields.io/github/v/release/hammadzaigham/PreySense?label=Release&style=flat-square&color=269B78)](https://github.com/hammadzaigham/PreySense/releases/latest)
![Windows 10 and 11 x64](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D4?style=flat-square)
[![GPL-3.0-or-later](https://img.shields.io/badge/GPL-3.0%2B-697588?style=flat-square)](LICENSE)

[**下载 PreySense.exe**](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe) · [用户指南](docs/user-guide/README.md) · [English](README.md)

<img src="pics/v4.0.3.5/Dashboard.png" width="500" alt="PreySense v4.0.3.5 主面板，显示模拟的温度、风扇转速、显示输出 GPU 和 240 Hz 刷新率">

</div>

## 资源占用

<p align="center">
  <img src="docs/benchmarks/efficiency-overview.svg" alt="v4.0.3.5 托盘空闲时的平均专用内存为 2.65 MiB，观测 CPU 占用为 0%，磁盘写入为 0 B/s。可执行文件大小为 8.52 MiB。" width="520">
</p>

以上为模拟 PHN16S-71 的 Release 构建实测值。空闲 CPU 显示为 0% 受采样精度限制。结果仅反映应用开销，无法据此推断实际续航。[测试方法、详细图表和原始数据](docs/benchmarks/README.md)

## 功能

下图使用模拟硬件读数和示例游戏库。展开各项查看截图，点击图片可查看原图。

<details>
<summary><strong>电源与显示</strong></summary>

可按机型和供电状态选择节能、安静、平衡、性能或极速模式，并为各模式设置 CPU 和 GPU 功耗上限。主面板显示当前驱动屏幕的 GPU。可手动选择刷新率，也可让内置屏幕在插拔电源时自动切换。

<p align="center">
  <img src="pics/v4.0.3.5/Tuning.png" alt="CPU 功耗限制、GPU 功耗上限与风扇控制" width="760">
</p>

</details>

<details>
<summary><strong>散热</strong></summary>

按 CPU 和 GPU 共享的温度档位自定义风扇曲线。在通过验证的固件上，还可以用高级档位编辑器调整每档的目标转速和切换延迟。

<p align="center">
  <img src="pics/v4.0.3.5/Fans.png" alt="调校窗口中的自定义风扇曲线" width="800">
</p>

<p align="center">
  <img src="pics/v4.0.3.5/Stages.png" alt="高级档位编辑器与双风扇目标转速" width="590">
</p>

</details>

<details>
<summary><strong>键盘灯光</strong></summary>

按键或分区配色，浏览灯效库，或在底色上叠加按键灯效。可用选项取决于键盘控制器。

<p align="center">
  <img src="pics/v4.0.3.5/Lighting.png" alt="四区键盘灯光编辑器与按键叠加灯效选项" width="790">
</p>

</details>

<details>
<summary><strong>游戏库与配置</strong></summary>

为游戏指定性能模式、功耗上限和风扇设置。游戏退出后，PreySense 会恢复之前的设置。

<p align="center">
  <img src="pics/v4.0.3.5/Games.png" alt="使用示例封面的游戏库" width="690">
</p>

<p align="center">
  <img src="pics/v4.0.3.5/GameTuning.png" alt="单个游戏的性能设置" width="440">
</p>

</details>

<details>
<summary><strong>性能悬浮窗</strong></summary>

在悬浮窗编辑器中选择布局，游戏时查看帧率、温度和功耗。鼠标点击会穿透悬浮窗，直接传递给游戏。

<p align="center">
  <img src="pics/v4.0.3.5/OverlayStudio.png" alt="悬浮窗布局预设与预览" width="455">
</p>

<p align="center">
  <img src="pics/v4.0.3.5/Overlay.png" alt="使用模拟 CPU、GPU 和帧率数据渲染的实时悬浮窗" width="506">
</p>

</details>

<details>
<summary><strong>电池与硬件诊断</strong></summary>

查看电池健康状况，在支持的机型上将充电上限设为 80%，并选择电池供电时的性能模式。硬件诊断可查看识别到的组件并导出报告。

<p align="center">
  <img src="pics/v4.0.3.5/Battery.png" alt="充电上限、电池健康与校准" width="395">
</p>

<p align="center">
  <img src="pics/v4.0.3.5/Diagnostics.png" alt="系统信息、固件版本与诊断报告选项" width="480">
</p>

</details>

<details>
<summary><strong>主题与快捷键</strong></summary>

可选 14 款内置主题，也可自定义配色。界面支持七种语言，可为性能模式、游戏和悬浮窗设置快捷键。

<p align="center">
  <img src="pics/v4.0.3.5/Personalization.png" alt="石墨灰主题、语言和温度单位" width="460">
</p>

<p align="center">
  <img src="pics/v4.0.3.5/Hotkeys.png" alt="快捷键与模式键行为" width="510">
</p>

</details>

## 支持的硬件

可用功能取决于宏碁笔记本的具体型号、BIOS、嵌入式控制器（EC）固件及供电状态。调整硬件设置前，请先在[兼容性列表](docs/hardware/compatibility-matrix.md)中核对完整型号。有关各项功能的验证情况，请参阅[硬件清单](docs/hardware/compatibility-inventory.json)和[固件验证依据](docs/hardware/equivalence-evidence.md)。

## 安装与使用

1. 下载适用于 Windows 10 或 11 x64 的 [PreySense.exe](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe)，放到单独的可写文件夹中。请用[发布页](https://github.com/hammadzaigham/PreySense/releases/latest)上的 `SHA256SUMS.txt` 核对文件的 SHA-256。
2. **请先关闭 PredatorSense 和 NitroSense。** 同时运行多款硬件控制软件可能导致风扇、电源和灯光设置相互冲突。
3. 以管理员身份运行 PreySense。关闭主面板后，程序会留在系统托盘。要完全退出，请在托盘菜单中选择**退出**。

## 指南与支持

[用户指南](docs/user-guide/README.md) · [文档中心](docs/README.md) · [社区讨论](https://github.com/hammadzaigham/PreySense/discussions) · [反馈问题](https://github.com/hammadzaigham/PreySense/issues/new/choose)

反馈硬件问题时，请提供机型、BIOS 和 EC 版本以及复现步骤。分享诊断报告或日志前请先检查并移除个人信息。请勿公开 `preysense.json`。

## 常见问题

**为什么找不到某个选项，或选项不可用？** 部分功能需要特定固件、外接电源或处于唤醒状态的 GPU。可在**设置 → 硬件诊断**中查看识别到的硬件。

**设置保存在哪里？** [配置文件](docs/configuration_json.md) `preysense.json` 与可执行文件位于同一目录。

**如何在不控制硬件的情况下体验界面？** 在单独的文件夹中运行 `PreySense.exe --simulate=phn16s-71`。

## 参与贡献、致谢与许可

构建步骤和参与方式请参阅[贡献指南](CONTRIBUTING.md)。感谢 RaptorSense 提供灯光引擎，TrueSense 提供键位映射，Faxcon 开展适配器功耗研究，Lucide 提供图标，以及 [Acer 固件档案库](https://github.com/hammadzaigham/Acer-Firmware-Archive)贡献者开展的固件研究。

[GPL-3.0-or-later 许可证](LICENSE) · [第三方声明](THIRD_PARTY_NOTICES.md) · [研究参考资料](docs/engineering-references.md)

PreySense 是独立项目，与宏碁无隶属关系。
