# <img src="PreySense.Frontend/appicon.svg" alt="" width="40" height="40" align="left"> PreySense

A lightweight, native alternative to Acer PredatorSense.

Take control of your laptop's performance, cooling, lighting, and gaming experience through a single portable Windows application.

PreySense combines hardware tuning, automatic game profiles, an integrated game launcher, and a customizable performance overlay with a modern interface, nine application themes, and six supported languages.

**[Download Latest Release](https://github.com/hammadzaigham/PreySense/releases/latest)** · [Release Notes](docs/releases/v3.3.2.md) · [Documentation](docs/README.md)

<p align="center">
  <a href="https://ko-fi.com/hammadzaigham"><img src="https://ko-fi.com/img/githubbutton_sm.svg" alt="Support Hammad Zaigham on Ko-fi"></a>
</p>

<p align="center">
  <img src="pics/v3.3.1/Dashboard-Graphite.png" alt="PreySense dashboard in Graphite theme" width="480">
</p>

---

## Support development

PreySense is free and open source. Optional support on **[Ko-fi](https://ko-fi.com/hammadzaigham)** helps fund continued hardware research, community model validation, and new features. Every contribution is appreciated — using and sharing PreySense already helps.

---

## Features

### True Fan Control

- **Auto, Max, and Custom** fan modes with live temperatures and measured RPM
- Global **Software** vs **Firmware** custom control method in expandable **Fan Settings**, preserving both configurations independently when switching
- Unified **10-point** curve limit across Software (up to 10 points per fan) and Firmware (up to 10 user-editable stages plus internal Stage 0 lead-in and immutable Stage 11 max-speed protection)
- On verified hardware (**Predator PHN16S-71** EC **1.08**): absolute RPM Software and Firmware curves from **0** to each fan’s verified maximum, including below-factory and zero-RPM where supported
- **Software Custom**: independent linear CPU/GPU curves with Direct EC Boost (WMI fallback), global temperature hysteresis (`0–5 °C`), and decrease delay (`0–5 s`)
- **Firmware Custom**: shared stepped graph showing both CPU and GPU absolute-RPM curves and dashed factory references, inline **Linked** RPM editing, double-click stage insertion, and **Advanced Stage Editor** for per-stage rise/fall thresholds, RPM targets, and transition counters
- Factory defaults, dashed factory references, and **Reset** to Acer factory targets
- **CoolBoost** only when firmware exposes a genuine CoolBoost control

### Hardware control

- **Eco, Quiet, Balanced, Performance, and Turbo**, with power-source-aware availability (Battery: **Eco, Quiet, Balanced**; AC: all five supported modes including **Eco**)
- CPU boost, CPU power limits, and GPU power limits when the PreySense driver and GPU stack allow it
- AC Adapter Power Limit presets on supported models, with firmware preset readback
- Keyboard, logo, light bar, and mode key lighting when your hardware exposes them, with Mode palette sync
- Battery charge limit and USB power-off charging cutoff on supported firmware
- GPU mode and display refresh-rate controls, including automatic 60 Hz on battery
- **Hardware Diagnostics** with direct EC snapshot readback (WMI fallback) and sanitized Markdown export

### Gaming

- Import from Steam, Epic Games, GOG, and Xbox, or add standalone games and scan folders
- Portrait artwork library with caching, refresh, and fallbacks
- Automatic game profiles apply a performance mode and optional tuning, then restore previous settings
- Game Launcher and Game Tuning from `Predator Key + G`
- Per-game fan and performance overrides

### Monitoring and personalization

- Native always-on-top overlay with selectable metrics, graphs, FPS, and appearance options
- Nine application themes (Graphite default for new installs) and six languages: English, Simplified Chinese, Hindi, Spanish, French, and Turkish
- Portable single-file app with settings beside the executable and built-in update checks

---

## Screenshots

| Fans (Software) | Fans (Firmware) |
| :---: | :---: |
| <img src="pics/v3.3.1/Fans-Software.png" alt="Software absolute RPM fan editor" width="260"> | <img src="pics/v3.3.1/Fans-Firmware.png" alt="Firmware absolute RPM fan editor" width="260"> |

| Advanced Stage Editor | Fan Settings | Hardware Diagnostics |
| :---: | :---: | :---: |
| <img src="pics/v3.3.1/Fans-Advanced-Stage-Editor.png" alt="Firmware Advanced Stage Editor" width="260"> | <img src="pics/v3.3.1/Fans-Settings.png" alt="Expandable Fan Settings" width="260"> | <img src="pics/v3.3.1/Hardware-Diagnostics.png" alt="Hardware Diagnostics" width="260"> |

### Games

| Games | Game Launcher | Game Tuning |
| :---: | :---: | :---: |
| <img src="pics/v3.3.1/Games.png" alt="Games library with six populated portrait cards" width="260"> | <img src="pics/v3.3.1/Game-Launcher.png" alt="Game Launcher with six visible portrait cards" width="260"> | <img src="pics/v3.3.1/Game-Tuning.png" alt="Game Tuning per-game performance, CPU, GPU, and fan controls" width="260"> |

| Lighting | Tuning | Settings |
| :---: | :---: | :---: |
| <img src="pics/v3.3.1/Lighting-Mode.png" alt="Consolidated Mode lighting settings" width="260"> | <img src="pics/Tuning.png" alt="Tuning" width="260"> | <img src="pics/v3.3.0/Settings.png" alt="Application settings" width="260"> |

### Overlay

| Overlay | Overlay settings |
| :---: | :---: |
| <img src="pics/Overlay.png" alt="Overlay metrics" width="260"> | <img src="pics/Overlay-Settings.png" alt="Overlay appearance" width="260"> |

### Themes

| Graphite | Light | Glass | Predator |
| :---: | :---: | :---: | :---: |
| <img src="pics/v3.3.1/Dashboard-Graphite.png" alt="Graphite theme" width="200"> | <img src="pics/Theme-Light.png" alt="Light theme" width="200"> | <img src="pics/Theme-Glass.png" alt="Glass theme" width="200"> | <img src="pics/Theme-Predator.png" alt="Predator theme" width="200"> |

---

## Community hardware support

See the [hardware compatibility matrix](docs/hardware_wmi_and_services.md#community-compatibility-matrix) for model-specific reports and the evidence needed to expand support.

PreySense is verified in depth on **Predator PHN16S-71**. Other Predator and Nitro laptops may already work for overlapping WMI, lighting, GPU mode, or key controls — and community reports are how support expands without owning every SKU.

### How to contribute a diagnostic report

1. Download **`PreySense-EC-Probe.zip`** from [Releases](https://github.com/hammadzaigham/PreySense/releases/latest) (or use [`tools/hardware-research/`](tools/hardware-research/) from source).
2. Extract it to a permanent local folder.
3. Prefer **Run as administrator** (optional, but richer Acer WMI / driver / live EC status).
4. Collect a report:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\Collect-HardwareReport.ps1
```

Optional: add `-MeasureFans` to temporarily measure Max fan RPMs (closes/restores fan mode; close PreySense and PredatorSense/NitroSense first). Optional: `-IncludeAcpiBinaries` for raw ACPI tables (licensing tables excluded).

5. Review `PreySense-HardwareReport-*/SUMMARY.md` and the companion `.zip` for redaction.
6. Open a [Hardware Support Request](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml), paste `SUMMARY.md`, and optionally attach the ZIP.

### Privacy

Automatically redacted: serial numbers, UUIDs, usernames and personal paths, MAC/IP addresses, monitor serials, battery unique IDs. Never collected: product keys, SPI flash dumps, credentials, TPM secrets. The collector does not upload data.

### Model and firmware detection

PreySense detects your laptop model, BIOS/EC version, WMI classes, and EC/Super I/O signatures at runtime before exposing hardware-specific controls:

- **Verified absolute fan control & EC tables**: gated on matching model, EC firmware version, Predator ERAM signature, and ITE Super I/O EC2I chip verification (currently **Predator PHN16S-71** EC **1.08**, ZBJ-KQ). On verified hardware, **Measure Fan RPM** also distinguishes cooling-table variants by measured maximums.
- **AC Adapter Power Limit**: uses model hints and live ERAM/ACTP discovery on supported Quanta ACTP / Compal ProjectHook firmware families (including `PHN16S-71` and selected Nitro `ANV15`/`ANV16` models), verifying register semantics before writes.
- **Known limitations**: absolute below-factory / zero-RPM Software and Firmware fan tables are not enabled on unverified models or EC versions until community probe reports confirm an equivalent table layout. CoolBoost is shown only when firmware reports a genuine CoolBoost control. Cross-model EC tables and unverified electrical telemetry remain gated.

### Model support classes

| Class | Meaning |
| --- | --- |
| **Fully verified** | Absolute Software + Firmware fans and Direct EC paths validated on that model/EC (currently PHN16S-71 EC 1.08) |
| **Partial / capability-gated** | Controls appear when probes succeed; Custom fans may use headroom % or WMI |
| **Awaiting validation** | App runs; missing features stay hidden until reports map the interfaces |

### Automatic fallbacks

- Direct EC Boost → Acer WMI Boost when direct writes are unavailable
- Direct EC `CTMP`/`GTMP`/RPM snapshots → Acer WMI sensors when direct EC readback is unavailable
- Absolute RPM editors → percentage / factory-headroom Custom fans when absolute EC tables are unverified
- Firmware table Custom → Software Custom or Auto/Max
- Firmware keyboard timeout → software timeout path when needed
- Unsupported tiles stay visible but disabled with an explanation where applicable (for example GPU mode or AC-only Performance/Turbo modes)

Field-level probe documentation: [`tools/hardware-research/README.md`](tools/hardware-research/README.md).

---

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| **Predator Key** | Show or hide the Dashboard |
| **Predator Key + 1–5** | Eco, Quiet, Balanced, Performance, Turbo |
| **Predator Key + G** | Open Game Launcher, or Game Tuning during a managed game session. Press again to dismiss the open window. |
| **Predator Key + R** | Toggle the performance overlay |
| **Chassis Mode / Turbo key** | Cycle performance modes |
| **Escape** | Close the focused PreySense window |
| **Ctrl + F** | Focus search in Game Launcher |

On supported per-key keyboards, the lighting editor supports click, Ctrl-click, Shift-click, and drag selection. Fn brightness keys can adjust keyboard backlight while PreySense is handling them.

> **Key compatibility:** Predator Key shortcuts (`scanCode 0x75`), `1025174B` Mode-key reporting, and Chicony `0x04F2` Mode-key reporting are **locally verified** on physical Predator hardware (`PHN16S-71` / `PHN16-71`). On Acer Nitro models, NitroSense keys emitting either the `0x75` (`E0 75`) keyboard scan code or vendor HID `UsagePage 0x0088` / `Usage 0x0001` (`81 FF`) reports are **upstream-supported (physically unverified on Nitro hardware)** and deduplicated across both paths.

### Game Launcher controller

When Game Launcher is focused:

| Input | Action |
| --- | --- |
| D-pad / left stick | Move between game cards |
| A | Activate the focused control |
| Y | Toggle favorite on the focused card |
| B | Close the launcher |
| Navigate upward from the first row | Focus search |

### Tray

Closing the Dashboard hides PreySense in the notification area. Use the tray icon to reopen it, or choose **Quit PreySense** in Settings to exit completely.

---

## Games

1. Open **Games** from the Dashboard.
2. Import from a store, scan a folder, or add a game manually.
3. Configure the profile as needed, then launch from Games or Game Launcher.

**Enable Game Profile** turns automatic session management on or off for that game without removing it from your library. The **primary executable** is what PreySense watches for activation. You can also add **additional executables** manually when a title launches secondary game executables that should keep the profile active.

Steam artwork is retrieved without an API key. A SteamGridDB key, when configured in Games settings, unlocks additional artwork sources and refresh options.

---

## Performance overlay

Enable the overlay in **Overlay**, or toggle it with **Predator Key + R**. Choose metrics, layout, and appearance. Overlay Dark uses a true-black background; Match Application follows your current app theme.

---

## Requirements

- Windows 10 or 11 (x64)
- [.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/download/dotnet/10.0)
- Administrator privileges for driver and firmware-facing controls

Verified primarily on the Acer Predator Helios Neo 16S (`PHN16S-71`). Other Predator laptops—and some Nitro models for overlapping controls—may work. Available options depend on the machine and firmware; PreySense only enables controls your hardware supports. Absolute fan features require matching model/EC validation (see Community hardware support).

---

## Installation

1. Download `PreySense.exe` from [Releases](https://github.com/hammadzaigham/PreySense/releases/latest).
2. Optionally download `PreySense-EC-Probe.zip` for community hardware reports.
3. Verify the SHA-256 digest shown on the GitHub release page if desired.
4. Keep the app in a permanent local folder and run as administrator.
5. Close official PredatorSense / NitroSense if running so the apps do not compete for modes and fans.
6. Optionally use the helpers in [`docs/scripts/`](docs/scripts/) to disable conflicting Acer OEM services.

Settings are saved as `preysense.json` next to the executable. Closing the window returns to the tray; quit from Settings for a full exit. The in-app updater can replace the portable executable while keeping your configuration.

### Upgrade notes (v3.3.1)

- Configuration continues to use **SchemaVersion 4**, migrating automatically from public v3.1.6 / v3.2.0 / v3.3.0.
- `Fans.CustomMethod` (`Software` vs `Firmware`), `Fans.HysteresisCelsius`, and `Fans.DecreaseDelaySeconds` are now global under `Fans` (Software curves migrate to `Linear` interpolation while preserving all curve points); legacy `UseSlider` is removed, and curves with more than 10 points are deterministically reduced to 10 points while preserving endpoints.
- Saved themes, lighting, games, and fan profiles are preserved.
- New installs default to the **Graphite** theme; existing explicit theme choices are kept.
- Absolute fan UI appears only on verified hardware; other models keep compatible backends.

### Tuning

Open **Tuning**, adjust CPU and GPU values when controls are available, then **Apply** for a live test or **Save** to keep them with the selected mode. Switching modes loads that mode’s saved profile.

Details: [driver tuning](docs/driver_tuning.md) · [fan control](docs/fan_control.md) · [lighting](docs/lighting_devices.md) · [configuration](docs/configuration_json.md) · [performance](docs/performance.md)

---

## Build from source

Requires the [.NET 10 SDK](https://dotnet.microsoft.com/download/dotnet/10.0).

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .github\publish.ps1
```

Output: `dist\PreySense.exe` (framework-dependent single-file publish for `win-x64`).

To prepare release hashes and the EC probe ZIP locally (does not publish or tag):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools\Prepare-ReleaseAssets.ps1
```

---

## Contributing

Issues and pull requests are welcome. Keep user-facing strings localized across all six languages, and ensure hardware-specific controls check device support before appearing in the UI.

Architecture and deeper references live under [`docs/`](docs/README.md).

For unsupported Acer Predator / Nitro models, prefer the [Hardware Support Request](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml) workflow with a Hardware Probe report (see **Community hardware support** above).

## Acknowledgments

- [Faxcon](https://github.com/Faxcon) — Research into Acer’s firmware-enforced adapter power limits and the ACTP mechanism, which informed PreySense’s AC Adapter Power Limit feature. See the [original Reddit post](https://www.reddit.com/r/AcerNitro/s/f4tRZ2jP4U) and [acer-nitro-power-limit-unlock](https://github.com/Faxcon/acer-nitro-power-limit-unlock).
- [Lucide](https://github.com/lucide-icons/lucide) — UI icon geometry ([third-party notices](THIRD_PARTY_NOTICES.md))
- Community testing on Predator hardware

## License

See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
