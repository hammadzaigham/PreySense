# Keyboard and cover lighting

The existing four-zone keyboard and cover editor uses **ENEK5130** HID. Additional detected devices use verified Acer HID targets, Acer/Darfon/Sunrex USB protocols, firmware-declared EC lighting, or the named pipe of an already-running Acer Lighting Service. PreySense does not launch OpenRGB or send AcerService TCP commands. See [device support and the per-key editor](lighting_devices.md).

---

## Applying changes

The editor captures lighting values on the UI dispatcher. HID writes, effect transitions and JSON saves run on one background worker. Rapid edits replace the pending snapshot while preserving whether keyboard or cover changes still need applying; they do not queue a long series of obsolete writes. Software-effect cover frames use the same worker and do not save the JSON on every frame. Hardware errors go to `debug.log`.

Static colors and their final brightness are applied together. Equal RGB values in all four zones use one all-zones HID report; mixed colors retain individual zone reports. A software animation stops after an unexpected frame error rather than retrying it every 100 ms.

Shutdown drains the final lighting save and waits for active writes before closing the device. This wait is limited to shutdown; interactive handlers do not wait synchronously for the hardware.

## Device

| | |
| :--- | :--- |
| Hardware | `HID\ENEK5130` (also seen as `VID_048D&PID_C985`) |
| Report | Feature report **`0xA4`**, **11 bytes** |
| Keyboard target | `0x21` |
| Cover logo target | `0x83` |
| Zone masks | `0x01`, `0x02`, `0x04`, `0x08` (all zones `0x0F`) |

`USB\VID_1025&PID_174B` report `0xA0` is the generic Acer EC channel. PreySense does **not** send RGB on `0xA0`.

Client: `PreySense.Core/Hardware/EnekRgbClient.cs`. `AcerCoverLogoHidClient` is a thin wrapper around `SetLogoLighting`.

### Keyboard packet

| Byte | Field |
| :---: | :--- |
| 0 | Report ID `0xA4` |
| 1 | Target `0x21` |
| 2 | Effect opcode |
| 3 | Brightness 0–100 |
| 4 | Speed |
| 5 | Direction |
| 6–8 | R, G, B |
| 9 | Zone mask |
| 10 | `0x00` |

Identical zone colors are sent once with mask `0x0F`. Mixed colors are four reports.

### Cover logo packet

Same layout with target `0x83`. Logo effect opcodes: static `0x02`, breathing `0x04`, neon `0x05`. Off is brightness 0 / mode 0.

---

## Hardware keyboard effects

Run on the controller. PreySense sends one report and stops.

| UI index | Name | Opcode |
| :---: | :--- | :---: |
| 0 | Static (4-zone) | `0x02` |
| 1 | Breathing | `0x04` |
| 2 | Neon | `0x05` |
| 3 | Wave | `0x07` |
| 4 | Shifting | `0x08` |
| 5 | Zoom | `0x09` |
| 6 | Snake / Meteor | `0x0A` |
| 7 | Disco / Twinkling | `0x0B` |

The EC does not expose live per-zone color while Wave, Ripple, Zoom, Snake, or Disco are running.

Direction is shown only for recovered directional effects. The OEM HID keyboard metadata advertises Left/Right for Wave and Shifting; the EC keyboard metadata advertises Left/Right/Up/Down/Horizontal/Vertical for Wave and Left/Right for Shifting. USB and service devices use their own per-effect direction capability flags. These are the recovered controller labels; clockwise/counterclockwise meanings have not been established for these controllers. Direction values are saved per device (and under `Lighting.Keyboard.Direction` for the built-in editor).

Duplicate HID endpoints, EC fallbacks and service aliases no longer create duplicate target tabs. One preferred transport is shown for the physical keyboard, the Turbo Key (including Mode Key aliases), cover/base logo, and each separately identified bar. Transports remain available internally for existing fallback writes. Device tabs share the available width; long labels wrap rather than being truncated. The rear bar is labelled Dynamic Bar.

Dynamic Bar Static provides Sync All LEDs. Enabling it copies the selected LED color across the bar; subsequent color edits affect all LEDs. Turning it off restores independent LED editing. The switch is saved per device.

Mode lighting uses explicit RGB writes with the palette recovered from the PHN16S-71 BIOS V1.26 EC image: Eco `#10FF10`, Quiet `#A0FF90`, Balanced `#00AEC7`, Performance `#2E09D0`, Turbo `#C700FF`. Custom per-mode color overrides remain supported. This path does not request firmware OPMODE.

---

## Software animations

`PreySense.Lighting.UnifiedLightingEngine` renders a 128-cell `Frame` and dispatches to registered `ILightingTransportSink` adapters with per-sink rate limits (`60` FPS USB per-key, `15` FPS ENEK/HID keyboard, `10` FPS EC/WMI, `30` FPS HID lightbars/logos), unchanged-frame suppression, outdated-frame coalescing, and zero continuous loop ticks when parked on Static, Painted, or hardware `KeyboardEffect` modes. It replaces the legacy four-zone-only `CustomLightingEffectsEngine` and streams 120+ per-key effects, 27+ N-zone (3-zone and 4-zone) effects, custom keyframe animations, WASAPI loopback music reactivity, and privacy-preserving scan-code reactive typing overlays (reusing PreySense's active `KeyboardHook`).

Idle timeout: if keyboard backlight timeout is > 0 while a continuous software effect is active, the engine suppresses the EC hardware idle timer (`0`), monitors `KeyboardActivity.LastKeyTick`, sends a single zero-brightness dim frame across synced sinks upon timeout, and wakes immediately on the next keypress.

---

## Cover logo modes

The lid LED only implements Off, Static, Breathing, Neon. It cannot play Wave or the software animations.

---

## Sync With Keyboard

`IsCoverSyncWithKeyboard` and synced `ModeKey` / `LightBar` targets:

| Keyboard effect | Logo / Mode Key |
| :--- | :--- |
| Static | Average of the keyboard zones/keys, **static** |
| Software | In-engine `ILightingTransportSink` live projection (`AverageActiveColor` / `ZoneLayout.Average`) at the sink's `MaxTargetFps` |
| Breathing | Selected keyboard color, **breathing** |
| Neon | Selected keyboard color, **neon** |
| Other hardware (Wave, Ripple, …) | Selected keyboard color, **static** |

Brightness and speed follow the keyboard sliders while sync is on.

---

## Timeout and power

Keyboard backlight timeout is written through the same lighting stack (`SetKbdBacklightTimeoutSeconds`). Cover power is logo mode 0.

If `EnekRgbClient.IsAvailable` is false, lighting calls are no-ops.
