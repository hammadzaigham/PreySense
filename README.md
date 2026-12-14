<div align="center">

<img src="PreySense.Frontend/appicon.svg" alt="PreySense" width="76" height="76">

# PreySense

**A lightweight, native alternative to Acer PredatorSense.**

Performance tuning, cooling, lighting, game profiles, and hardware monitoring in one portable Windows application.

[**Download PreySense**](https://github.com/hammadzaigham/PreySense/releases/latest) · [Release notes](https://github.com/hammadzaigham/PreySense/releases) · [Documentation](docs/README.md)

[![Latest release](https://img.shields.io/github/v/release/hammadzaigham/PreySense?label=Release)](https://github.com/hammadzaigham/PreySense/releases/latest)
![Windows x64](https://img.shields.io/badge/Windows-10%20%2F%2011-0078D4)
![.NET](https://img.shields.io/badge/.NET-10-512BD4)
[![License](https://img.shields.io/github/license/hammadzaigham/PreySense)](LICENSE)

<img src="pics/v3.3.1/Dashboard-Graphite.png" alt="PreySense dashboard in Graphite theme" width="450">

</div>

## Getting started

PreySense is developed and extensively tested on the **Acer Predator Helios Neo 16S AI (PHN16S-71)**. Other Predator and Nitro models may support a subset of its features. Available controls depend on the detected hardware and firmware.

1. Install the [.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/download/dotnet/10.0) on Windows 10 or 11 (x64).
2. Download **[PreySense.exe](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe)** and place it in a permanent, writable local folder.
3. Close PredatorSense or NitroSense to avoid competing hardware controls. Optional [OEM service helpers](docs/scripts/) are available if needed.
4. Run PreySense as administrator for driver and firmware-facing controls.

No installer is required. Settings are stored in `preysense.json` beside the executable. Closing the dashboard keeps PreySense in the system tray; choose **Quit PreySense** in Settings to exit completely.

The built-in updater preserves your configuration when replacing the executable. GitHub displays the SHA-256 digest of each release asset for optional integrity verification.

> This README describes the current source tree. Check the [latest release notes](https://github.com/hammadzaigham/PreySense/releases/latest) for the features included in the downloadable build.

## Features

### Cooling

- **Auto, Max and Custom** fan control, with live CPU/GPU temperatures and RPM readings.
- **Software curves:** linear interpolation, CPU and GPU temperature views of a shared cooling profile, up to ten cooling points, configurable hysteresis and fan speed decrease delay.
- **Firmware curves:** stepped cooling controlled by the embedded controller (EC), without requiring a software curve follower. The Advanced Stage Editor exposes individual temperature thresholds, RPM targets and transition delays.
- **Absolute RPM control** on verified EC hardware, including below-factory speeds and zero-RPM operation where supported. Factory references and Reset are available.
- **WMI fallback:** simple CPU/GPU boost sliders on compatible systems without verified EC curve control. CoolBoost is available only when supported by firmware.

### Performance and hardware

- Five performance modes: Eco, Quiet, Balanced, Performance and Turbo, with availability determined by the power source and hardware.
- CPU boost and CPU/GPU power tuning; AC adapter power presets on supported firmware.
- GPU mode switching, display refresh rate and automatic 60 Hz on battery, where supported.
- Battery charge limit and USB power-off charging controls.
- Hardware Diagnostics with EC/WMI readback and sanitized Markdown export.

### Lighting and personalization

- Keyboard, light bar, cover logo and mode-key lighting where supported, with performance-mode palette synchronization.
- Nine application themes, with Graphite as the default for new installations.
- Available in English, Simplified Chinese, Traditional Chinese (Taiwan), Hindi, Spanish, French and Turkish.

### Gaming and monitoring

- Import games from Steam, Epic Games, GOG and Xbox; scan folders or add standalone games.
- A controller-friendly Game Launcher, portrait artwork, favorites and search.
- Automatic game profiles with performance, power and fan overrides, followed by restoration of previous settings when the session ends.
- A customizable, native always-on-top performance overlay with selectable metrics, graphs and FPS.

## Screenshots

The screenshots below are from earlier builds; current controls and layouts may differ.

| Software factory defaults | Software custom curve |
| :---: | :---: |
| <img src="pics/v3.3.4.3/Fans-Software.png" alt="Factory-derived linear Software fan curve" width="260"> | <img src="pics/v3.3.4.3/Fans-Software-Custom.png" alt="Customized linear Software fan curve" width="260"> |

| Firmware fan control | Advanced Stage Editor |
| :---: | :---: |
| <img src="pics/v3.3.4.3/Fans-Firmware.png" alt="Modified stepped Firmware fan curve" width="260"> | <img src="pics/v3.3.4.3/Fans-Advanced-Stage-Editor.png" alt="Advanced firmware stage editor with factory values" width="260"> |

| Games | Game Launcher | Game Tuning |
| :---: | :---: | :---: |
| <img src="pics/v3.3.1/Games.png" alt="Game library" width="260"> | <img src="pics/v3.3.1/Game-Launcher.png" alt="Game Launcher" width="260"> | <img src="pics/v3.3.1/Game-Tuning.png" alt="Per-game tuning" width="260"> |

| Lighting | Hardware tuning | Hardware Diagnostics |
| :---: | :---: | :---: |
| <img src="pics/v3.3.1/Lighting-Mode.png" alt="Lighting and mode palette settings" width="260"> | <img src="pics/v3.3.1/Tuning-UsbC.png" alt="Tuning with USB-C power reporting" width="260"> | <img src="pics/v3.3.1/Hardware-Diagnostics.png" alt="Hardware Diagnostics" width="260"> |

<details>
<summary>More screenshots: settings, overlay and themes</summary>

| Fan Settings | Game Configuration | Application Settings |
| :---: | :---: | :---: |
| <img src="pics/v3.3.1/Fans-Settings.png" alt="Fan Settings" width="260"> | <img src="pics/v3.3.1/Game-Configuration.png" alt="Game Configuration" width="260"> | <img src="pics/v3.3.0/Settings.png" alt="Application Settings" width="260"> |

| Performance overlay | Overlay settings |
| :---: | :---: |
| <img src="pics/Overlay.png" alt="Performance overlay" width="300"> | <img src="pics/Overlay-Settings.png" alt="Overlay settings" width="300"> |

| Graphite | Light | Glass | Predator |
| :---: | :---: | :---: | :---: |
| <img src="pics/v3.3.1/Dashboard-Graphite.png" alt="Graphite theme" width="200"> | <img src="pics/Theme-Light.png" alt="Light theme" width="200"> | <img src="pics/Theme-Glass.png" alt="Glass theme" width="200"> | <img src="pics/Theme-Predator.png" alt="Predator theme" width="200"> |

</details>

## Hardware compatibility

PreySense detects the laptop model, BIOS and EC versions, hardware interfaces and firmware signatures before enabling model-specific controls. A matching laptop brand or EC chip alone does not establish compatibility.

| Model / capability | Support |
| --- | --- |
| **PHN16S-71 — ZBJ-KQ EC 1.08** | Primary development platform; Firmware Custom, Software Hybrid (direct EC `0x0549`/`0x054A` + `0x0AF0..0x0AF2` cached staging), absolute/zero RPM, Advanced Stage Editor, and ACTP (`180/230/330 W`) verified on matching hardware. |
| **PHN16-73 — Macan_ARX EC 1.08** | Physically verified Firmware Custom (`12x11` across 4 cooling groups), Software Hybrid with direct EC boost (`0x0549`/`0x054A` + `0x0AF0..0x0AF2`), absolute/zero RPM, Advanced Stage Editor, and ACTP (`230/330 W`). |
| **PHN16-71 — ZGRJ EC 1.05** | Firmware Custom and Advanced Stage Editor for the `11x10` layout, plus native-table Software Custom with separate CPU and GPU RPM targets. |
| **PH16-71 — Discovery_RTX / ZGRB-E EC 1.06 (BIOS V1.16)** | Community-verified Firmware Custom (`12×10` across four cooling groups), Advanced Stage Editor, Software Custom with separate CPU/GPU RPM targets, CPU and GPU power tuning, and ACTP adapter presets (180/230/330 W; 180 W and 330 W tested). Fan stages share a thermal index; independent temperature thresholds and direct EC boost are not supported. See [#106](https://github.com/hammadzaigham/PreySense/issues/106). |
| **PH18-71 — EQS_RTX / ZGRB-E EC 1.06 (BIOS V1.18)** | Shared Discovery Firmware Custom, Advanced Stage Editor and Software Custom (12-stage native tables); identical EC image and live factory slot confirmed in [#134](https://github.com/hammadzaigham/PreySense/issues/134). ACTP 180/230/330 W is firmware-qualified; physical fan and adapter apply/restore validation pending. |
| **PH16-73 — ZPC EC 1.05** | Turbo/AC Firmware Custom and Software Custom physically verified on Emira_ARX BIOS V1.53, including independent CPU fan response, zero RPM, restart and Auto restoration. Barrel ACTP 330 → 230 → 330 W verified by register and staging readback. Direct EC boost and non-Turbo slots remain gated. |
| **PT314-51s — Clubman_TLM / GH47H EC 1.08 (BIOS V1.10 / V1.11)** | WMI Auto / Max fan modes (5900/5660 RPM measured), 3-zone EC RGB (`SetGamingLED`/`SetGamingRgbKb`/`SetGamingKBBacklight` + `PSEE` `0xFE0B0803.4`), Turbo `_Q58` hotkey, 4-mode calibration (`0x33`), Tiger Lake CPU power limits & TCC, RTX 3060 NVPCF, battery charge limit, and display refresh switching. Native/Custom fan curves remain gated (immutable EC ROM curves) and MUX `255` remains unverified. |
| **Other Predator and Nitro models** | Capability-based support for compatible WMI, lighting, power, ACTP, and display interfaces. Full support is not assumed. |

See the [hardware compatibility matrix](docs/hardware/compatibility-matrix.md) and [community compatibility notes](docs/hardware_wmi_and_services.md#community-compatibility-matrix) for detailed model coverage, firmware hashes, and remaining blockers.

### Fan control by capability

| Available interface | Custom control |
| --- | --- |
| Verified absolute EC control | Software RPM curves; Firmware curves if native table writes are verified |
| Compatible Acer WMI only | CPU and GPU boost sliders |
| No supported Custom interface | Auto / Max where available |

A WMI boost of 0% means no additional fan boost; it does not command zero RPM. Firmware control uses one shared cooling stage: either temperature can trigger an increase, while both must satisfy their falling thresholds before a decrease. The Advanced Stage Editor retains individual RPM targets.

Firmware writes, adapter presets and other low-level controls stay gated until the necessary model-specific evidence is established. Read-only diagnostics may be available on a model without corresponding write support.

## Project status

PreySense started as a personal project to replace PredatorSense on my own laptop. With v3.3.3, the project is transitioning from active feature development to **maintenance-focused development**.

Future work will prioritize issues that affect everyday use, straightforward reproducible fixes, and community contributions. Expanding support to hardware I do not own requires actionable diagnostic captures and, where necessary, testing by someone with that exact model. There is no guaranteed release schedule or commitment to support every Predator or Nitro laptop.

The project remains open source. Anyone is welcome to build it, adapt it for their own hardware, and submit improvements. The source, build tools, hardware research and technical documentation are available in this repository.

## Reporting issues and contributing hardware evidence

Before reporting a problem, check [existing issues](https://github.com/hammadzaigham/PreySense/issues) and confirm which release you are running.

For a software bug, include the exact laptop model, PreySense version, BIOS/EC version, steps to reproduce, expected and actual behavior, and relevant logs. For missing hardware functionality, include a diagnostic report rather than just a model name or feature request.

### Hardware Probe

1. Download [PreySense-Probe.zip](https://github.com/hammadzaigham/PreySense-Diagnostics/releases/latest/download/PreySense-Probe.zip) and extract it to a local folder.
2. Open PowerShell in that folder and approve the Administrator elevation prompt when requested.
3. Run:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\Collect-HardwareReport.ps1
```

4. Review the generated `SUMMARY.md` and diagnostic ZIP for personal information.
5. Open a [Hardware Support Request](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml), describe exactly what works and what does not, and attach the ZIP.

The default collector is read-only, includes available ACPI binaries (excluding licensing tables), and does not upload your data. The current standalone Probe (v1.3.3) preserves hardware identifiers and does not automatically redact its report. Review the entire ZIP for serial numbers, UUIDs, usernames, personal paths and other sensitive information before posting; preserve firmware evidence needed for diagnosis.

See the [Hardware Probe user guide](tools/hardware-research/USER-GUIDE.md) for optional measurements, targeted PHN16-71 follow-up captures and official firmware collection. Maintainers can consult the [field-level toolkit reference](tools/hardware-research/README.md).

## Everyday use

### Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| Predator Key | Show or hide the dashboard |
| Predator Key + 1–5 | Eco, Quiet, Balanced, Performance, Turbo |
| Predator Key + G | Open or dismiss Game Launcher / in-game tuning |
| Predator Key + R | Toggle the performance overlay |
| Chassis Mode / Turbo key | Cycle performance modes |
| Esc | Close the focused PreySense window |
| Ctrl + F | Focus Game Launcher search |

These are the default shortcuts. In **Settings → Hotkeys**, select a box beside **Predator +** and press the key to assign. If that key already has a Predator action, the two assignments swap. The standalone Predator key is fixed. You can also set alternative global shortcuts. Shortcut availability depends on the keyboard controller. Nitro key support remains subject to physical validation.

### Games and tuning

Open **Games**, import or add a game, and configure its profile. Enable Game Profile to activate automatic tuning when the primary game executable starts. Add additional executables if a game uses secondary processes that should keep the session active.

Steam artwork works without an API key; an optional SteamGridDB key adds more artwork sources. With Game Launcher focused, use the controller D-pad or left stick to navigate, A to select, Y to favorite and B to close.

In **Tuning**, use Apply to test supported settings live or Save to keep them for the selected performance mode. Use **Overlay** to select metrics and appearance; Overlay Dark uses a true-black background, while Match Application follows the current theme.

## Build from source

Requirements: Windows x64, PowerShell, the [.NET 10 SDK](https://dotnet.microsoft.com/download/dotnet/10.0) and Python for the collector tests. The initial .NET build restores dependencies from NuGet. The application embeds the driver binary included in the repository.

```powershell
git clone https://github.com/hammadzaigham/PreySense.git
cd PreySense

# Build the portable application
powershell -NoProfile -ExecutionPolicy Bypass -File .github\publish.ps1

# Run automated tests
dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --blame-hang-timeout 15s
python -m unittest discover -s tools/hardware-research -p "test_*.py"
```

The publish script creates `dist\PreySense.exe`, a framework-dependent single-file Windows x64 build. The .NET 10 Desktop Runtime is still required to run it.

To prepare the portable release executable locally:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools\Prepare-ReleaseAssets.ps1
```

This produces `dist\PreySense.exe` without publishing a release. The publish scripts clean their output directory; keep your personal configuration and installed copy outside that directory or back them up first.

Pull requests are welcome. Follow [AGENTS.md](AGENTS.md) and [DESIGN.md](DESIGN.md), keep user-facing strings localized across all six languages, and preserve model-specific capability checks and hardware safety protections.

## Technical documentation

| Topic | Reference |
| --- | --- |
| Architecture and engineering references | [App map](App%20map.md) · [Documentation index](docs/README.md) · [Engineering references](docs/engineering-references.md) |
| Fan control | [Fan control](docs/fan_control.md) |
| Hardware compatibility and firmware | [WMI and services](docs/hardware_wmi_and_services.md) · [Hardware research tools](tools/hardware-research/) |
| Power tuning and GPU switching | [Driver tuning](docs/driver_tuning.md) · [GPU switching](docs/gpu_switching_and_dds.md) |
| Lighting and display | [Lighting devices](docs/lighting_devices.md) · [Display and color](docs/display_and_color.md) |
| Configuration and performance | [Configuration](docs/configuration_json.md) · [Telemetry](docs/telemetry.md) · [Performance](docs/performance.md) |
| Version history | [Published releases](https://github.com/hammadzaigham/PreySense/releases) · [Source release notes](docs/releases/) |

## Acknowledgments

- [Faxcon](https://github.com/Faxcon) — research into Acer firmware-enforced adapter power limits and ACTP, including [acer-nitro-power-limit-unlock](https://github.com/Faxcon/acer-nitro-power-limit-unlock) and the [original community post](https://www.reddit.com/r/AcerNitro/s/f4tRZ2jP4U).
- [Lucide](https://github.com/lucide-icons/lucide) — application icon geometry.
- Everyone who has contributed diagnostic reports, testing, feedback and code.

## License

See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). PreySense is an independent project and is not affiliated with Acer.
