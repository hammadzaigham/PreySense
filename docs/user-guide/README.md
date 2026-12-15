# PreySense User Guide

PreySense is a lightweight, native Windows control center for supported Acer Predator and Nitro laptops. Features and controls appear automatically based on what your laptop's firmware and drivers support.

---

## 1. Installation & First Run

1. Install the [.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/download/dotnet/10.0) on Windows 10 or 11 (x64).
2. Download **[PreySense.exe](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe)** and place it in a permanent, writable local folder (avoid `Downloads` or read-only `Program Files` paths).
3. Close PredatorSense or NitroSense before launching PreySense so they do not compete over hardware controls. Optional OEM service helper scripts live in [`docs/scripts/`](../scripts/).
4. Run **PreySense.exe** as **Administrator** for kernel-driver and EC-backed controls (power limits, custom fan curves, and hardware diagnostics).

Settings are saved in `preysense.json` beside `PreySense.exe`, and logs are written to `preysense.log` in the same folder (or `%LOCALAPPDATA%\PreySense\` if the executable folder is read-only).

Closing the Dashboard hides it to the system tray while background features (custom fan curves, hotkeys, overlay, and game detection) remain active. Use the tray menu (**Quit**) or **Settings → Quit PreySense** to exit cleanly and restore factory fan tables.

---

## 2. Performance Modes & Power Tuning

PreySense supports up to five Acer operating modes depending on your model and active power source:

- **AC Power:** Eco, Quiet, Balanced, Performance, Turbo (where supported by firmware)
- **Battery Power:** Eco, Quiet, Balanced (Performance and Turbo are unavailable on battery)

In **Tuning**, you can configure per-mode:
- **CPU Power Limits (PL1 / PL2, 5–250 W)** and **Turbo Time Limit (Tau)**, plus optional **CPU Thermal Limit (TCC)** and **Processor Frequency / Boost** policies.
- **GPU Power Cap** (on supported NVIDIA GPUs) and **GPU Switching / MUX / NVIDIA Advanced Optimus** where supported.
- **AC Adapter Power Limit** presets on qualified models.

Click **Apply** to test settings on the current mode or **Save** to store them for that mode. **Factory Reset** restores the captured factory defaults.

---

## 3. Cooling & Fan Control

Each performance mode stores its own cooling configuration (**Auto**, **Max**, or **Custom**):

- **Auto:** Uses the laptop's stock embedded controller (EC) fan curve.
- **Max:** Commands maximum fan speed.
- **Software Custom:** Evaluates a linear temperature-to-RPM (or boost %) curve with configurable **Hysteresis** and **Decrease Delay**, holding the higher cooling demand across CPU and GPU temperatures.
- **Firmware Custom & Advanced Stage Editor:** On qualified Quanta EC models, writes your custom curve directly into the EC fan table so the firmware manages fan speeds autonomously without polling.
- **Zero-RPM & Coupled Fans:** CPU and GPU fans progress through shared cooling stages; zero-RPM targets are supported wherever the underlying EC supports fan stop.

For technical details on model-specific EC fan tables, see [Hardware Compatibility](../hardware/compatibility-matrix.md) and [Fan Control Reference](../hardware/fan_control.md).

---

## 4. Lighting, Display & Battery

- **Lighting:** Configure RGB keyboards (per-key, 4-zone, or 3-zone depending on hardware), light bars, cover logos, and mode keys, including dynamic effects, audio-reactive modes, and per-mode palette synchronization.
- **Display:** Switch refresh rates on the active display and optionally enable automatic 60 Hz switching on battery for the built-in panel. **LCD Overdrive** is exposed when supported.
- **Battery:** Enable the 80% **Battery Charge Limit**, configure **USB Power-Off Charging** cutoffs, and run **Battery Calibration** on AC power when supported by firmware.

---

## 5. Games, Game Launcher & Performance Overlay

- **Games & Game Launcher:** Import games automatically from **Steam**, **Epic Games**, **GOG**, and **Xbox**, scan folders, or add standalone executables. Browse with a keyboard or Xbox/XInput controller (`D-pad` / left stick to move, `A` to launch, `Y` to favorite, `B` to close, `Ctrl+F` to search).
- **Per-Game Profiles:** Assign a performance mode, CPU/GPU tuning limits, and fan override to a game. PreySense detects active game sessions and restores your previous settings when the game exits.
- **Performance Overlay:** Toggle an always-on-top native overlay showing live FPS, frame time, CPU/GPU temperatures, clocks, power draw, fan RPM, VRAM, RAM, and battery metrics.

### Default Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| **Predator Key** | Show or hide the Dashboard |
| **Predator Key + 1–5** | Switch to Eco, Quiet, Balanced, Performance, or Turbo |
| **Predator Key + G** | Open Game Launcher (idle) or Game Tuning (in-game) |
| **Predator Key + R** | Toggle the Performance Overlay |
| **Chassis Mode / Turbo Key** | Cycle available performance modes |
| **Esc** | Close the focused PreySense window |

You can customize `Predator +` bindings and alternative global hotkeys in **Settings → Hotkeys**.

---

## 6. Diagnostics & Hardware Support

Open **Settings → Hardware Diagnostics** to inspect live driver, EC, WMI, power, fan, display, battery, and lighting capabilities, or export a sanitized Markdown diagnostic report.

If a feature is unavailable on your laptop model, run the read-only [Hardware Probe](../../tools/hardware-research/USER-GUIDE.md) and open a [Hardware Support Request](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml) with the reviewed ZIP archive.
