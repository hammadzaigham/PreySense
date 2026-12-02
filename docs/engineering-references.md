# PreySense Engineering References

Concise reference library for PreySense development. Consult this file before researching the same topic again. Always inspect actual source, tests, compatibility, and license before adopting patterns or code.

---

## Starting Reference Catalog

| Area | Starting Open-Source References | Notes / Local Status |
| --- | --- | --- |
| **Hardware control** | [Handheld Companion](https://github.com/Valkirie/HandheldCompanion), [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor), [G-Helper](https://github.com/seerge/g-helper) | Consult before adding/refactoring ACPI/WMI/fan/power/GPU control. |
| **Adapter / ACTP power limits** | [Faxcon/acer-nitro-power-limit-unlock](https://github.com/Faxcon/acer-nitro-power-limit-unlock) (`AGPL-3.0`) | Research reference for Acer firmware ACTP / adapter input caps ([Reddit](https://www.reddit.com/r/AcerNitro/s/f4tRZ2jP4U)). PreySense implements AC Adapter Power Limit independently in `AdapterPowerLimitService`; **do not copy** ACTPFix/ProjectHookFix sources (AGPL). Attribution only. |
| **Game library & artwork** | [Playnite](https://github.com/JosefNemec/Playnite), [RubyLight](https://github.com/RamazanKara/Rubylight) | Bounded artwork decoding, Steam/store discovery, and file-stamp cache invalidation in `PreySense.Core/Games/GameArtworkService.cs` and `QuickGamingWindow`. |
| **Game-session lifecycle** | [Handheld Companion](https://github.com/Valkirie/HandheldCompanion), [Feral GameMode](https://github.com/FeralInteractive/gamemode) | Single authoritative `GameSessionCoordinator` and `GameLaunchWatcher` (`K32EnumProcesses` + `GetForegroundProcess`). |
| **WPF controls & theming** | [WPF UI](https://github.com/lepoco/wpfui), [ModernWpf](https://github.com/Kinnara/ModernWpf), [MahApps.Metro](https://github.com/MahApps/MahApps.Metro) | Keep native WPF `ResourceDictionary`, `DynamicResource`, and `DESIGN.md` tokens; do not import a full third-party control framework. |
| **Localization** | [PowerToys](https://github.com/microsoft/PowerToys), [ShareX](https://github.com/ShareX/ShareX), [Flow Launcher](https://github.com/Flow-Launcher/Flow.Launcher) | PreySense uses RESX + live binder (`LocalizationService` + `{loc:Translate Key}`) across 6 languages. |
| **Tray & flyout behavior** | [EarTrumpet](https://github.com/File-New-Project/EarTrumpet), [Twinkle Tray](https://github.com/xanderfrangos/twinkle-tray), [PowerToys](https://github.com/microsoft/PowerToys) | `WindowVisibilitySession`, `AutoHideScope`, and `TrayIconManager` follow external-focus-only auto-hide and deterministic hook/handler cleanup. |
| **Application updates** | [Velopack](https://github.com/velopack/velopack), [PowerToys](https://github.com/microsoft/PowerToys) | Single-file portable updater in `UpdateCheckService` + `UpdateWindow` validates shutdown readiness, retries transient locks on replace, and preserves `preysense.json`. |
| **UI Automation** | [FlaUI](https://github.com/FlaUI/FlaUI) | Elevated PowerShell UIA toolkit in `test_tools/UiAutomation.ps1`. |
| **Icons** | [Lucide](https://github.com/lucide-icons/lucide) | Vector geometry in `PreySense.Frontend/Styles/LucideIcons.xaml`. |
| **Predator / Nitro key & HID** | [Win11-Key-Remapper-Acer-Nitrosense](https://github.com/Ricardokraus/Win11-Key-Remapper-Acer-Nitrosense) (`MIT`), [Div-Acer-Manager-Max](https://github.com/PXDiv/Div-Acer-Manager-Max) (`GPL-3.0`, pattern inspection only), [nitrous](https://github.com/jeremyaliparo/nitrous) (`MIT`), [AeroForge](https://github.com/Faxcon/aeroforge-nitrosense-alternative-testing), [predator-sense](https://github.com/cleyton1986/predator-sense) (`GPL-3.0`, pattern inspection only) | `KeyboardHook` matches raw `scanCode == 0x75` (`E0 75`); `HidModeKeyWatcher` handles Chicony `0x04F2` `0x0088` `04 81 FF` Mode key (`PHN16-71`), `1025174B` Mode key (`PHN16S-71`), and non-Chicony `0x0088`/`0x0001` `81 FF` NitroSense Dashboard HID reports with cross-path deduplication. |
| **Native Windows APIs** | [.NET WPF](https://github.com/dotnet/wpf), Microsoft Win32 / DWM docs | Used for `WM_ERASEBKGND`, `CompositionTarget.BackgroundColor`, DPAPI `CurrentUser`, `RenderMode.SoftwareOnly`, and `WindowPlacement`. |

---

## Decision Log

### AC Adapter Power Limit (ACTP research attribution)
- **Problem:** Document and implement supported adapter input-power presets without importing incompatible licenses.
- **Sources:** [Faxcon/acer-nitro-power-limit-unlock](https://github.com/Faxcon/acer-nitro-power-limit-unlock) (`AGPL-3.0`, research/docs only) and Faxcon’s public ACTP write-ups.
- **Decision:** Credit Faxcon for discovery of firmware-enforced adapter caps / ACTP. Implement PreySense controls in `AdapterPowerLimitService` from PreySense’s own hardware investigation. Do **not** vendor ACTPFix or ProjectHookFix (`AGPL-3.0`). Keep README Acknowledgments updated when the feature is described in releases.
- **Validation:** `AdapterPowerLimitTests`; model allow-lists and capability gating in UI.

### Configuration SchemaVersion 3 Architecture
- **Problem:** Replace multi-step intermediate development schemas with a clean, single-pass configuration model anchored on the public `v3.1.6` (`SchemaVersion = 2`) baseline.
- **Sources:** `microsoft/PowerToys` (`MIT` — atomic temp+replace settings persistence), Windows DPAPI `CurrentUser` (`ProtectedData`).
- **Decision:** Ship `CurrentSchemaVersion = 3` (`PreySenseConfig`) with one-pass normalization into `preysense.json` beside the executable. Keep `Dark`, `Light`, `Glass`, and `Charcoal` as selectable themes without remapping. Seal SteamGridDB API keys via DPAPI (`DpapiStringProtector`) inside `preysense.json` with an in-memory plaintext cache in `ConfigurationService` that invalidates on key change, removal, reset, reload, and `Shutdown()`. `UpdateCore` clones via compact UTF-8 `CloneSerializerOptions` (`WriteIndented = false`) to preserve snapshot isolation and failed-write recovery.
- **Validation:** `ConfigurationServiceTests`, `ConfigurationPersistenceHardeningTests`, and `ConfigurationJsonUsabilityTests`.

### Equal Store Discovery, Favorites Synchronization & Artwork Caching
- **Problem:** Discover Steam, Epic, GOG, and Xbox libraries uniformly, keep Game Launcher / Game Tuning synchronized with favorites and artwork refreshes, and avoid LOH allocations during bitmap loading.
- **Sources:**
  - [Playnite](https://github.com/JosefNemec/Playnite/blob/4673c9e0cb8ab58c308e1d2c4a31efc222d35730/source/PlayniteSDK/Plugins/LibraryPlugin.cs) (`4673c9e0cb8ab58c308e1d2c4a31efc222d35730`, `MIT`) — store-scoped provider IDs, `DecodePixelWidth` bitmap sizing, and bounded image cache.
  - [RubyLight](https://github.com/RamazanKara/Rubylight/blob/d25790334fda2880b195373f677f42192e6c72/client/app/src/main/java/com/limelight/ui/CoverCard.java) (`d25790334fda2880b195373f677f42192e6c72`, `GPL-3.0`, pattern inspection only) — stable artwork slot and visible focus.
- **Decision:** Scope provider IDs per store behind `GameStoreDiscovery` and deduplicate in `MainViewModel.Games` with `HashSet` lookups. `GameArtworkService` caches `ResolveSteamPath(bool forceRefresh)` under `_steamPathGate` (auto-revalidating if the directory disappears or on `forceRefresh`/`ClearCache`) and checks headers via `stackalloc byte[16]`. `ArtworkDecodeHelper.LoadFrozenBitmap` streams from a single `FileStream`. `QuickGamingWindow` subscribes to `GameProfiles.CollectionChanged` (dispatcher-marshaled) and `GameFavoriteChanged`, and the shared, byte-bounded bitmap cache validates `(LastWriteTimeUtc, Length)` off the UI thread so Refresh Artwork overwrites invalidate immediately.
- **Portrait cards:** PortraitGameCard composes existing controls using the native UserControl pattern ([WPF control authoring](https://learn.microsoft.com/en-us/dotnet/desktop/wpf/controls/control-authoring-overview)). The resolver validates cover dimensions before caching, ranks trusted SteamGridDB candidates, and reads official Steam icons from the native client cache. Covers and fallback icons use separate cache filenames.
- **Validation:** `GameStoreDiscoveryTests`, `GameFavoriteOrderingTests`, `GameArtworkServiceTests`, and `QuickGamingCardSyncTests`.

### Predator Key + G Shortcut & QuickGamingWindow Lifecycle
- **Problem:** Toggle Game Launcher (idle) / Game Tuning (active game session) via `Predator Key + G` without delaying single Predator key presses, without affecting normal `G` input, and with safe focus restoration.
- **Sources:**
  - `seerge/g-helper` (`f4b1435fecdee4b6bf4e9c0efa1d25944a8237b6`, `app/Input/KeyboardHook.cs`, `GPL-3.0`, pattern inspection only).
  - [PowerToys global hook](https://github.com/microsoft/PowerToys/blob/b0ac6c86ce7c6680deac8aac2177f421921efa09/src/modules/PowerOCR/PowerOCR/Keyboard/GlobalKeyboardHook.cs) (`MIT`, pattern inspection only) — pass-through of unhandled input and deterministic hook cleanup.
  - [Handheld Companion QuickTools](https://github.com/Valkirie/HandheldCompanion/blob/ed6bc5153f6f316f9545ec176e739e61e359244b/HandheldCompanion/Views/Windows/OverlayQuickTools.xaml.cs) (`CC BY-NC-SA 4.0`, pattern inspection only).
- **Decision:** Low-level hook recognizes Predator scan code `0x75` and consumes fresh `G` keydown/repeats/keyup only for the chord. `QuickGamingWindow` uses an on-demand virtualized WPF list, existing launcher/artwork caches, XInput polling while focused, and `GameSessionCoordinator` command gating for active session tuning.
- **Validation:** `HotkeyModeFilterTests`, `GameTuningTests`, `ExclusiveGameSessionTests`, and `QuickGamingCardSyncTests`. Physical `Predator Key + G` chord manually verified on target OEM laptop hardware.

### PredatorSense & NitroSense Key Compatibility
- **Problem:** Support NitroSense keys across both Windows `WH_KEYBOARD_LL` (`scanCode 0x75`) and vendor HID `0x0088` / `0x0001` (`81 FF`) reports without regressing Predator Key chords, ordinary `VK 0xFF` keys, or Chicony `0x04F2` Mode-key handling.
- **Sources:**
  - [Win11-Key-Remapper-Acer-Nitrosense](https://github.com/Ricardokraus/Win11-Key-Remapper-Acer-Nitrosense) (`MIT`) — AutoHotkey `WH_KEYBOARD_LL` notes (`0x175` = `scanCode | ((flags & 1) << 8)`, i.e., raw `scanCode 0x75` with `LLKHF_EXTENDED`; `VK 0xFF` is shared with Win Lock `0x59`/`0x62` so `VK 0xFF` alone must never be matched).
  - [Div-Acer-Manager-Max](https://github.com/PXDiv/Div-Acer-Manager-Max) (`GPL-3.0`, pattern inspection only) — AT keyboard scan code `0x75` (`0xf5` with release bit) / Linux keycode `425`.
  - [jeremyaliparo/nitrous](https://github.com/jeremyaliparo/nitrous) (`MIT`, Copyright (c) 2026 Jeremy Aliparo) — `NitroKeyHook.cs` (`WH_KEYBOARD_LL` `scanCode 0x75` plus `UsagePage = 0x0088, Usage = 0x0001` press-only `81 FF` HID reports on `AN515-57`) and `AcerEcHid.cs` (`1025:174B` `UsagePage = 0x0088`).
  - [Faxcon/aeroforge-nitrosense-alternative-testing](https://github.com/Faxcon/aeroforge-nitrosense-alternative-testing) (`nitro_key.rs` / `aeroforge_hotkey_helper.rs`) — `WM_INPUT` keyboard `VKey 0x00FF` + `MakeCode 0x0075` with debounce.
  - [cleyton1986/predator-sense](https://github.com/cleyton1986/predator-sense) (`GPL-3.0`, pattern inspection only) — device-specific VID/PID/interface filtering before opening raw HID/input nodes.
- **Decision:** Keep `KeyboardHook.cs` matching raw `scanCode == 0x75` (`SC_PREDATOR`) with `1–5`, `R`, and `G` chords. Extend `HidModeKeyWatcher.cs` (event-driven overlapped I/O + `HidArrivalHub` arrival notifications) to also open non-exclusive `UsagePage = 0x0088, Usage = 0x0001` (`InputReportByteLength >= 3`) collections *excluding* confirmed Chicony Mode-key PIDs (`0x04F2:0117/011A/0119`). Classify `xx 81 FF` on `HidReportSource.NitroSpecialKey` as press-only `HotkeyKind.Dashboard` (without fabricating key-release events), while preserving `04 81 FF` on Chicony `0x04F2` and `04 85 FF` / `04 05 01` on `1025174B` as `HotkeyKind.Mode`. Coalesce duplicate `KeyboardHook` (`0x75`) and HID `Dashboard` activations via `DashboardActivationDeduplicator` (400 ms window).
- **Compatibility Status:**
  - **Locally verified (physical hardware):** Predator Key (`scanCode 0x75`) tap and `1–5`/`R`/`G` chords + `1025174B` Mode key on `PHN16S-71`, and Chicony `0x04F2` (`PID_0117/011A/0119`) `0x0088` `04 81 FF` Mode key on `PHN16-71`.
  - **Upstream-supported, physically unverified on target Nitro hardware:** NitroSense keys emitting `WH_KEYBOARD_LL` `scanCode 0x75` (`E0 75`) or press-only vendor HID `UsagePage = 0x0088, Usage = 0x0001` `xx 81 FF` reports (e.g., `AN515-57` per `jeremyaliparo/nitrous`).
- **Validation:** `HidModeKeyWatcherTests`, `KeyboardHookTests`, `ChiconySpecialKeyTests`, and `HotkeyModeFilterTests`.

### WPF Rendering, Lifecycle & Native Overlay Efficiency
- **Problem:** Eliminate per-frame GDI+ and WPF software-rendering allocations, redundant layout/text passes, and lingering window event handlers while preserving `RenderMode.SoftwareOnly` and `DESIGN.md` tokens.
- **Sources:**
  - [.NET WPF](https://github.com/dotnet/wpf) / Microsoft WPF Performance docs (`MIT`) — avoiding `VisualBrush`/`OpacityMask` offscreen render targets, freezing `Pen`/`Transform`/`EasingFunction`, and `HwndSourceHook` cleanup.
  - [EarTrumpet](https://github.com/File-New-Project/EarTrumpet) (`MIT` with excluded entities) & [WPF UI](https://github.com/lepoco/wpfui) (`MIT`) — deferred non-critical startup work and lightweight control rendering.
  - [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor) (`MPL-2.0`) & `seerge/g-helper` (`GPL-3.0`, pattern inspection only) — demand-gated GPU telemetry and `DEVPKEY_Device_PowerData` dGPU sleep checks.
- **Decision:**
  - **Window lifecycle:** `WindowSystemShadow` and `WindowPlacement` detach all `Loaded`/`IsVisibleChanged`/`SizeChanged`/`DpiChanged`/`SourceInitialized`/`Closed` handlers on close; `App.xaml.cs` defers `UpdateCheckService.CheckForUpdatesAsync()` by 5 s on a cancellable CTS and calls `AppLogger.Shutdown()` on exit.
  - **WPF rendering:** `GamesWindow.xaml` / Game Launcher / Game Configuration / Game Tuning use `GameArtworkFrame` (`460:215`, layout rounding, `CardBgBrush` letterbox) + `Image` (`Stretch="Uniform"`, Playnite-style proportional fit without logo crop; no scaling preference UI). `GameArtworkService` prefers Steam `header.jpg` / SGDB `460x215` then `920x430`. `RgbKeyboardLayout`, `WpfFanCurveControl`, `ThemedIcon`, and `ColorWheelControl` cache frozen `Pen`/`FormattedText`/`MatrixTransform`/`WriteableBitmap` keyed on DPI, dimensions, brush reference, and `SolidColorBrush.Color`; `Motion`/`WindowTransition`/`Controls.xaml` reuse frozen easings. Shared ComboBox/ContextMenu styles use theme-aware separators, auto scrollbars, and non-virtualized popup measure so long theme labels are not clipped.
  - **Native Overlay:** `HardwareOverlay` shares `OverlayLayoutMetrics` between `SyncDynamicWidthBeforePaint` and `PerformPaint`, caches FPS glyphs and graph `GraphicsPath`/`Pen`/`SolidBrush` instances, and runs `UpdateForegroundState` in `TickCore()` *before* the `_hidden || _screenshotHidden` early return so visibility recovery and foreground transitions remain active.
  - **Hardware & telemetry:** `DeviceHelper` uses `stackalloc` + `MemoryMarshal.Cast<byte, char>`, `TurboKeyWatcher` disposes `ManagementBaseObject` on each WMI event, and `HardwareKeyboardIdleTimeout` pulses `_wake` only when waking from idle dim.
- **Validation:** `OverlayEfficiencyTests`, `SharedUiRegressionTests`, `WindowVisibilitySessionTests`, `NativeWindowBackdropTests`, `TelemetryCoordinator` / `GpuDisplayState` tests, and elevated 60 s-per-scenario benchmarks in [performance.md](file:///d:/Development/PreySense/docs/performance.md).

### Fan Control Overhaul, CoolBoost & Native Fan Tables (SchemaVersion 4)
- **Problem:** Replace misleading `DutyPercent` / linear `MaxRpm` estimation with verified headroom semantics, model-specific factory reference resolution, CoolBoost support where genuine, and calibration provenance.
- **Sources:**
  - [archivesteak/opensense](https://github.com/archivesteak/opensense) (`GPL-3.0`, pattern/protocol inspection only — `AcerProtocol.cs`, `Capabilities.cs`, `AcerFirmwareProfile.cs`, `AcerModelProfile.cs`).
  - [cleyton1986/predator-sense](https://github.com/cleyton1986/predator-sense) (`GPL-3.0`, pattern inspection only).
  - [phaax/FanControl.AcerPredatorPH315](https://github.com/phaax/FanControl.AcerPredatorPH315) (`MIT`, `PredatorRegisters.cs`).
- **Decision:**
  - **Headroom & RPM Editor:** On `PHN16S-71 ZBJ-KQ EC 1.08`, `SetGamingFanSpeed` requests `BoostPercent = 100 * (RequestedRPM - FactoryRPM) / (MaximumRPM - FactoryRPM)`. `FanStage` stores `CpuBoostPercent` / `GpuBoostPercent` directly; `FanReferenceResolver.Resolve` requires explicit `PHN16S-71` + EC `1.08` identity, marks unmeasured Variant 0 as assumed, rejects ambiguous/conflicting calibration inferences, and falls back to `PercentageBoost` on unrelated models or unverified EC versions.
  - **PreySenseDriver.sys Direct EC XRAM Reader:** REA inspection of `PreySenseDriver.sys` (`0x140001ef0`) confirmed I/O port read/write IOCTLs (`0x80006430` / `0x80006434`) without modifying or re-signing the driver. Live hardware testing on `PHN16S-71` verified ITE `IT5570` (`ChipID = 0x5570`) at Super I/O `0x2E`/`0x2F` using indirect PNPCFG `D2ADR`/`D2DAT` (`0x2E`/`0x2F` → `0x11`/`0x10`/`0x12`), reading live `XRAM[0x0400..0x0419]` (`"Predator Helios Neo 16S AI"`) and `XRAM[0x054E] = 0x20` (`bit 0 = 0`, Variant 0: CPU `6800` / GPU `6400` RPM). `PreySenseDriverBackend.TryReadIteEcXramByte` serializes access under `_lock` and caches the detected variant during async capability probing, with **Measure Fan RPM** retained as a fallback. Full reverse-engineering of `ZBJ-KQ EC 1.08` (`C:\Windows\Firmware\BIOS_V1.26.fd` at `0x1E6B50`) and live `DSDT.aml` (`Field(ERAM)` `0x341DE..0x341ED`) confirmed ACPI EC `0x00..0xFF` maps to XRAM `0x0500..0x05FF` (`XRAM[0x054E]` = `EC[0x4E]`): bits `0..3` are `ESID` (cleared to `0` at `0x0ABCB`, never set in EC code or WMI/ACPI), bit 4 is `VGAF`, bit 5 (`0x20`) is `EDTS` (EC DTS ready flag), bit 6 is `UMAS`, bit 7 is unused; bit 0 also gates CPU PL1/PL2 (`0x0514..0x0517`), hybrid-power step-down (`B1:8030`), battery discharge hysteresis (`MCUR`), charger PROCHOT/overcurrent (`0x3C`/`0x37`), and fan curves (`B1:8190`) across 13 read sites, so it is a compile-time SKU flag and must never be toggled. See [ec-xram-0x054e-research.md](ec-xram-0x054e-research.md) for the complete disassembly and register analysis.
  - **CoolBoost (`APGeAction` function `7`):** Query `GetFunction(0x0007)` first; only treat function `7` as CoolBoost when byte 2 == `1` (`KindCoolBoost`) and not on known stub/operating-mode models (`PHN16S-71` returns `0x060000`, `KindOperatingMode`).
  - **Native Fan Tables:** Upstream confirms `GetGamingFanTable` / `SetGamingFanTable` selects discrete preset indices on select NitroSense 3.01 models (`AN515-46/47/58`, `AN517-42/43/55`), not a writable custom RPM curve array (`PHN16S-71` returns `gmOutput = 1`).
- **Validation:** `FactoryFanReferenceTests`, `FanReferenceResolverTests`, `FanBoostEditorTests`, `FanCurveFollowerTests`, `FanCurveStorageTests`, `FanDefaultRequestTests`, `FanMaxRpmTests`, `FanModeRuntimeTests`, and live read-only WMI probe on `PHN16S-71` BIOS `V1.28` / EC `1.08`.

### Hardware Diagnostics

The diagnostic GPU range uses the existing NVML path with the documented [power-limit constraint query](https://docs.nvidia.com/deploy/nvml-api/620/api/group__nvmlDeviceQueries.html) only when the dGPU is already awake. The UI uses [read-only WPF text boxes](https://learn.microsoft.com/en-us/dotnet/desktop/wpf/controls/how-to-make-a-textbox-control-read-only) for selectable values. Mock probes cover unavailable/asleep states and the source labels, and an isolated WPF fixture covers the power-limit tables.
