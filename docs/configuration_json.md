# PreySense settings (`preysense.json`)

PreySense saves all settings in `preysense.json` beside `PreySense.exe` (not in AppData). It holds your preferences, tuning values, and captured factory defaults. Your SteamGridDB API key is stored in the same file, encrypted with Windows DPAPI (`Games.SteamGridDbApiKeyProtected`). PreySense doesn't store its own settings in the Windows registry (Windows-owned items like Run on Startup still use Windows Task Scheduler).

## Format and compatibility

Native Rust PreySense (**v4.0.0+**) uses sparse `"SchemaVersion": 5` (defined in `crates/preysense-config/preysense.v5.schema.json`), with strict import and rollback export support for legacy `"SchemaVersion": 4` (first released in **v3.3.3**). Older versions (`1`, `2`, `3`), future versions, and files missing a version are rejected **without changing the file**. If you're upgrading from a version older than v3.3.3, update through **v3.3.3** first. When no file exists yet, PreySense starts with defaults in memory and waits until something changes before creating it.

SchemaVersion **4** reference details (preserved for import/export compatibility):

- `Fans` stores global `CustomMethod` (`0` = Software, `1` = NativeEc / Firmware), `InterpolationMode` (`1` = Linear for Software), `HysteresisCelsius` (UI `0–5`, default `3`; saved values up to `126` preserved), and `SoftwareResponseMode` (`0` = Fast, `1` = Balanced, `2` = Smooth; default Balanced). The response mode sets the Software temperature smoothing, and its falling-temperature EMA paces fan ramp-down. The legacy `DecreaseDelaySeconds` is reset to `0` on load and has no effect; PreySense v4.0.0 drops it.
- Fixed sliders store explicitly saved `WmiCpuBoostPercent` and `WmiGpuBoostPercent` per profile. These one-time requests use direct EC when qualified or Acer WMI on unknown systems. Without both values, slider-only systems use Auto. Stored curves remain available on verified EC hardware.
- `Fans` per-mode profiles (`Quiet`, `Eco`, `Balanced`, `Performance`, `Turbo`) store `ControlMode` (`0` = Auto, `1` = Max, `2` = Custom). Software `SoftwareCoolingPoints` stores paired, strictly increasing CPU and GPU temperatures and either a pair of absolute RPM targets or the EC boost requests underlying the RPM graph. `CoolingPercent` stores the CPU request. Optional `GpuCoolingPercent` inherits that value when absent. Editing either channel preserves the other target. The farther-progressed sensor selects a shared curve position, and each fan interpolates its own target. Legacy independent Software curves reset once to factory-derived coordinated defaults. Existing valid coordinated curves and Firmware Custom profiles are preserved. Software preserves all distinct valid temperatures, including profiles with more than ten points.
- Software’s first point can use a nonzero RPM target. Firmware `UnifiedNativePoints` and `NativeStages` are bounded by the verified layout. On qualified PHN16S-71 firmware, `NativeCustomCpuCeilingRpm` and `NativeCustomGpuCeilingRpm` independently accept 0 RPM through the detected factory ceiling. Normal targets must fit these ceilings. Null means factory, and the terminal record’s structural fields stay protected.
- PHN16-71 firmware profiles use eleven 10-byte stages with independent CPU and GPU transitions. Stage 10 is the highest normal stage. Software profiles can store independent CPU and GPU RPM targets per point using the same schema.
- `Fans.UseSlider` and the legacy fields `ManualCpuBoostPercent` and `ManualGpuBoostPercent` remain unused. Hardware capabilities determine which editor appears.
- Unverified default `Fans.CpuMaxRpm` / `Fans.GpuMaxRpm` fields are removed; measured maximums are stored in `Fans.Calibration` with model, BIOS, and EC provenance.
- `Fans.CoolBoostEnabled` persists CoolBoost state on supported hardware.

Other current settings:

- SteamGridDB API keys are sealed with Windows DPAPI into `Games.SteamGridDbApiKeyProtected` (never written as plaintext).
- Invalid or incomplete `General.CustomTheme` palettes are discarded; a selected Custom theme without a valid palette falls back to Graphite. Unsupported overlay theme values fall back to `"MatchApplication"`.
- Built-in theme selections are preserved as written. Dark is not remapped to Charcoal. Charcoal remains an ordinary selectable theme.
- Expanded application and overlay theme catalogs, game favorites/store metadata, and related fields are part of the current format rather than historical migration steps.
- CPU PL1/PL2 sliders use a 5–250 W configurable range with 5 W drag increments and 1 W keyboard/manual entry; previously saved power requests above 250 W are normalized to 250 W on load while factory calibration readings remain unchanged.

Do not use a newer `preysense.json` with an older PreySense executable that does not understand the current schema.

Saved files use two-space indentation, stable section/property ordering and consistent line breaks. CPU settings appear together, followed by GPU settings; captured factory profiles are ordered Quiet, Eco, Balanced, Performance, Turbo. Null tuning values stay null and explicit zero values stay zero. Unknown properties at the root, Tuning and individual tuning-profile levels are preserved during supported-version saves.

Current serialized names are `CpuTurboTimeLimitSeconds`, `GpuNominalPowerWatts`, `BackgroundOpacityPercent` and `TextOpacityPercent`.

## Persistence behavior

- Writes use a same-directory temporary file, `FileStream.Flush(true)`, then `File.Replace` / `File.Move`.
- Identical content skips rewriting the file.
- Malformed JSON and invalid settings report errors; the service does **not** silently reset to defaults or invent last-known-good backups.
- Rapid UI edits may use coalesced (`ScheduleUpdate`) disk writes; explicit `Update` / `Commit` / `Save` / `Flush` persist durably. Shutdown flushes pending writes.
- Orphaned `preysense.json.*.tmp` files are cleaned at startup.
- PreySense does **not** ship profile import/export, custom themes, theme-file sharing, automatic backups, or a dedicated configuration-management UI. To transfer settings between PCs, copy `preysense.json` manually. Re-enter the SteamGridDB API key on the new Windows user or computer (DPAPI protection is user-specific). Validate hardware-specific values (fan max RPM, factory calibration, lighting device IDs, absolute game paths) after copying.

## Main sections

| Section | Purpose |
| --- | --- |
| `General` | Language (`en-US`, `zh-CN`, `hi-IN`, `es-ES`, `fr-FR`, `tr-TR`), built-in or Custom theme, optional `CustomTheme` RGB palette (Background, Surface, Control, Text, Secondary, Border, Accent), Glass `CustomAccentColor`, `Hotkeys` alternative bindings (e.g. `"Overlay": "Ctrl+Alt+O"`) and `Hotkeys.PredatorKeys` with Windows virtual-key numbers for Games, Overlay, and the five performance modes, `ModeKeyBehavior` (0 cycle, 1 toggle Turbo, 2 toggle Performance), tuning enable flag, and `SkippedUpdateVersion`. |
| `Display` | Automatic refresh-rate preference, cached LCD overdrive support, and last verified overdrive state. Set `LcdOverdriveSupported` to `null` to detect support again on startup. |
| `Battery` | Charge-limit and USB power-off charging preferences. |
| `Session` | Desired power modes for the session, AC and battery, plus GPU-mode preference. Mode codes: 0 Quiet, 1 Balanced, 4 Performance, 5 Turbo, 6 Eco. |
| `Tuning` | Optional `CpuThermalLimit` global enable and target in °C, plus the local firmware baseline and restoration state maintained by PreySense. Per-mode power profiles and their factory defaults are separate. |
| `Fans` | Per-mode Auto/Max/Custom fan control and stage values, and fan maximum RPM. |
| `Lighting` | Shared Mode lighting palette/brightness plus Keyboard, Cover, and per-device lighting configuration. |
| `Overlay` | Visibility, FPS, scale, opacity, position and selected metric slots. |
| `Games` | Game detection and per-executable mode/tuning `Profiles` (API key is not stored in plaintext here). |
| `AdvancedCpuTuning` | Optional JSON-only `PCores` map (`"0"`–`"15"`) setting `MaxRatio` per physical P-core on startup and resume for qualified Intel hybrid CPUs (Alder Lake, Raptor Lake, Meteor Lake, Arrow Lake, Panther Lake; processor-dependent via CPUID `0x1A`/`0x1F`, `MSR 0x194` lock check, and OC mailbox `0x150` status/readback verification — no BIOS or EC version hardcoding). Unspecified cores stay untouched; PHN16S-71 (`0xC6`) is live-verified, other listed CPU models require live validation. |

A preference is a desired setting, not confirmation of a live hardware reading. The application verifies hardware operations separately.

The accompanying `preysense.schema.json` lists supported fields for the canonical version 4 format.

## Game library identity and favorites

A game profile can store its source in `Store` and the platform identifier in `StoreId`. Older profiles infer their source from existing launch metadata when possible. A legacy GOG entry can recover its store and ID when its saved installation directory has a matching GOG manifest for the exact executable. Ambiguous entries continue to appear as Standalone. Artwork-provider matches do not update the source. `IsFavorite` defaults to false and is shared by Games and Game Launcher. Optional `DateAddedUtc` and `LastPlayedUtc` timestamps support library sorting; Last Played updates when an exclusive game session activates successfully.

## Game power limits

New games inherit their selected performance mode. With the game’s `ApplyCpuLimits` or `ApplyGpuLimits` switch off, the corresponding fields in the game profile are ignored. PreySense reads the selected mode’s current PL1, PL2, Tau and GPU cap when applying the profile. An enabled override applies only to that game and stays in effect across mode changes. Turning it off returns to **Mode default**.

For example, a Turbo game inherits Turbo’s saved 150 W GPU cap even when the desktop was using Performance at 180 W. If Turbo has no cap, PreySense releases its own cap and leaves GPU power management to the driver and firmware. A slider’s fallback value is only a starting point for editing. The existing AC, Eco, hardware tuning and GPU availability checks still apply. Game exit restores the pre-game settings.

## Game fan behavior

Game profiles store `ApplyFanOverride` (default `false`, inheriting the selected performance mode's complete fan configuration) and `FanMode` as Auto (0), Max (1), or Custom (2). When migrating earlier schemas, explicit `Max` (`1`) or `Custom` (`2`) selections set `ApplyFanOverride = true`, while historical `Auto` (`0`) defaults migrate to `ApplyFanOverride = false` so mode fan curves are inherited. Custom uses the existing Fans profile for the selected performance mode. Game sessions restore the pre-game fan settings.

## Fan maximum RPM & calibration

`Fans.Calibration` stores `CpuMeasuredMaxRpm` and `GpuMeasuredMaxRpm` recorded by previous versions, alongside `Model`, `BiosVersion`, `EcVersion`, and `MeasuredAtUtc`. Measurements are ignored if the laptop's model, BIOS, or EC identity no longer matches. On laptops with a verified factory reference (`PHN16S-71` EC `1.08`), measured maximums also disambiguate hardware fan-table variants.

## USB power-off charging

`Battery.UsbPowerOffChargingCutoffPercent` defaults to `0` (disabled). Choose `10`, `20` or `30` to keep the supported charging USB port powered while the laptop is shut down, until the laptop battery reaches that percentage.

## Tuning values

The five user profiles are `Quiet`, `Eco`, `Balanced`, `Performance` and `Turbo`. Unset numeric values remain null. Apply writes the selected controls to hardware, while Save also stores them.

| Profile field | Meaning |
| --- | --- |
| `ApplyCpuLimits` | Whether this profile's CPU limits should be applied. |
| `CpuPl1Watts` | Sustained CPU power selection (5–250 W). |
| `CpuPl2Watts` | Burst CPU power selection (5–250 W, independent of PL1). |
| `CpuTurboTimeLimitSeconds` | Turbo time-window selection; **449 means Infinite**, not literal seconds. |
| `CpuBoostMode` | Windows PERFBOOSTMODE, 0–6. |
| `CpuBoost` | Retained legacy on/off field; `CpuBoostMode` takes priority. |
| `ApplyGpuLimits` | Whether this profile's GPU power limit should be applied. |
| `WindowsPowerMode` | `Efficiency`, `Balanced`, `Performance`, `Unchanged`, or null for the Acer-mode default. |
| `GpuPowerCapWatts` | Absolute GPU runtime power cap in whole watts. |
| `GpuNominalPowerWatts` | Captured ERM4 per-mode GPU baseline wattage (or null). **Not measured draw.** |

`FactoryDefaults` is a separate map of driver-read mode records.

## Overlay layout

`ScalePercent` is 50–200. `BackgroundOpacityPercent` and `TextOpacityPercent` are 0–100. Position presets use Left/Center/Right and Top/Center/Bottom. Each `Slots` entry is a coupled metric (`CpuMetric` and `GpuMetric`).

`Theme` defaults to `MatchApplication` (follows the active application theme). Advanced appearance settings live in `Overlay` in JSON. Colors use `#RRGGBB`.

## Credentials

SteamGridDB API keys entered in the Games UI are protected with Windows DPAPI (`CurrentUser`) and stored in `preysense.json` as `Games.SteamGridDbApiKeyProtected` (Base64). The decrypted key is never written to JSON or logs. Copying `preysense.json` to another Windows user or computer requires re-entering the API key.

## Lighting

`Lighting.PowerModeColors` is the single authoritative performance-mode color palette shared across all lighting devices using Mode lighting (`Eco` = `06`, `Quiet` = `00`, `Balanced` = `01`, `Performance` = `04`, `Turbo` = `05`). Only non-default `#RRGGBB` overrides are persisted; omitted modes use the firmware default palette. `Lighting.ModeBrightness` (`0`–`100`, default `100`) controls shared Mode lighting brightness.

Per-device entries under `Lighting.Keyboard`, `Lighting.Cover`, and `Lighting.Devices` store independent effect selections, brightness, speed, static/custom colors, and `SyncWithKeyboard` without duplicating `PowerModeColors`. `Lighting.Keyboard` also preserves optional studio fields (`SecondaryColorHex`, `ThirdColorHex`, `FourthColorHex`, `AutoColor`, `OverlayEffectId`, `AnimationName`, and `PaintedKeys`) and supports `"MODE"`, `"HW:*"`, `"RS:<effectId>"`, and legacy `"DYN:*"` effect tags. The effect determines how many manual color inputs are available. Additional colors are retained when their slots are hidden. Custom animations, custom swatches, and favorites are stored as readable JSON in `lighting.json` beside `preysense.json`. When loading or migrating older configurations that contain per-device `PowerModeColors` copies, `ConfigurationMigrations` / `ConfigurationService` merges overrides into `Lighting.PowerModeColors` deterministically (preferring existing global `Lighting.PowerModeColors`, then `Lighting.Keyboard`, then keyboard device entries, then other devices sorted by ID) and removes the per-device copies.

## Overlay position

In the Rust app, **Overlay → Appearance** stores signed pixel adjustments in `Overlay.PositionOffsetX` and `Overlay.PositionOffsetY`. Positive values move the HUD right and down. Each defaults to zero and applies across layouts. The HUD stays within the display bounds. The existing `OffsetX` and `OffsetY` fields retain their meaning as distances from a saved corner.

## Application window geometry

PreySense does **not** persist application-window Left/Top/Width/Height coordinates or expose positioning selectors in Settings. Ordinary secondary windows use native CenterScreen; modal dialogs use CenterOwner; Dashboard tray/hotkey placement and Game Launcher/Game Tuning monitor placement remain runtime-only. Overlay HUD position (Overlay.PositionHorizontal / PositionVertical / offsets) remains first-class settings. Any stray retired geometry keys in hand-edited JSON are ignored on load and omitted on the next save.

