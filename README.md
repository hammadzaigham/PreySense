# <img src="PreySense.Frontend/appicon.svg" alt="" width="40" height="40" align="left"> PreySense

A lightweight, native alternative to Acer PredatorSense.

Take control of your laptop's performance, cooling, lighting, and gaming experience through a single portable Windows application.

PreySense combines hardware tuning, automatic game profiles, an integrated game launcher, and a customizable performance overlay with a modern interface, nine application themes, and six supported languages.

**[Download Latest Release](https://github.com/hammadzaigham/PreySense/releases/latest)** · [Release Notes](docs/releases/v3.2.0.md) · [Documentation](docs/README.md)

<p align="center">
  <img src="pics/Dashboard.png" alt="PreySense dashboard with performance modes, GPU mode, display controls, and navigation" width="480">
</p>

---

## Features

### Hardware control

- Eco, Quiet, Balanced, Performance, and Turbo, with separate AC and battery preferences where supported
- CPU boost, CPU power limits, and GPU power limits when the PreySense driver and GPU stack allow it
- AC Adapter Power Limit presets on supported models
- Fan Auto, Max, and RPM-based custom fan curves (with model-aware factory reference or boost-percentage fallback), CoolBoost on supported firmware, and live temperatures
- Keyboard, logo, light bar, and mode key lighting when your hardware exposes them
- Battery charge limit and USB power-off charging cutoff on supported firmware
- GPU mode and display refresh-rate controls, including automatic 60 Hz on battery

### Gaming

- Import from Steam, Epic Games, GOG, and Xbox, or add standalone games and scan folders
- Automatic game profiles apply a performance mode and optional tuning while a game is managed, then restore your previous settings when the session ends
- Game Launcher and Game Tuning from `Predator Key + G`
- Favorites, sorting, search, and high-quality game artwork

### Monitoring and personalization

- Native always-on-top overlay with selectable metrics, graphs, FPS, and appearance options
- Nine application themes and six languages: English, Simplified Chinese, Hindi, Spanish, French, and Turkish
- Portable single-file app with settings stored beside the executable and built-in update checks

---

## Screenshots

<p align="center">
  <img src="pics/Games.jpg" alt="Games library with artwork and favorites" width="720">
</p>

| Tuning | Fans | Lighting |
| :---: | :---: | :---: |
| <img src="pics/Tuning.png" alt="Performance tuning" width="260"> | <img src="pics/Fans.png" alt="Fan controls" width="260"> | <img src="pics/Lighting.png" alt="Lighting editor" width="260"> |

### Overlay

<p align="center">
  <img src="pics/Overlay-Live.png" alt="Live performance overlay" width="438">
</p>

| Overlay | Overlay settings |
| :---: | :---: |
| <img src="pics/Overlay.png" alt="Overlay metrics and layout controls" width="360"> | <img src="pics/Overlay-Settings.png" alt="Overlay appearance settings" width="360"> |

### Settings

<p align="center">
  <img src="pics/Settings.png" alt="Application settings" width="360">
</p>

### Themes

| Dark | Light | Glass | Predator |
| :---: | :---: | :---: | :---: |
| <img src="pics/Dashboard.png" alt="Dark theme dashboard" width="200"> | <img src="pics/Theme-Light.png" alt="Light theme dashboard" width="200"> | <img src="pics/Theme-Glass.png" alt="Glass theme dashboard" width="200"> | <img src="pics/Theme-Predator.png" alt="Predator theme dashboard" width="200"> |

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

Verified primarily on the Acer Predator Helios Neo 16S (`PHN16S-71`). Other Predator laptops—and some Nitro models for overlapping controls—may work. Available options depend on the machine and firmware; PreySense only shows controls your hardware supports.

---

## Installation

1. Download `PreySense.exe` from [Releases](https://github.com/hammadzaigham/PreySense/releases/latest).
2. Keep it in a permanent local folder and run as administrator.
3. Close official PredatorSense if it is running so the two apps do not compete for modes and fans.
4. Optionally use the helpers in [`docs/scripts/`](docs/scripts/) to disable conflicting Acer OEM services.

Settings are saved as `preysense.json` next to the executable. Closing the window returns to the tray; quit from Settings for a full exit. The in-app updater can replace the portable executable while keeping your configuration.

### Tuning

Open **Tuning**, adjust CPU and GPU values when controls are available, then **Apply** for a live test or **Save** to keep them with the selected mode. Switching modes loads that mode’s saved profile.

Details: [driver tuning](docs/driver_tuning.md) · [lighting](docs/lighting_devices.md) · [configuration](docs/configuration_json.md) · [performance](docs/performance.md)

---

## Build from source

Requires the [.NET 10 SDK](https://dotnet.microsoft.com/download/dotnet/10.0).

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .github\publish.ps1
```

Output: `dist\PreySense.exe` (framework-dependent single-file publish for `win-x64`).

---

## Contributing

Issues and pull requests are welcome. Keep user-facing strings localized across all six languages, and ensure hardware-specific controls check device support before appearing in the UI.

Architecture and deeper references live under [`docs/`](docs/README.md).

### Hardware Compatibility Contributions

If you are running PreySense on another Acer Predator or Nitro model, you can help expand hardware support by collecting a redacted diagnostic report and submitting a [Hardware Support Request](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml).

1. Run the standalone PowerShell collector as administrator (it does not modify hardware settings unless you opt into `-MeasureFans`, and it automatically redacts serial numbers, UUIDs, usernames, MAC/IP addresses, and personal paths):

   ```powershell
   pwsh -NoProfile -ExecutionPolicy Bypass -File .\tools\hardware-research\Collect-HardwareReport.ps1
   ```

   *(Optional)* Add `-MeasureFans` to temporarily spin fans to Max, measure stabilized CPU/GPU max RPMs, and restore your previous fan settings.

2. Review the generated `PreySense-HardwareReport-*/SUMMARY.md` and `PreySense-HardwareReport-*.zip` to confirm redaction.
3. Open a [Hardware Support Request](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml), paste `SUMMARY.md`, and optionally attach the ZIP archive.

For details on every collected field and firmware inspection options, see [`tools/hardware-research/README.md`](tools/hardware-research/README.md) and [`tools/hardware-research/Collect-HardwareReport.ps1`](tools/hardware-research/Collect-HardwareReport.ps1).

## Acknowledgments

- [Faxcon](https://github.com/Faxcon) — Research into Acer’s firmware-enforced adapter power limits and the ACTP mechanism, which informed PreySense’s AC Adapter Power Limit feature. See the [original Reddit post](https://www.reddit.com/r/AcerNitro/s/f4tRZ2jP4U) and [acer-nitro-power-limit-unlock](https://github.com/Faxcon/acer-nitro-power-limit-unlock).
- [Lucide](https://github.com/lucide-icons/lucide) — UI icon geometry ([third-party notices](THIRD_PARTY_NOTICES.md))
- Community testing on Predator hardware

## License

See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
