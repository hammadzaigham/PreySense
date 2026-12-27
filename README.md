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

<img src="pics/v3.4.8.2/Dashboard-Graphite.png" alt="PreySense v3.4.8.2 dashboard in Graphite theme" width="460">

</div>

## Getting started

PreySense is developed and tested primarily on the **Acer Predator Helios Neo 16S AI (PHN16S-71)**, with verified support across additional Predator and Nitro models. Controls appear automatically based on your detected hardware and firmware.

1. Install the [.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/download/dotnet/10.0) on Windows 10 or 11 (x64).
2. Download **[PreySense.exe](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe)** and place it in a permanent, writable local folder.
3. Close PredatorSense or NitroSense before opening PreySense so the two apps don't fight over the same controls. Optional [helper scripts](docs/scripts/) can pause Acer's background services if needed.
4. Run PreySense as administrator for tuning, fan control, and diagnostics.

No installer is required. Settings live in `preysense.json` beside `PreySense.exe`, and logs live in `preysense.log`. Closing the dashboard keeps PreySense running in the system tray; use **Quit** from the tray menu or **Quit PreySense** in Settings to exit cleanly.

> See the [User Guide](docs/user-guide/README.md) for detailed feature instructions and the [latest release notes](https://github.com/hammadzaigham/PreySense/releases/latest) for what is included in the current downloadable build.

## Why PreySense?

Everything PredatorSense and NitroSense lock away, in **one portable 8 MB app** with zero background bloat.

| | |
| :--- | :--- |
| **True Fan Control**<br>Write custom curves straight into your laptop's built-in fan table so they run with zero background polling, or use real-time Software curves with hysteresis, decrease delay, and full 0 RPM fan stop on supported laptops. Includes a 12-stage **Advanced Stage Editor**. | **Real Power & Thermal Tuning**<br>Set per-mode CPU power limits (PL1/PL2 from 5 to 250 W, Tau), global CPU temperature limit (PROCHOT/TCC), **absolute GPU watt caps**, Intel EPO frequency overrides, live GPU switching (MUX / Advanced Optimus / iGPU Only), and charger power presets. |
| **Unified Lighting Studio**<br>120+ effects, music-reactive modes, typing effects, and a custom animation timeline across per-key, 4-zone, and 3-zone keyboards, light bars, lid/base logos, and Mode keys. Runs at up to 60 FPS on supported USB/HID hardware and syncs with your performance mode. | **Game Launcher & Auto-Tuning**<br>Automatically finds games from Steam, Epic, GOG, and Xbox with crisp 2:3 cover art and full controller support (`Predator + G`). Launches each game with its own mode, power limits, and fan curve, then restores your normal settings on exit. |
| **Native Performance Overlay**<br>Customizable always-on-top overlay showing live FPS, frame time, CPU/GPU temperatures, clocks, power draw, fan RPM, VRAM, RAM, and battery stats with zero web-view overhead. | **Display & Battery Care**<br>Refresh-rate switching for built-in and external displays, automatic 60 Hz on battery for the laptop screen, LCD Overdrive, 80% charge limit, USB power-off charging cutoffs, and firmware battery calibration. |
| **Fast, Portable & Private**<br>Single `PreySense.exe` with no installer and no Acer services required. One plain `preysense.json` beside the app (with Windows-encrypted API keys), 9 built-in themes plus a custom color editor, and 7 languages. | **Honest Diagnostics**<br>Built-in Hardware Diagnostics shows exactly what your laptop supports, separates live readings from saved requests, and exports a clean summary report with personal details removed. |

## Screenshots

### Performance & System

| Power &amp; Tuning | Metrics Overlay | Settings |
| :---: | :---: | :---: |
| <img src="pics/v3.4.8.2/Tuning.png" alt="Tuning" width="260"> | <img src="pics/v3.4.8.2/Overlay-Settings.png" alt="Metrics overlay settings" width="260"> | <img src="pics/v3.4.8.2/Settings.png" alt="Settings" width="260"> |

### Games

| Games | Game Launcher | Game Tuning |
| :---: | :---: | :---: |
| <img src="pics/v3.4.8.2/Games.png" alt="Games library with 15 covers" width="260"> | <img src="pics/v3.4.8.2/Game-Launcher.png" alt="Game Launcher with six complete covers" width="260"> | <img src="pics/v3.4.8.2/Game-Tuning.png" alt="Per-game tuning for Cyberpunk 2077" width="260"> |

### Cooling

| Software fan curve | Firmware fan curve | Advanced Stage Editor |
| :---: | :---: | :---: |
| <img src="pics/v3.4.8.2/Fans-Software-Custom.png" alt="Software fan curve" width="260"> | <img src="pics/v3.4.8.2/Fans-Firmware.png" alt="Firmware fan curve" width="260"> | <img src="pics/v3.4.8.2/Fans-Advanced-Stage-Editor.png" alt="Advanced Stage Editor" width="260"> |

### Lighting &amp; Themes

| Lighting Studio | Effect Gallery | Custom Animations |
| :---: | :---: | :---: |
| <img src="pics/v3.4.5/Lighting.png" alt="Unified Lighting Studio" width="260"> | <img src="pics/v3.4.5/Lighting-Gallery.png" alt="Lighting Effect Gallery" width="260"> | <img src="pics/v3.4.5/Lighting-Animations.png" alt="Custom Animation Timeline Editor" width="260"> |

| Static &amp; Zone Control | Cover Logo | Predator Theme |
| :---: | :---: | :---: |
| <img src="pics/v3.4.5/Lighting-Static.png" alt="Static color and zone painting" width="260"> | <img src="pics/v3.4.5/Lighting-Cover-Logo.png" alt="Cover Logo editor" width="260"> | <img src="pics/Theme-Predator.png" alt="Predator theme" width="260"> |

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

See [Hardware Compatibility](docs/hardware/compatibility-matrix.md) for the full list of tested models, versions, and open limitations.

## Reporting issues

Check [existing issues](https://github.com/hammadzaigham/PreySense/issues) first. **Reports missing the required files or steps won’t get a reply.** I need enough detail to reproduce the problem or check whether your laptop supports the feature.

- [Report an app bug](https://github.com/hammadzaigham/PreySense/issues/new?template=bug_report.yml) with your model, exact PreySense version, steps and what happened. Attach `preysense.log` from beside `PreySense.exe` or `%LOCALAPPDATA%\PreySense`. If startup fails before a log is created, include the error instead.
- For [hardware problems and new model requests](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml), attach the log and the ZIP created by [PreySense Probe](https://github.com/hammadzaigham/Acer-Firmware-Archive/releases/latest/download/PreySense-Probe.zip). Follow the [quick start](tools/hardware-research/USER-GUIDE.md#quick-start) to generate it. The in-app summary alone isn’t enough.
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

- **[RaptorSense](https://github.com/aaronparayil/RaptorSense)** by [aaronparayil](https://github.com/aaronparayil) and contributors (`GPL-3.0-or-later`): software lighting engine, 120+ effects, WASAPI loopback audio spectrum & beat detection, cell-only typing hook, physical layout geometry, and JSON animation/profile system.
- **[TrueSense](https://github.com/Order52/truesense)** (`MIT`): `PH16-71` per-key cell map (`KeyMap.cs`, via RaptorSense).
- **[Faxcon](https://github.com/Faxcon)**: research into Acer firmware-enforced adapter power limits and ACTP, including [acer-nitro-power-limit-unlock](https://github.com/Faxcon/acer-nitro-power-limit-unlock).
- **[Lucide](https://github.com/lucide-icons/lucide)**: application icon geometry.
- Everyone who has contributed diagnostic reports, testing, feedback, and code.

## License

Beginning with **v3.4.5**, PreySense is free and open-source software licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)**. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Prior public releases (v3.4.3 and earlier) remain licensed under the MIT License as originally published.

PreySense is an independent project and is not affiliated with Acer.
