# PreySense User Guide

PreySense is a lightweight Windows app for supported Acer Predator and Nitro laptops. You only see the controls your laptop actually supports.

---

## 1. Install and start

1. Install the [.NET 10 Desktop Runtime (x64)](https://dotnet.microsoft.com/download/dotnet/10.0) on Windows 10 or 11 (x64).
2. Download **[PreySense.exe](https://github.com/hammadzaigham/PreySense/releases/latest/download/PreySense.exe)** and put it in a permanent folder you can write to (not `Downloads` or `Program Files`).
3. Close PredatorSense or NitroSense before opening PreySense so the two apps don't fight over the same controls. Optional helper scripts for pausing Acer's background services are in [`docs/scripts/`](../scripts/).
4. Run **PreySense.exe** as **Administrator** to use power limits, custom fan curves, and hardware diagnostics.

Your settings are saved in `preysense.json` beside `PreySense.exe`, and logs are saved in `preysense.log` in the same folder (or `%LOCALAPPDATA%\PreySense\` if that folder isn't writable).

Closing the Dashboard hides it to the system tray while fan curves, hotkeys, the overlay, and game detection keep running. To exit completely and restore your laptop's default fan behavior, choose **Quit** in the tray menu or **Settings → Quit PreySense**.

---

## 2. Performance modes and power limits

Depending on your laptop and whether you're plugged in, PreySense offers up to five modes:

- **Plugged in:** Eco, Quiet, Balanced, Performance, and Turbo
- **On battery:** Eco, Quiet, and Balanced (Performance and Turbo are plugged-in only)

Under **Tuning**, you can set per-mode limits:
- **CPU power limits (PL1 / PL2, 5–250 W)**, **Turbo time limit (Tau)**, and optional **CPU temperature limit (TCC)** and **Processor boost** settings.
- **GPU power limit** and **GPU mode / MUX / NVIDIA Advanced Optimus** switching when your laptop supports them.
- **Charger power presets** on supported models.

Use **Apply** to test a change right away or **Save** to keep it for that mode. **Factory Reset** restores your laptop's saved defaults.

---

## 3. Fans and cooling

Each performance mode keeps its own fan setting (**Auto**, **Max**, or **Custom**):

- **Auto:** Lets your laptop control the fans normally.
- **Max:** Runs the fans at full speed.
- **Software Custom:** Adjusts fan speed along your curve as temperatures change, using the higher demand from the CPU or GPU. You can tune **Hysteresis** and **Decrease Delay** to avoid rapid speed changes.
- **Firmware Custom & Advanced Stage Editor:** On supported laptops, saves your curve straight to the laptop itself so the fans follow it automatically without background updates.
- **Zero-RPM & linked fans:** CPU and GPU fans move up and down together with temperature. Setting a point to 0 RPM is supported wherever your laptop allows the fans to stop.

To check what your model supports, see [Hardware Compatibility](../hardware/compatibility-matrix.md) and [Fan Control Reference](../hardware/fan_control.md).

---

## 4. Lighting, display, and battery

- **Lighting:** Control per-key, 4-zone, or 3-zone RGB keyboards, light bars, lid/base logos, and mode keys. Choose dynamic effects, music-reactive modes, typing effects, or match colors to your performance mode.
- **Display:** Change the refresh rate of your active screen and optionally switch the built-in screen to 60 Hz on battery. **LCD Overdrive** appears when supported.
- **Battery:** Turn on the 80% **Battery Charge Limit**, choose **USB Power-Off Charging** limits, and run **Battery Calibration** while plugged in when supported.

---

## 5. Games, Game Launcher, and Performance Overlay

- **Games & Game Launcher:** Import games from **Steam**, **Epic Games**, **GOG**, and **Xbox**, scan folders, or add individual `.exe` files. Navigate with a keyboard or Xbox controller (`D-pad` / left stick to move, `A` to launch, `Y` to favorite, `B` to close, `Ctrl+F` to search).
- **Per-game profiles:** Give any game its own performance mode, power limits, and fan setting. PreySense applies them when the game starts and restores your previous settings when you close it.
- **Performance Overlay:** Show a customizable overlay on top of games with live FPS, frame time, CPU/GPU temperatures, clocks, power draw, fan RPM, VRAM, RAM, and battery info.

### Default shortcuts

| Shortcut | Action |
| --- | --- |
| **Predator Key** | Show or hide the Dashboard |
| **Predator Key + 1–5** | Switch to Eco, Quiet, Balanced, Performance, or Turbo |
| **Predator Key + G** | Open Game Launcher (or Game Tuning while in a game) |
| **Predator Key + R** | Toggle the Performance Overlay |
| **Mode / Turbo Key** | Cycle through available performance modes |
| **Esc** | Close the active PreySense window |

You can change these shortcuts in **Settings → Hotkeys**.

---

## 6. Diagnostics and getting help

Open **Settings → Hardware Diagnostics** to see what PreySense detects on your laptop and export a summary report with personal details removed.

If a control is missing or doesn't work on your laptop, create a report with [PreySense Probe](../../tools/hardware-research/USER-GUIDE.md) and attach both the report ZIP and `preysense.log` to a [Hardware Support Request](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml).
