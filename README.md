<div align="center">

<img src="preysense-rs/assets/appicon.svg" alt="PreySense" width="76" height="76">

# PreySense

**A lightweight, native Rust alternative to Acer PredatorSense.**

Performance tuning, cooling, lighting, game profiles, and hardware monitoring in one standalone portable Windows application.

[**Download PreySense**](https://github.com/hammadzaigham/PreySense/releases/latest) · [User Guide](docs/user-guide/README.md) · [Release Notes](https://github.com/hammadzaigham/PreySense/releases) · [Discussions](https://github.com/hammadzaigham/PreySense/discussions) · [Documentation](docs/README.md) · [简体中文](README.zh-CN.md)

[![Latest release](https://img.shields.io/github/v/release/hammadzaigham/PreySense?label=Release)](https://github.com/hammadzaigham/PreySense/releases/latest)
![Windows x64](https://img.shields.io/badge/Windows-10%20%2F%2011-0078D4)
![Native Rust](https://img.shields.io/badge/Built%20with-Native%20Rust-DEA584)
[![License](https://img.shields.io/github/license/hammadzaigham/PreySense)](LICENSE)

<img src="pics/v4.0.0/Dashboard-Graphite.png" alt="PreySense v4.0.0 dashboard in Graphite theme" width="460">

</div>

## Getting started

PreySense **v4.0.0** is a native Rust rewrite distributed as a single standalone portable Windows x64 executable—**no .NET runtime or installer required**.

It is developed and tested primarily on the **Acer Predator Helios Neo 16S AI (PHN16S-71)**, with verified support across additional Predator and Nitro models. Controls appear automatically based on your detected hardware and firmware.

1. Download **[PreySense.exe](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe)** and place it in a permanent, writable local folder on Windows 10 or 11 (x64). No `.pdb` file is shipped alongside the release executable.
2. Close PredatorSense or NitroSense before opening PreySense so the two apps don't fight over the same controls. Optional [helper scripts](docs/scripts/) can pause Acer's background services if needed.
3. Run PreySense as administrator for tuning, fan control, and diagnostics.

Settings live in a compact **`preysense.json` (v5)** beside `PreySense.exe`, and logs live in `preysense.log`. Existing v4 configs are migrated automatically with an untouched v4 backup (`preysense.v4.bak.json`) kept alongside the file. A v4 rollback exporter exists in the app host (`preysense.v4.export.json`), though the Settings UI button is currently omitted in this build. Closing the dashboard keeps PreySense running in the system tray; use **Quit** from the tray menu or **Quit PreySense** in Settings to exit cleanly.

> See the [User Guide](docs/user-guide/README.md) for detailed feature instructions and the [latest release notes](https://github.com/hammadzaigham/PreySense/releases/latest) for what is included in the current downloadable build.

## v3.4.8.5 vs v4.0.0

Moving from .NET/WPF to native Rust cuts memory footprint, startup latency, binary size, and background overhead while keeping hardware controls and behavior intact.

<p align="center">
  <img src="pics/v4.0.0/benchmark-memory.svg" alt="Memory comparison: PreySense v3.4.8.5 vs v4.0.0" width="48%">
  <img src="pics/v4.0.0/benchmark-runtime.svg" alt="Startup, threads, handles, and tray idle CPU comparison: PreySense v3.4.8.5 vs v4.0.0" width="48%">
</p>

<div align="center">
<table>
<thead>
<tr>
<th align="left">Metric</th>
<th align="center">v3.4.8.5 (.NET 10)</th>
<th align="center">v4.0.0 (Native Rust)</th>
<th align="center">Result</th>
</tr>
</thead>
<tbody>
<tr><td align="left"><b>Executable size</b></td><td align="center">7.81 MiB (8.19 MB)</td><td align="center">8.10 MiB (8.49 MB)</td><td align="center">+3.6% larger</td></tr>
<tr><td align="left"><b>Startup (first window)</b></td><td align="center">1,500.4 ms</td><td align="center"><b>18.9 ms</b></td><td align="center"><b>79.4× faster</b></td></tr>
<tr><td align="left"><b>Tray idle RAM (private / WS)</b></td><td align="center">92.19 / 171.13 MiB</td><td align="center"><b>4.95 / 25.80 MiB</b></td><td align="center"><b>18.6× / 6.6× lower</b></td></tr>
<tr><td align="left"><b>Tray idle threads / handles</b></td><td align="center">38.3 / 793.2</td><td align="center"><b>16.4 / 419.4</b></td><td align="center"><b>57.2% / 47.1% fewer</b></td></tr>
<tr><td align="left"><b>Tray idle CPU</b></td><td align="center">0.44%</td><td align="center"><b>0.01%</b></td><td align="center"><b>44× lower</b></td></tr>
<tr><td align="left"><b>Dashboard RAM (private / WS)</b></td><td align="center">97.68 / 190.75 MiB</td><td align="center"><b>48.48 / 76.05 MiB</b></td><td align="center"><b>2.0× / 2.5× lower</b></td></tr>
<tr><td align="left"><b>Dashboard threads / handles</b></td><td align="center">38.4 / 825.6</td><td align="center"><b>32.7 / 558.9</b></td><td align="center"><b>14.8% / 32.3% fewer</b></td></tr>
<tr><td align="left"><b>Dashboard CPU</b></td><td align="center">0.16%</td><td align="center">0.43%</td><td align="center">Live 60 Hz animations</td></tr>
</tbody>
</table>
<sub><i>Measured on the same Windows 11 laptop using isolated disposable configs.</i></sub>
</div>

## Features

- **Firmware & Software fan curves:** Native fan table writes (zero polling), 0 RPM stop, and a 12-stage editor.
- **Real power & thermal tuning:** PL1/PL2 (5–250 W), Tau, PROCHOT, absolute GPU watt caps, Intel EPO override, and charger presets.
- **JSON-only `AdvancedCpuTuning`:** Optional `preysense.json` schema, driver support, and startup/resume runtime apply (`preysense-config` + `preysense-driver` + `preysense-core`/`preysense-app`) for per-P-core max turbo ratios on Intel hybrid Core processors (Alder, Raptor, Meteor, Arrow, and Panther Lake) via CPUID `0x1A`/`0x1F`, `MSR 0x194` lock check, and OC Mailbox `0x150` status/readback—no BIOS/EC hardcoding. `PHN16S-71` (`0xC6`) is live-verified; other listed models await live validation.
- **Live GPU switching:** Auto, Optimus, iGPU Only, dGPU, and BIOS dGPU Only.
- **Unified Lighting Studio:** 120+ effects (`Static Color`, `Custom Animation`, `Rainbow Wave`, `Color Wave`, `Edit as Animation`), audio and typing reactive, custom and procedural starter animations (`Waterfall`, `Spiral Galaxy`, `Radial Rainbow`, `Sweep`, `Pulse`, `Ripple`, `Rainbow Drift`, plus compact `Ping Pong`), v3.4.8.5 completion-driven zero-sleep pacing with stall-deadline protection (up to 60 FPS on supported keyboards/logos), and wired `AcerEcHidBacklight` (`0xA0`) timeout/rearm control (live hardware validation pending).
- **Boot customization:** Toggle **Boot Animation & Startup Sound** and apply a **Custom Boot Logo** under `Personalization -> Boot` on supported models (live validation across additional models remains open).
- **Game Launcher & auto-tuning:** Scans Steam, Epic, GOG, and Xbox with controller support (`Predator + G`) and auto-restores settings on exit.
- **Lightweight native overlay:** 18 distinct **Overlay Studio** layouts and 8 palettes, live FPS, frame time, temps, clocks, power, RPM, VRAM, RAM, and battery stats.
- **Display & battery care:** Refresh rate control, a single **Auto** refresh rate toggle (no split AC/battery Hz fields), LCD Overdrive, 80% charge limit, USB charging cutoff, and calibration.
- **Responsive native UI & animations:** Smooth 60 Hz squash-and-stretch switches, rolling odometer telemetry readouts, liquid sliding tab underlines, and subtle micro-interactions that respect Windows animation settings and stop completely when hidden or idle.
- **Portable & clean:** Single standalone ~8.1 MiB (`8.49 MB`) `PreySense.exe` (no runtime or `.pdb` required), no Acer services, compact `preysense.json` v5 beside the executable (with automatic `preysense.v4.bak.json` backup), `preysense.log`, **14 themes + Custom Theme**, and **7 languages**.

## Screenshots

### Performance &amp; Cooling

| Tuning · Fans (Auto) | Tuning · Fans (Custom Curve) |
| :---: | :---: |
| <img src="pics/v4.0.0/Tuning.png" alt="Tuning and Fans window (v4.0.0)" width="410"> | <img src="pics/v4.0.0/Fans-Custom.png" alt="Software custom fan curve (v4.0.0)" width="410"> |

<p align="center">
  <strong>Advanced Stage Editor</strong><br>
  <img src="pics/v4.0.0/Fans-Advanced-Stage-Editor.png" alt="Advanced Stage Editor (v4.0.0)" width="380">
</p>

### Lighting &amp; Personalization

| Lighting Studio | Personalization &amp; Boot |
| :---: | :---: |
| <img src="pics/v4.0.0/Lighting.png" alt="Lighting Studio (v4.0.0)" width="480"> | <img src="pics/v4.0.0/Personalization.png" alt="Personalization and Boot settings (v4.0.0)" width="346"> |

### Games

| Games Library (25 Seeded Games) | Game Launcher (Favorites) |
| :---: | :---: |
| <img src="pics/v4.0.0/Games.png" alt="Games library with 25 seeded games (v4.0.0)" width="360"> | <img src="pics/v4.0.0/Game-Launcher.png" alt="Game Launcher with six favorite games (v4.0.0)" width="313"> |

### Overlay &amp; System

| Overlay Studio (18 Layouts) | Settings | Hardware Diagnostics |
| :---: | :---: | :---: |
| <img src="pics/v4.0.0/Overlay-Settings.png" alt="Overlay Studio settings (v4.0.0)" width="235"> | <img src="pics/v4.0.0/Settings.png" alt="Settings (v4.0.0)" width="265"> | <img src="pics/v4.0.0/Diagnostics.png" alt="Hardware Diagnostics (v4.0.0)" width="270"> |

### Battery &amp; Hotkeys

| Battery | Hotkeys |
| :---: | :---: |
| <img src="pics/v4.0.0/Battery.png" alt="Battery details and calibration (v4.0.0)" width="210"> | <img src="pics/v4.0.0/Hotkeys.png" alt="Hotkeys (v4.0.0)" width="298"> |

## Hardware compatibility

PreySense checks your laptop model, BIOS version, and supported controls before turning on low-level settings. Even when custom fan curves aren't available yet, diagnostics usually still work.

| Model | What works |
| --- | --- |
| **Predator PHN16S-71** | Firmware & Software fan curves, zero-RPM, Advanced Stage Editor, power/temperature tuning, charger presets, lighting, display, and diagnostics. |
| **Predator PHN16-73** | Firmware & Software fan curves, zero-RPM, Advanced Stage Editor, power/temperature tuning, lighting, and read-only charger info. |
| **Predator PHN16-71** | Firmware & Software fan curves, Advanced Stage Editor, power tuning, and diagnostics. |
| **Predator PH16-71 / PH18-71** | Firmware & Software fan curves, Advanced Stage Editor, power tuning, and charger presets (`PH18-71` write testing pending). |
| **Predator PH16-73** | Turbo/plugged-in Firmware & Software fan control, zero-RPM, and charger presets; other modes stay locked until verified. |
| **Predator PT314-51s** | Auto/Max/Software fan control, 3-zone RGB keyboard, Turbo key, 4-mode tuning, battery calibration, and refresh rate switching. |
| **Other Predator & Nitro models** | Supported modes, lighting, power limits, battery controls, and refresh rates are enabled automatically based on what your laptop reports. |

See [Hardware Compatibility](docs/hardware/compatibility-matrix.md) for the full list of tested models, versions, and open limitations. Issue `#184` (keyboard lighting reset after sleep) remains open; `#93`, `#94`, `#95`, `#99`, `#101`, `#185`, `#187`, `#188`, and `#189` are closed on GitHub.

## Reporting issues

[App bug](https://github.com/hammadzaigham/PreySense/issues/new?template=bug_report.yml) · [Hardware problem or new laptop](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml) · [Feature idea](https://github.com/hammadzaigham/PreySense/issues/new?template=feature_request.yml)

Follow the form instructions and attach the requested files (use [PreySense Probe](https://github.com/hammadzaigham/Acer-Firmware-Archive/releases/latest/download/PreySense-Probe.zip) for hardware issues). **Incomplete reports won't get a reply.** Never upload `preysense.json` or API keys.

## Build from source

Requires Windows x64, Rust (`x86_64-pc-windows-msvc`, pinned in `preysense-rs/rust-toolchain.toml`), and Visual Studio C++ build tools.

```powershell
git clone https://github.com/hammadzaigham/PreySense.git; cd PreySense
cargo build --release --manifest-path preysense-rs/Cargo.toml --bin PreySense
cargo test --manifest-path preysense-rs/Cargo.toml --workspace
```

The standalone executable is written to `preysense-rs/target/release/PreySense.exe`. The legacy C#/.NET solution (`PreySense.slnx`) remains in the repository for reference.

See [Contributing](CONTRIBUTING.md) and [Developer Docs](docs/developer/README.md).

## Acknowledgments

- [RaptorSense](https://github.com/aaronparayil/RaptorSense) (`GPL-3.0-or-later`): lighting engine, effects, audio/typing modes, and animations.
- [TrueSense](https://github.com/Order52/truesense) (`MIT`): `PH16-71` key map (via RaptorSense).
- [Faxcon](https://github.com/Faxcon): [acer-nitro-power-limit-unlock](https://github.com/Faxcon/acer-nitro-power-limit-unlock) research.
- [Lucide](https://github.com/lucide-icons/lucide): icons.

## License

Licensed under [GPL-3.0-or-later](LICENSE). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for third-party attributions. Not affiliated with Acer.
