<div align="center">

<img src="PreySense.Frontend/appicon.svg" alt="PreySense" width="76" height="76">

# PreySense

**A lightweight, native alternative to Acer PredatorSense.**

Performance tuning, cooling, lighting, game profiles, and hardware monitoring in one portable Windows application.

[**Download PreySense**](https://github.com/hammadzaigham/PreySense/releases/latest) · [User Guide](docs/user-guide/README.md) · [Release Notes](https://github.com/hammadzaigham/PreySense/releases) · [Documentation](docs/README.md) · [简体中文](README.zh-CN.md)

[![Latest release](https://img.shields.io/github/v/release/hammadzaigham/PreySense?label=Release)](https://github.com/hammadzaigham/PreySense/releases/latest)
![Windows x64](https://img.shields.io/badge/Windows-10%20%2F%2011-0078D4)
![.NET](https://img.shields.io/badge/.NET-10-512BD4)
[![License](https://img.shields.io/github/license/hammadzaigham/PreySense)](LICENSE)

<img src="pics/v3.3.1/Dashboard-Graphite.png" alt="PreySense dashboard in Graphite theme" width="450">

</div>

## Getting started

PreySense is developed and tested primarily on the **Acer Predator Helios Neo 16S AI (PHN16S-71)**, with verified support across additional Predator and Nitro models. Controls appear automatically based on your detected hardware and firmware.

1. Install the [.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/download/dotnet/10.0) on Windows 10 or 11 (x64).
2. Download **[PreySense.exe](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe)** and place it in a permanent, writable local folder.
3. Close PredatorSense or NitroSense before launching PreySense so they do not compete over hardware controls. Optional [OEM service helpers](docs/scripts/) are included if needed.
4. Run PreySense as administrator for driver- and firmware-backed tuning, fan control, and diagnostics.

No installer is required. Settings live in `preysense.json` beside `PreySense.exe`, and logs live in `preysense.log`. Closing the dashboard keeps PreySense running in the system tray; use **Quit** from the tray menu or **Quit PreySense** in Settings to exit cleanly.

> See the [User Guide](docs/user-guide/README.md) for detailed feature instructions and the [latest release notes](https://github.com/hammadzaigham/PreySense/releases/latest) for what is included in the current downloadable build.

## Features

- **Performance & Power:** Eco, Quiet, Balanced, Performance, and Turbo modes (as supported by power source and firmware), per-mode CPU PL1/PL2/Tau and thermal limits, GPU power cap, GPU MUX / NVIDIA Advanced Optimus switching, and verified AC adapter power presets.
- **Cooling:** Per-mode **Auto**, **Max**, and **Custom** fan control with Software linear curves (configurable hysteresis and decrease delay), native Firmware EC curves + Advanced Stage Editor on verified hardware, and zero-RPM support where supported.
- **Lighting & Personalization:** Per-key, 4-zone, and 3-zone RGB keyboards, light bars, cover logos, and mode keys with dynamic effects, audio-reactive modes, reactive typing, and per-mode palettes; nine application themes (Graphite default) and seven UI languages.
- **Display & Battery:** Display refresh-rate switching with optional automatic 60 Hz on battery for the built-in panel, LCD Overdrive, 80% battery charge limit, USB power-off charging cutoffs, and firmware battery calibration.
- **Games & Overlay:** Automatic game discovery (Steam, Epic, GOG, Xbox, and custom folders), controller-friendly Game Launcher, automatic per-game performance/fan profiles with session-exit restoration, and a customizable always-on-top performance overlay.
- **Diagnostics:** Built-in Hardware Diagnostics window with sanitized Markdown report export.

## Screenshots

<details>
<summary>View screenshots (Dashboard, Fans, Games, Lighting, Overlay, Themes)</summary>

| Software fan curve | Firmware fan curve | Advanced Stage Editor |
| :---: | :---: | :---: |
| <img src="pics/v3.3.4.3/Fans-Software-Custom.png" alt="Software fan curve" width="260"> | <img src="pics/v3.3.4.3/Fans-Firmware.png" alt="Firmware fan curve" width="260"> | <img src="pics/v3.3.4.3/Fans-Advanced-Stage-Editor.png" alt="Advanced firmware stage editor" width="260"> |

| Games | Game Launcher | Game Tuning |
| :---: | :---: | :---: |
| <img src="pics/v3.3.1/Games.png" alt="Game library" width="260"> | <img src="pics/v3.3.1/Game-Launcher.png" alt="Game Launcher" width="260"> | <img src="pics/v3.3.1/Game-Tuning.png" alt="Per-game tuning" width="260"> |

| Lighting Studio | Effect Gallery | Custom Animations |
| :---: | :---: | :---: |
| <img src="pics/v3.4.5/Lighting.png" alt="Unified Lighting Studio with live preview" width="260"> | <img src="pics/v3.4.5/Lighting-Gallery.png" alt="Searchable Lighting Effect Gallery" width="260"> | <img src="pics/v3.4.5/Lighting-Animations.png" alt="Custom Animation Timeline Editor" width="260"> |

| Static & Zone Control | Turbo Key | Cover Logo |
| :---: | :---: | :---: |
| <img src="pics/v3.4.5/Lighting-Static.png" alt="Static color and zone painting" width="260"> | <img src="pics/v3.4.5/Lighting-Turbo-Key.png" alt="Unified Turbo Key editor and live preview" width="260"> | <img src="pics/v3.4.5/Lighting-Cover-Logo.png" alt="Unified Cover Logo editor and Predator emblem preview" width="260"> |

| Hardware tuning | Hardware Diagnostics | Graphite / Light / Glass / Predator |
| :---: | :---: | :---: |
| <img src="pics/v3.3.1/Tuning-UsbC.png" alt="Tuning with USB-C power reporting" width="260"> | <img src="pics/v3.3.1/Hardware-Diagnostics.png" alt="Hardware Diagnostics" width="260"> | <img src="pics/Theme-Predator.png" alt="Predator theme" width="260"> |

| Performance overlay | Overlay settings | |
| :---: | :---: | :---: |
| <img src="pics/Overlay.png" alt="Performance overlay" width="260"> | <img src="pics/Overlay-Settings.png" alt="Overlay settings" width="260"> | |

</details>

## Hardware compatibility

PreySense detects your laptop model, BIOS/EC versions, and firmware interfaces before enabling low-level controls. Read-only diagnostics are often available even when firmware writes remain safely gated.

| Model | Verified Capabilities |
| --- | --- |
| **Predator PHN16S-71** | Primary reference platform: Firmware & Software fan curves, zero-RPM, Advanced Stage Editor, power/thermal tuning, AC adapter presets, lighting, display, and diagnostics. |
| **Predator PHN16-73** | Firmware & Software fan curves, zero-RPM, Advanced Stage Editor, power/thermal tuning, lighting, and read-only adapter diagnostics. |
| **Predator PHN16-71** | Firmware & Software fan curves, Advanced Stage Editor, power tuning, and diagnostics. |
| **Predator PH16-71 / PH18-71** | Shared Firmware & Software fan curves, Advanced Stage Editor, power tuning, and AC adapter presets (`PH18-71` physical write validation pending). |
| **Predator PH16-73** | Turbo/AC Firmware & Software fan control, zero-RPM, and adapter presets; remaining modes stay safely gated until validated. |
| **Predator PT314-51s** | Auto/Max fan control, 3-zone EC RGB, Turbo hotkey, 4-mode tuning, battery calibration, and display switching (ROM-only curves; custom curves stay gated). |
| **Other Predator & Nitro models** | Capability-based support for compatible WMI modes, lighting, power limits, battery controls, and display refresh rates. |

See the [Hardware Compatibility Matrix](docs/hardware/compatibility-matrix.md) for exact firmware hashes, supported variants, and open blockers.

## Reporting issues

Check [existing issues](https://github.com/hammadzaigham/PreySense/issues) first. **Reports missing the required files or steps won’t get a reply.** I need enough detail to reproduce the problem or check whether your laptop supports the feature.

- [Report an app bug](https://github.com/hammadzaigham/PreySense/issues/new?template=bug_report.yml) with your model, exact PreySense version, steps and what happened. Attach `preysense.log` from beside `PreySense.exe` or `%LOCALAPPDATA%\PreySense`. If startup fails before a log is created, include the error instead.
- For [hardware problems and new model requests](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml), attach the log and the ZIP created by [PreySense Probe](https://github.com/hammadzaigham/PreySense-Diagnostics/releases/latest/download/PreySense-Probe.zip). Follow the [quick start](tools/hardware-research/USER-GUIDE.md#quick-start) to generate it. The in-app summary alone isn’t enough.
- [Suggest a feature](https://github.com/hammadzaigham/PreySense/issues/new?template=feature_request.yml) for general improvements to the app.

Review files for personal information before uploading. Attach files instead of pasting their contents. Never share `preysense.json` or API keys.

## Build from source

Requirements: Windows x64, PowerShell, the [.NET 10 SDK](https://dotnet.microsoft.com/download/dotnet/10.0), and Python 3.12+ (for Probe tests).

```powershell
git clone https://github.com/hammadzaigham/PreySense.git
cd PreySense

# Build the portable application (outputs dist\PreySense.exe)
powershell -NoProfile -ExecutionPolicy Bypass -File .github\publish.ps1

# Run automated tests
dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --filter "TestCategory!=Hardware" --blame-hang-timeout 15s
python -m unittest discover -s tools/hardware-research -p "test_*.py"
```

Contributors: read the [Developer Documentation](docs/developer/README.md), [Architecture Overview](docs/developer/architecture.md), and [Adding Hardware Support](docs/developer/adding-hardware-support.md).

## Acknowledgments

- **[RaptorSense](https://github.com/aaronparayil/RaptorSense)** by [aaronparayil](https://github.com/aaronparayil) and contributors (`GPL-3.0-or-later`) — software lighting engine, 120+ effects, WASAPI loopback audio spectrum & beat detection, cell-only typing hook, physical layout geometry, and JSON animation/profile system.
- **[TrueSense](https://github.com/Order52/truesense)** (`MIT`) — `PH16-71` per-key cell map (`KeyMap.cs`, via RaptorSense).
- **[Faxcon](https://github.com/Faxcon)** — research into Acer firmware-enforced adapter power limits and ACTP, including [acer-nitro-power-limit-unlock](https://github.com/Faxcon/acer-nitro-power-limit-unlock).
- **[Lucide](https://github.com/lucide-icons/lucide)** — application icon geometry.
- Everyone who has contributed diagnostic reports, testing, feedback, and code.

## License

Beginning with **v3.4.5**, PreySense is free and open-source software licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)**. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Prior public releases (v3.4.3 and earlier) remain licensed under the MIT License as originally published.

PreySense is an independent project and is not affiliated with Acer.
