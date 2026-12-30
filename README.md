<div align="center">

# PreySense

**Lightweight native Windows hardware control for Acer Predator & Nitro laptops.**

Built in Rust with Direct2D, DirectWrite, and zero runtime bloat.

[![Latest Release](https://img.shields.io/github/v/release/hammadzaigham/PreySense?style=flat-square&color=6ee7b7&labelColor=0b0f14)](https://github.com/hammadzaigham/PreySense/releases/latest)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20x64-7cb9f7?style=flat-square&labelColor=0b0f14)](#installation-and-usage)
[![License](https://img.shields.io/github/license/hammadzaigham/PreySense?style=flat-square&color=94a3b8&labelColor=0b0f14)](LICENSE)

[**Download Latest Release**](https://github.com/hammadzaigham/PreySense/releases/latest) &nbsp;·&nbsp; [Efficiency](#efficiency) &nbsp;·&nbsp; [Features](#features) &nbsp;·&nbsp; [Compatibility](#supported-hardware-and-compatibility) &nbsp;·&nbsp; [FAQ](#faq-and-troubleshooting)

<br>

<img src="pics/Dashboard.png" alt="PreySense Dashboard" width="880">

</div>

---

## Efficiency

PreySense is designed to stay out of your way while you work or game — a single portable executable with minimal background footprint.

<div align="center">

<img src="docs/benchmarks/efficiency-overview.svg" alt="PreySense v4.0.3.5 Efficiency Overview" width="880">

<br>

<img src="docs/benchmarks/memory-footprint.svg" alt="PreySense Memory Footprint" width="430">
&nbsp;
<img src="docs/benchmarks/cpu-utilization.svg" alt="PreySense CPU and Runtime Overhead" width="430">

</div>

| Scenario | Private Memory | Working Set | Observed CPU | Threads | Handles | Disk Writes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| **Tray idle** | `2.65 MiB` | `14.46 MiB` | `0%` | `6.8` | `198` | `0 B/s` |
| **Dashboard open** | `21.25 MiB` | `36.98 MiB` | `0.0813%` | `16.9` | `290` | `0 B/s` |

- **Executable size:** `8,928,768 bytes` (`8.52 MiB`) — single portable `PreySense.exe`.
- **Methodology:** Measured with [`scripts/Measure-PreySensePerf.ps1`](scripts/Measure-PreySensePerf.ps1) against `PreySense v4.0.3.5` Release (`--simulate=phn16s-71`, 3 s warmup, 15 s tray / 12 s dashboard sampling). Raw reproducible data: [`v4.0.3.5-tray.json`](docs/benchmarks/v4.0.3.5-tray.json) and [`v4.0.3.5-dashboard.json`](docs/benchmarks/v4.0.3.5-dashboard.json).
- *Observed `0%` idle CPU reflects sampling resolution and does not guarantee zero CPU usage. Simulated benchmarks measure application overhead only and do not claim physical GPU power savings.*

---

## Features

### Performance Modes & Hardware Tuning
Switch between Quiet, Balanced, Performance, and Turbo modes with per-mode CPU power limits (PL1/PL2), GPU power caps, PROCHOT thermal limits, and automatic AC/battery switching.

<p align="center">
  <img src="pics/Tuning.png" alt="CPU and GPU Tuning" width="48%">
  <img src="pics/Fans.png" alt="Fan Curve Editor" width="48%">
</p>

### Coupled Fan Control & Custom Curves
Every fan supports 0 RPM requests where hardware permits. Build custom multi-point software fan curves with linear interpolation, hysteresis, and decrease delay — or edit verified firmware thermal stages directly on supported models.

### RGB & Keyboard Lighting
Control per-key, 4-zone, and EC/HID lightbars with hardware effects, software animations, screen mirror, audio reactive, and typing overlays. Capture stays demand-driven so inactive effects consume no background capture resources.

<p align="center">
  <img src="pics/Lighting.png" alt="RGB and Keyboard Lighting" width="48%">
  <img src="pics/Overlay-Settings.png" alt="Overlay and Studio Customization" width="48%">
</p>

### Games Library & Per-Game Profiles
Detect installed games, launch with 2:3 portrait artwork, and automatically apply per-game power modes, CPU/GPU limits, and fan profiles — then cleanly restore your baseline on exit.

<p align="center">
  <img src="pics/Game-Tuning.png" alt="Game Tuning" width="48%">
  <img src="pics/Settings.png" alt="Settings and Personalization" width="48%">
</p>

### Native Overlay & Studio
Click-through Direct2D performance overlay with FPS, CPU/GPU telemetry, thermals, and customizable Studio layouts.

### Themes & Localization
14 built-in themes (including Dark, Light, Predator, and Glass) plus custom editable palettes, and full compile-time localization across **7 languages**: English (`en-US`), Simplified Chinese (`zh-CN`), Traditional Chinese (`zh-TW`), Hindi (`hi-IN`), Spanish (`es-ES`), French (`fr-FR`), and Turkish (`tr-TR`).

<p align="center">
  <img src="pics/Theme-Predator.png" alt="Predator Theme" width="32%">
  <img src="pics/Theme-Glass.png" alt="Glass Theme" width="32%">
  <img src="pics/Theme-Light.png" alt="Light Theme" width="32%">
</p>

---

## Supported Hardware and Compatibility

PreySense uses centralized, evidence-backed hardware profiles with explicit 3-state capability reporting (`Available`, `Unavailable`, `TemporarilyInaccessible`). Features that are not verified for your laptop's EC/BIOS are safely disabled rather than guessed.

See the detailed hardware documentation:
- [`docs/hardware/compatibility-matrix.md`](docs/hardware/compatibility-matrix.md)
- [`docs/hardware/compatibility-inventory.json`](docs/hardware/compatibility-inventory.json)
- [`docs/hardware/equivalence-evidence.md`](docs/hardware/equivalence-evidence.md)

**Warning:** Hardware control modifies EC/MSR/GPU settings directly. Unsupported models or modified firmware may behave differently. Live hardware verification is still pending for some EC/USB lighting variants (tracked in GitHub issues **#184** and **#204**).

---

## Installation and Usage

1. Download the latest portable `PreySense.exe` from [GitHub Releases](https://github.com/hammadzaigham/PreySense/releases/latest).
2. Place it in a dedicated writable folder (for example, `D:\Applications\PreySense\PreySense.exe`).
3. Run `PreySense.exe` as Administrator so hardware sensors and controls can initialize.

Configuration is stored in a single `preysense.json` file (SchemaVersion 5) next to `PreySense.exe`. Logs are written to a single bounded `preysense.log` (20 MB cap, trimmed automatically). No extra databases or background services are installed.

### Useful Command-Line Flags
```text
PreySense.exe --minimized                      Start minimized to the system tray
PreySense.exe --simulate=phn16s-71             Launch with simulated hardware data
PreySense.exe --selftest --simulate=phn16s-71  Run automated startup self-test
PreySense.exe --validate-layout=all --dpi=144  Validate UI layout and bounds
```

---

## FAQ and Troubleshooting

**Windows shows "Unknown Publisher" when running `PreySense.exe`.**

PreySense is distributed as an unsigned open-source portable binary. Verify the SHA-256 checksum published on the release page before running.

**Why is a hardware slider or mode disabled?**

PreySense disables controls that are not verified for your model's firmware, require AC power (such as battery calibration), or are temporarily inaccessible while the dGPU is asleep.

**Where are my settings stored?**

In `preysense.json` beside `PreySense.exe`. Unknown JSON keys are silently ignored at runtime.

**How do I report a bug or unsupported model?**

Open an issue on [GitHub Issues](https://github.com/hammadzaigham/PreySense/issues) with your laptop model, BIOS/EC version, and relevant excerpts from `preysense.log` (remove any personal paths first).

---

## Building from Source

Requires Windows 10/11 x64, Rust toolchain, and MSVC Build Tools.

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "build --release --locked -p preysense-app --bin PreySense"
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "nextest run --workspace --locked"
```

---

## License and Credits

Licensed under the [GNU General Public License v3.0 or later](LICENSE) (`GPL-3.0-or-later`).

PreySense builds on community reverse-engineering and firmware research, including contributions from the Acer-Firmware-Archive project and RaptorSense contributors (credited in individual source headers).
