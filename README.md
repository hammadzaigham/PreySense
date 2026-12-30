<div align="center">

<img src="assets/appicon.svg" alt="" width="72">

# PreySense

Manage performance, cooling, lighting, and game profiles on Acer Predator and Nitro laptops. PreySense is a portable Windows app built in Rust.

[![Release](https://img.shields.io/github/v/release/hammadzaigham/PreySense?label=Release&style=flat-square&color=269B78)](https://github.com/hammadzaigham/PreySense/releases/latest)
![Windows 10 and 11 x64](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D4?style=flat-square)
[![GPL-3.0-or-later](https://img.shields.io/badge/GPL-3.0%2B-697588?style=flat-square)](LICENSE)

[**Download PreySense.exe**](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe) · [User guide](docs/user-guide/README.md) · [简体中文](README.zh-CN.md)

<img src="pics/v4.0.3.5/Dashboard.png" width="500" alt="PreySense v4.0.3.5 Dashboard with simulated temperatures, fan speeds, display GPU and 240 Hz refresh rate">

</div>

## Resource use

<p align="center">
  <img src="docs/benchmarks/efficiency-overview.svg" alt="v4.0.3.5 averaged 2.65 MiB private memory in the tray, with 0% CPU and 0 B/s writes observed. The executable is 8.52 MiB." width="520">
</p>

Measured with the Release build in PHN16S-71 simulation. The observed 0% idle CPU reflects sampling precision. These measurements cover app overhead and cannot predict battery life. [Method, detailed charts and raw data](docs/benchmarks/README.md)

## Features

Screenshots use simulated hardware readings and a sample game library. Expand a section to see its controls and select an image for full resolution.

<details>
<summary><strong>Power and display</strong></summary>

Choose Eco, Quiet, Balanced, Performance, or Turbo where available. Set CPU and GPU power limits per mode. The Dashboard shows which GPU drives the display. Choose a refresh rate manually or let the built-in panel switch with AC power.

<p align="center">
  <img src="pics/v4.0.3.5/Tuning.png" alt="CPU power limits, GPU power cap and fan controls" width="760">
</p>

</details>

<details>
<summary><strong>Cooling</strong></summary>

Set a custom fan curve with shared CPU and GPU temperature stages. On qualified firmware, the Advanced Stage Editor also exposes the fan targets and transition delays for each stage.

<p align="center">
  <img src="pics/v4.0.3.5/Fans.png" alt="Custom fan curve in Tuning" width="800">
</p>

<p align="center">
  <img src="pics/v4.0.3.5/Stages.png" alt="Advanced Stage Editor with CPU and GPU targets" width="590">
</p>

</details>

<details>
<summary><strong>Keyboard lighting</strong></summary>

Pick colors by key or zone, browse the effect gallery, and layer typing effects over a base color. Lighting options depend on the keyboard controller.

<p align="center">
  <img src="pics/v4.0.3.5/Lighting.png" alt="Lighting editor with four colored zones and a typing overlay selector" width="790">
</p>

</details>

<details>
<summary><strong>Games and profiles</strong></summary>

Launch a game with its own performance mode, power limits, and fan settings. PreySense restores your previous settings when the game exits.

<p align="center">
  <img src="pics/v4.0.3.5/Games.png" alt="Games library with sample cover art" width="690">
</p>

<p align="center">
  <img src="pics/v4.0.3.5/GameTuning.png" alt="Performance overrides for one game" width="440">
</p>

</details>

<details>
<summary><strong>Metrics overlay</strong></summary>

Choose a layout in Overlay Studio and track FPS, temperatures, and power while playing. The overlay lets clicks pass through to the game.

<p align="center">
  <img src="pics/v4.0.3.5/OverlayStudio.png" alt="Overlay Studio layout presets and preview" width="455">
</p>

<p align="center">
  <img src="pics/v4.0.3.5/Overlay.png" alt="Compact live overlay rendered with simulated CPU, GPU and FPS readings" width="506">
</p>

</details>

<details>
<summary><strong>Battery and diagnostics</strong></summary>

Check battery health, set an 80% charge limit where supported, and choose a mode for battery use. Hardware Diagnostics shows detected components and lets you export a report.

<p align="center">
  <img src="pics/v4.0.3.5/Battery.png" alt="Charge limit, battery health and calibration" width="395">
</p>

<p align="center">
  <img src="pics/v4.0.3.5/Diagnostics.png" alt="Detected system, firmware and diagnostic report controls" width="480">
</p>

</details>

<details>
<summary><strong>Themes and hotkeys</strong></summary>

Choose from 14 built-in themes or edit a custom palette. Switch between seven languages and assign shortcuts for modes, games, and the overlay.

<p align="center">
  <img src="pics/v4.0.3.5/Personalization.png" alt="Graphite theme, language and temperature preferences" width="460">
</p>

<p align="center">
  <img src="pics/v4.0.3.5/Hotkeys.png" alt="Keyboard shortcuts and mode key behavior" width="510">
</p>

</details>

## Supported hardware

Support varies by Acer model, BIOS, embedded controller firmware, and power source. Check your exact model in the [compatibility matrix](docs/hardware/compatibility-matrix.md) before changing hardware settings. The [hardware inventory](docs/hardware/compatibility-inventory.json) and [firmware evidence](docs/hardware/equivalence-evidence.md) explain which controls have been verified.

## Installation and use

1. Download [PreySense.exe](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe) for Windows 10 or 11 x64. Put it in a dedicated writable folder and verify its SHA-256 against `SHA256SUMS.txt` on the [release page](https://github.com/hammadzaigham/PreySense/releases/latest).
2. **Close PredatorSense and NitroSense first.** Running multiple hardware controllers together can cause conflicting fan, power, and lighting settings.
3. Run PreySense as administrator. Closing the Dashboard leaves it in the system tray. Choose **Quit** in the tray menu to exit.

## Guides and support

[User guide](docs/user-guide/README.md) · [Documentation center](docs/README.md) · [Discussions](https://github.com/hammadzaigham/PreySense/discussions) · [Report an issue](https://github.com/hammadzaigham/PreySense/issues/new/choose)

For hardware problems, include the model, BIOS and EC versions, and steps to reproduce. Review diagnostic reports and logs for personal information before sharing. Keep `preysense.json` private.

## FAQ

**Why is a control missing or disabled?** Some features require specific firmware, AC power, or an awake GPU. Check **Settings → Hardware Diagnostics** for the detected hardware.

**Where are my settings?** PreySense saves [configuration](docs/configuration_json.md) in `preysense.json` beside the executable.

**Can I try the interface without controlling my hardware?** Run `PreySense.exe --simulate=phn16s-71` from a separate folder.

## Contributing, credits and license

See [Contributing](CONTRIBUTING.md) for build instructions and ways to help. Thanks to RaptorSense for the lighting engine, TrueSense for key mapping, Faxcon for adapter power research, Lucide for icons, and the [Acer Firmware Archive](https://github.com/hammadzaigham/Acer-Firmware-Archive) contributors for firmware research.

[GPL-3.0-or-later](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md) · [Research references](docs/engineering-references.md)

PreySense is an independent project unaffiliated with Acer.
