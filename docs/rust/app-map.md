# PreySense Rust App Map

Quick navigation index for `preysense-rs` (generated from disk via parallel read-only Cursor Auto research passes).

---

# `preysense-app` Source Map

Root: `D:\Development\PreySense\preysense-rs\crates\preysense-app` (110 `.rs` files total: `build.rs`, 40 top-level `src/*.rs`, 1 `src/app_host/*.rs`, 32 `src/services/*.rs`, 12 `src/views/*.rs`, 24 `src/views_hw/*.rs`).

---

## 1. Entry Points, Orchestration & Top-Level Modules

### Entry Points & Core Orchestration

| File | Lines | Purpose |
|---|---:|---|
| [build.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/build.rs) | 122 | Locates Windows SDK `rc.exe` and embeds `appicon.ico` / `predator_neo_logo.svg` assets into `OUT_DIR` and Win32 resources. |
| [src/main.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/main.rs) | 224 | Binary entry point; declares all top-level modules, parses CLI flags (`--minimized`, `--open`, `--simulate`, `--tune`, agent tools), and invokes `app_host::run_native_app_with_options`. |
| [src/cli.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/cli.rs) | 446 | Startup switch parsing (`StartupAction`), `--tune` (`TuningCommand`), `--config`/`--log-dir` overrides, and single-instance mutex/event names. |
| [src/app_host.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs) | 10548 | Native Win32 composition root (`AppRuntimeCore`, `HardwareBackendSlot`, `run_native_app_with_options`) uniting config, lazy hardware/simulator backends, tray, hotkeys, telemetry, lighting, overlay, and all 23 windows. |
| [src/app_host/game_session_tuning.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host/game_session_tuning.rs) | 238 | `AppRuntimeCore` submodule applying, editing, transitioning, and restoring per-game tuning overrides without mutating the base mode. |
| [src/app_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_state.rs) | 464 | Unified UI state store (`AppState`, `DirtySections`) bridging view-state models to `preysense-contracts` commands/events. |
| [src/tray_host.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/tray_host.rs) | 2081 | Zero-graphics `HWND_MESSAGE` tray host (`TrayHost`, `SingleInstanceGuard`, `GlobalHotkeyRegistry`), optional LL keyboard hook, and session/power/HID event pump. |
| [src/tray_model.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/tray_model.rs) | 87 | Tray icon contract constants (exact 2 menu items: **PreySense** and **Quit**; click always shows/activates Dashboard). |
| [src/window_host_manager.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/window_host_manager.rs) | 741 | Single-owner lazy slot manager (`WindowHostManager`) for all 23 native windows (10 `NativeViewWindow` + 13 `HwViewWindow`), releasing GPU surfaces on hide and dropping slots on close. |
| [src/window_coordinator.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/window_coordinator.rs) | 306 | Enforces `DESIGN.md` window lifecycle rules: â‰¤1 primary feature subwindow alongside Dashboard, Group A/B mutual exclusion, and paired hide/restore. |
| [src/window_specs.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/window_specs.rs) | 459 | Canonical `WindowSurfaceId` (23 variants), `WindowGroup`, `SizePolicy`, and `ALL_WINDOW_SURFACES` geometry/taskbar/AutomationId specs. |
| [src/visibility.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/visibility.rs) | 240 | Flyout visibility session (`WindowVisibilitySession`), `FlyoutGroupCoordinator`, and nestable auto-hide suppression. |
| [src/automation_ids.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/automation_ids.rs) | 99 | Canonical UI Automation IDs aligned with `tools/ui/UiAutomation.ps1` and XAML oracle. |

### View-State, Policy & Utility Top-Level Modules

| File | Purpose |
|---|---|
| [src/battery_view_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/battery_view_state.rs) | `BatteryWindow` model, `0.0 W` / `â€”` formatting, and `uFunctionList & 0x02` + AC calibration gating. |
| [src/controller_input.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/controller_input.rs) | Demand-driven XInput edge detector and priming-frame state machine for `QuickGaming`. |
| [src/crash_report.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/crash_report.rs) | Formats startup/unhandled crash reports bypassing logger rate limits. |
| [src/dashboard_view_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/dashboard_view_state.rs) | Dashboard presentation model, canonical 5-tile GPU order, and `DASHBOARD_NAV_GRID`. |
| [src/diagnostic_sanitizer.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/diagnostic_sanitizer.rs) | Redacts PII, personal paths, credentials, API keys, serials, and machine IDs from diagnostic output. |
| [src/diagnostics_view_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/diagnostics_view_state.rs) | Collapsible expander state for the 7 `DiagnosticsWindow` sections. |
| [src/dwm_bounds.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/dwm_bounds.rs) | Multi-monitor DPI-aware window placement and work-area clamping math. |
| [src/fan_editor_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/fan_editor_state.rs) | Software & Firmware fan-graph math (0â€“100 Â°C axis, 0 RPM support, Stage 0 lead-in, Stages 1â€“10/11 rules). |
| [src/formatting.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/formatting.rs) | Locale-aware temperature, RPM, watt (`0.0 W`), and em-dash (`â€”`) presentation formatters. |
| [src/game_config_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/game_config_state.rs) | `GameConfigDraft` dirty tracking, launch/working-dir resolution, and deduplicated extra executables. |
| [src/game_library_view_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/game_library_view_state.rs) | Game sort orders and whole-row 2:3 portrait grid viewport math (5Ã—3 Games, 3Ã—2 QuickGaming). |
| [src/game_session_guard.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/game_session_guard.rs) | Exclusive single-game watcher state machine (`GameWatcherState`, launcherâ†’child PID handoff). |
| [src/game_tuning.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/game_tuning.rs) | Per-game `Overrides`, `GameTuning`, and `GameEdit` structs (missing override follows selected mode). |
| [src/hotkey_capture.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/hotkey_capture.rs) | Shortcut validation, formatting, conflict detection, and Predator chord swap-on-reassign. |
| [src/hotkey_codes.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/hotkey_codes.rs) | Scan-code/HID/ACPI hotkey tables, cross-transport deduplication (`HotkeyCoordinator`), and Predator chord state. |
| [src/lighting_device_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/lighting_device_state.rs) | Contextual control visibility and secondary-device mode lists (Keyboard, TurboKey, CoverLogo, LightBar). |
| [src/lighting_editor_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/lighting_editor_state.rs) | Unified Lighting window tab state and animation frame timeline with undo/redo. |
| [src/manual_mode_scheduler.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/manual_mode_scheduler.rs) | Coalesced manual mode switch scheduler enforcing the 2000 ms Acer operating-mode settle window. |
| [src/markdown_notes.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/markdown_notes.rs) | Safe untrusted release-note Markdown parser producing native UI blocks (HTTPS links only). |
| [src/mode_toast_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/mode_toast_state.rs) | Non-activating transient `ModeToast` visibility/expiry state machine. |
| [src/navigation_focus.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/navigation_focus.rs) | Input-modality focus tracker (focus rings only for keyboard/controller navigation, never pointer clicks). |
| [src/overlay_settings_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/overlay_settings_state.rs) | Overlay appearance rules (`Minimal` opacity preservation, unknown theme fallback, 220 DIP dropdown min width). |
| [src/personalization_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/personalization_state.rs) | Custom 7-slot palette validation enforcing WCAG AA 4.5:1 contrast. |
| [src/slider_debounce.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/slider_debounce.rs) | 150 ms `SliderDebounceState` and 100 ms cross-source Fn brightness duplicate filter. |
| [src/startup_task.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/startup_task.rs) | Windows Task Scheduler XML builder and `PreySense.exe` allowlist validator. |
| [src/theme_choices.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/theme_choices.rs) | Canonical ordering for 14 built-in + Custom application themes and 12 overlay themes. |
| [src/throttle_reasons.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/throttle_reasons.rs) | Compact CPU MSR `0x1B1` and NVML GPU throttle-reason labels (collapses unknown flags). |
| [src/tuning_view_state.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/tuning_view_state.rs) | Independent 5â€“250 W PL1/PL2 slider rules and PROCHOT thermal-limit editor state machine. |
| [src/update_policy.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/update_policy.rs) | Trusted GitHub HTTPS validation, semver comparison, retry scheduling, and release JSON parsing. |

---

## 2. `src/services/` â€” Platform Adapters, Discovery & Caching

Files owning **discovery or caching** are marked with **[Discovery/Cache]** and list what they discover/cache.

| Module | Discovery / Cache Ownership | Purpose |
|---|---|---|
| [mod.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/mod.rs) | â€” | Re-exports all 31 service modules. |
| [acer_model.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/acer_model.rs) | **[Discovery/Cache]** Process-wide `OnceLock<CachedSmbiosSnapshot>` (`cached_identity()`, `cached_ram_speed_mhz()`) | Read-only SMBIOS `RSMB` + BIOS registry system identity and model-family matching (zero PII/serials). |
| [lighting_host.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/lighting_host.rs) | **[Discovery/Cache]** Dedicated worker caches `discovered: Option<Vec<LightingDeviceInfo>>`, `discovered_revision`, per-device brightness (`cached_brightness`), `cached_backlight_status()`, and lazy `OnceLock<AcerEcHidBacklight>` | Demand-driven lighting worker (`LightingHost::request_discovery`, `submit`, continuous effects, software idle dim, OEM WMI/HID gates). |
| [factory_limits.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/factory_limits.rs) | **[Discovery/Cache]** Reads saved calibration (`from_config`) or live ACPI ERM4 (`read_erm4`) | Resolves factory per-mode CPU PL1/PL2/Tau limits for Diagnostics without ever inferring from active tuning. |
| [battery_platform.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/battery_platform.rs) | **[Discovery/Cache]** `WmiBatteryTransport` discovers & caches `root\WMI:BatteryControl` `cached_object_path` (invalidated on error) and caches unsupported-class failure | Concrete `preysense_core::battery` adapters (`ConfigBatteryStore`, `SystemBatterySleepGuard`, `Win32BatteryTelemetrySource`, `WmiBatteryTransport`). |
| [built_in_keyboard_watcher.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/built_in_keyboard_watcher.rs) | **[Discovery/Cache]** `device_built_in_cache: HashMap<isize, bool>` with generation invalidation on device change/wake | Raw Input (`WM_INPUT`) + PnP `CM_*` built-in vs. external keyboard isolation and wake recovery. |
| [config_sync.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/config_sync.rs) | **[Cache/Store Owner]** Owns `ConfigSession` (`ConfigurationStore` in-memory snapshot + coalesced atomic disk writes; persists `discovery_hints`) | Bridges `SchemaVersion = 5` `PreySenseConfigV5` (`preysense.json`) to `AppState` while separating runtime telemetry. |
| [display_platform.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/display_platform.rs) | **[Discovery]** Live CCD/GDI/EDID enumeration (stateless; no internal cache) | `Win32DisplayOsAdapter` (`QueryDisplayConfig`, `EnumDisplaySettingsExW`, `ChangeDisplaySettingsExW`, EDID registry read) and `read_active_display_summary`. |
| [boot_logo.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/boot_logo.rs) | **[Discovery]** Probes SMBIOS Type 172 (`0x0D == 1`) & GPT ESP `\EFI\OEM` volume | Validates custom `AcerLogo.{gif,jpg}` and executes atomic apply/restore with SHA-256 readback and rollback. |
| [fan_window_telemetry.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/fan_window_telemetry.rs) | **[Cache]** Holds demand-gated latest fan-window snapshot (cleared immediately on hide) | Throttled, zero-polling telemetry adapter asserting `TelemetryDemand::FAN_WINDOW` only while visible. |
| [window_surface_diagnostics.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/window_surface_diagnostics.rs) | **[Cache]** `OnceLock<bool>` for `PREYSENSE_WINDOW_DIAG=1` | Opt-in sanitized DPI/backdrop/surface diagnostic snapshot formatter. |
| [window_system_shadow.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/window_system_shadow.rs) | **[Cache]** Caches original DIP size limits per window across work-area clamping | DWM drop shadow, rounded corners, Glass/solid backdrop, and monitor work-area clamping helper. |
| [agent_tools.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/agent_tools.rs) | â€” | CLI-only `--selftest`, redacted `--dump-state`, `--dump-ui-tree`, `--render-bmp`, and case-insensitive `WindowSurfaceId` parsing. |
| [app_logger.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/app_logger.rs) | â€” | Wraps `BoundedFileLogger` (`preysense.log`, 20 MB cap) and installs unwind-preserving panic hook. |
| [artwork_http.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/artwork_http.rs) | â€” | `ArtworkProvider` over WinHTTP for Steam/SteamGridDB JSON & cover images (zero redirects with Bearer token). |
| [cli_runner.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/cli_runner.rs) | â€” | Converts validated `--tune` `TuningCommand` into typed `CommandEnvelope`s for `HardwareRuntime` or `HardwareSimulator`. |
| [game_launch_watcher.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/game_launch_watcher.rs) | â€” | Event-driven `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` watcher driving `GameWatcherState` (unhooks while session active). |
| [game_metadata_win32.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/game_metadata_win32.rs) | â€” | Native `version.dll` `FileVersionInfo` reader (`ProductName`, `FileDescription`, `CompanyName`) for game discovery. |
| [game_platform.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/game_platform.rs) | â€” | `Win32GogRegistryReader` and `Win32GameProcessLauncher` (`ShellExecuteW` + de-elevation check). |
| [hid_arrival_watcher.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/hid_arrival_watcher.rs) | â€” | Dedicated `HWND_MESSAGE` `WM_DEVICECHANGE` watcher wrapping `HidArrivalHub`. |
| [hid_mode_key_loop.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/hid_mode_key_loop.rs) | â€” | Single event-driven HID reader pump for Acer EC, Chicony, and Nitro special-key collections. |
| [hotkey_host.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/hotkey_host.rs) | â€” | Reconciles standard global shortcuts on a window's owning thread with rollback on conflict. |
| [http_client.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/http_client.rs) | â€” | Native WinHTTP HTTPS-only client (`UpdateTransport` + bounded downloads + host-allowlist redirects + SHA-256). |
| [keyboard_activity.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/keyboard_activity.rs) | â€” | `GetLastInputInfo`/`GetTickCount64` idle tracking and scan-code transition deduplication. |
| [latest_background_worker.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/latest_background_worker.rs) | â€” | Latest-value coalescing background worker with zero idle threads, `catch_unwind`, and cooperative cancellation. |
| [overlay_bridge.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/overlay_bridge.rs) | â€” | Lazy bridge between `HardwareOverlayManager` (independent D2D + ETW FPS), `ConfigurationStore`, and `AppState`. |
| [popup_glass_backdrop.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/popup_glass_backdrop.rs) | â€” | Thread-local Desktop Acrylic tracker for transient popup HWNDs. |
| [shortcut_win32.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/shortcut_win32.rs) | â€” | COM `IShellLinkW`/`IPersistFile` `.lnk` shortcut resolver for game discovery. |
| [simulator.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/simulator.rs) | â€” | Deterministic hardware simulator (`--simulate=<scenario>`) covering PHN16S-71, PH16-73, D3 GPU, on-battery, missing driver, and failed EC writes. |
| [startup_service.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/startup_service.rs) | â€” | Executes `schtasks.exe` (`CREATE_NO_WINDOW`) to register/query/delete the `\PreySense` logon task. |
| [turbo_key_watcher.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/turbo_key_watcher.rs) | â€” | Demand-driven ACPI/WMI + HID Mode/Turbo key and battery-calibration event watcher with edge detection. |
| [xbox_package_lookup.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/xbox_package_lookup.rs) | â€” | Registry reader mapping installed `AppModel\Repository\Packages` for Xbox/Microsoft Store game discovery. |

---

## 3. `src/views/` & `src/views_hw/` â€” All 23 Window Surfaces

### Group 1 (`views/` â€” hosted via `NativeViewWindow`, emits `ViewAction`)

| `WindowSurfaceId` | User-Facing Name / Role | File(s) | Key View Struct | Lines | Notes |
|---|---|---|---:|---:|---|
| `Dashboard` | Dashboard (tray flyout) | [views/dashboard.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/dashboard.rs) | `DashboardView` | 1982 | `GroupA`, 500 DIP; modes, GPU tiles, display refresh, battery pill, nav grid. |
| `Battery` | Battery & Health | [views/battery_window.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/battery_window.rs) | `BatteryWindowView` | 1314 | `GroupA` primary, 450 DIP; read-only health/meter + AC-gated calibration. |
| `Settings` | Settings | [views/settings.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/settings.rs) | `SettingsWindowView` | 1325 | `GroupA` primary, 480 DIP; startup, language, charge limit, LCD overdrive, subwindow links. |
| `Personalization` | Personalization | [views/personalization.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/personalization.rs) | `PersonalizationView` | 2664 | `ChildDialog`, 460 DIP; themes, Glass backdrop/accent, inline `CustomThemeView`, boot logo. |
| `CustomTheme` | Custom Theme Editor | [views/custom_theme.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/custom_theme.rs) | `CustomThemeView` | 947 | `ChildDialog`, 460 DIP; standalone or embedded 7-slot palette editor. |
| `Hotkeys` | Hotkeys | [views/hotkeys.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/hotkeys.rs) | `HotkeysView` | 1130 | `ChildDialog`, 510 DIP; 9 rows, Predator chord swap, Mode Key behavior. |
| `Diagnostics` | Hardware Diagnostics | [views/diagnostics_window.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/diagnostics_window.rs) | `DiagnosticsWindowView` | 2603 | `ChildDialog`, 620 DIP; 7 collapsible sections, 3-state capability badges, report export. |
| `Update` | Software Update | [views/update_window.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/update_window.rs) | `UpdateWindowView` | 1065 | `ChildDialog`, 480 DIP; release notes (`markdown_notes`), download/install progress. |
| `CustomModalDialog` | Confirmation / Alert Modal | [views/custom_modal.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/custom_modal.rs) | `CustomModalView` | 680 | `ChildDialog`, 420 DIP (`380â€“560`), `ShowInTaskbar=false`. |
| `ModeToast` | Mode Toast | [views/mode_toast.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/mode_toast.rs) | `ModeToastView` | 1064 | `Toast`, 190 DIP (`160â€“220Ã—40`), non-activating layered host (`ModeToastLayeredHost`). |

*Group 1 shared files:* [views/mod.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/mod.rs) (145 lines), [views/common.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views/common.rs) (2368 lines â€” `NativeView`, `NativeViewWindow`, `ViewAction`, `ViewContext`, `ViewFrame`).

### Group 2 (`views_hw/` â€” hosted via `HwViewWindow`, emits `HwViewAction`)

| `WindowSurfaceId` | User-Facing Name / Role | File(s) | Key View Struct | Lines | Submodules / Notes |
|---|---|---|---:|---:|---|
| `ModeSettings` | Tuning & Fans (merged workspace) | [views_hw/tuning_workspace.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/tuning_workspace.rs) + [views_hw/mode_settings.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/mode_settings.rs) + [views_hw/fan_curve.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/fan_curve.rs) | `TuningWorkspace` (composes `ModeSettingsView` + `FanCurveView`) | 999 / 3569 / 3522 | `GroupA` primary, 1090 DIP (`min 720`); submodules: [mode_settings/game.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/mode_settings/game.rs) (271 lines), [fan_curve/firmware.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/fan_curve/firmware.rs) (288 lines). |
| `FanCurve` | Fans (aliased into `ModeSettings`) | [views_hw/fan_curve.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/fan_curve.rs) | `FanCurveView` (routed to `TuningWorkspace` at runtime) | 3522 | `open_window`, `hide_surface`, and `close_surface` remap `FanCurve â†’ ModeSettings`. Submodule: `fan_curve/firmware.rs` (288 lines). |
| `TuningSettings` | Tuning Settings (AC adapter limit) | [views_hw/tuning_settings.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/tuning_settings.rs) | `TuningSettingsView` | 482 | `ChildDialog`, 460 DIP; AC adapter wattage limit dialog. |
| `FanSettings` | Fan Settings | [views_hw/fan_settings.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/fan_settings.rs) | `FanSettingsView` | 318 | `ChildDialog`, 460 DIP; standalone fan settings dialog. |
| `NativeEcStageEditor` | Advanced Stage Editor | [views_hw/native_ec_stage_editor.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/native_ec_stage_editor.rs) | `NativeEcStageEditorView` | 1678 | `ChildDialog`, 680 DIP; Stage 0/1â€“10/11 native EC table editor (Stage 11 ceilings gated to qualified PHN16S-71 EC 1.08). |
| `Keyboard` | Lighting Studio | [views_hw/keyboard.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/keyboard.rs) | `KeyboardLightingView` | 8985 | `GroupA` primary, 940 DIP; uses `effect_thumbnail.rs` (609), `light_bar_artwork.rs` (1292), `secondary_device_preview.rs` (2172). |
| `LightingSettings` | Lighting Settings | [views_hw/lighting_settings.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/lighting_settings.rs) | `LightingSettingsView` | 1052 | `ChildDialog`, 500 DIP; power-mode colors & backlight idle timeout. |
| `Games` | Games Library | [views_hw/games.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/games.rs) | `GamesLibraryView` | 2319 | `GroupA` primary, 920 DIP; 5-col virtualized 2:3 portrait grid using `artwork_cache.rs` (459). |
| `GameConfig` | Game Configuration | [views_hw/game_config.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/game_config.rs) | `GameConfigView` | 1790 | `ChildDialog`, 600 DIP; General & Performance tabs per game profile. |
| `GameDiscovery` | Game Discovery | [views_hw/game_discovery.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/game_discovery.rs) | `GameDiscoveryView` | 915 | `ChildDialog`, 620 DIP (`480â€“620 Ã— max 560`); multi-store & folder import dialog. |
| `QuickGaming` | Game Launcher / Game Tuning | [views_hw/quick_gaming.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/quick_gaming.rs) | `QuickGamingView` | 1073 | `GroupB`, 576 DIP; dual mode (`Launcher` 3-col grid + `controller_poll.rs` (212); `Tuning` embeds `ModeSettingsView::for_game` from `mode_settings/game.rs`). |
| `Metrics` | Overlay (HUD Controller & Live Power) | [views_hw/metrics.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/metrics.rs) | `MetricsView` | 739 | `GroupA` primary, 520 DIP (`min 460`); independent `DashboardRenderer`, distinct from `OverlaySettings`. |
| `OverlaySettings` | Overlay Settings (Studio + Classic Grid) | [views_hw/overlay_settings.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/overlay_settings.rs) | `OverlaySettingsView` | 4220 | `ChildDialog`, 520 DIP (`min 460`); 12 Studio layouts Ã— 8 palettes + Classic 8-slot grid. |

*Group 2 shared/helper files:* [views_hw/mod.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/mod.rs) (432), [views_hw/common.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/common.rs) (900 â€” `HwViewAction`, `HwViewContext`, `HwViewSurface`), [views_hw/host.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/host.rs) (1550 â€” `HwViewWindow`), [views_hw/artwork_cache.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/artwork_cache.rs) (459), [views_hw/controller_poll.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/controller_poll.rs) (212), [views_hw/effect_thumbnail.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/effect_thumbnail.rs) (609), [views_hw/light_bar_artwork.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/light_bar_artwork.rs) (1292), [views_hw/secondary_device_preview.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/views_hw/secondary_device_preview.rs) (2172).

---

## 4. High-Traffic Cross-Cutting Anchors in `app_host.rs`

*(Verified against current disk snapshot of [src/app_host.rs](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs) â€” 10,548 lines; line numbers shift slightly when other edits land.)*

| Symbol / Anchor | Location | Role |
|---|---|---|
| `compute_epo_ui_state` | [app_host.rs:416](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:416) | Maps `IntelEpoOverrideStatus` + driver/service health into localized `EpoUiState` banner/toggle flags for Tuning UI. |
| `HardwareBackendSlot::ensure_production_identity` | [app_host.rs:1445](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:1445) | Lazy one-time SMBIOS identity load into `HardwareRuntime` on first live hardware/diagnostics demand. |
| `struct AppRuntimeCore` | [app_host.rs:1562](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:1562) | Central runtime owner holding `store`, `state`, `backend`, `windows`, `lighting_host`, `overlay`, `game_session`, and cached battery/GPU/diagnostics snapshots. |
| `ensure_lighting_host` | [app_host.rs:2049](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:2049) | Lazily spawns `LightingHost` on first lighting/diagnostics/hotkey demand. |
| `resolve_factory_limits` | [app_host.rs:2471](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:2471) | Wraps `services::factory_limits` (`from_config` / `read_erm4`) for Diagnostics without inferring from active tuning. |
| `build_diagnostics_report` | [app_host.rs:2534](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:2534) | Assembles full `HardwareDiagnosticsReport` (factory limits, lighting/backlight status, capabilities, battery/GPU/fan telemetry). |
| `sync_lighting_devices_to_view` | [app_host.rs:3266](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:3266) | Hydrates `KeyboardLightingView` tabs/zones from `discovered_devices()` or cached `cfg.discovery_hints` and updates hints. |
| `poll_background_tasks` / `poll_demanded_telemetry_tick` | [app_host.rs:3818](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:3818) / [app_host.rs:3731](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:3731) | Drains async discovery/update/diagnostics completions and demand-gated telemetry ticks. |
| `dispatch_envelope` | [app_host.rs:4165](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:4165) | Dispatches `CommandEnvelope` to `HardwareRuntime` or `HardwareSimulator` and reconciles resulting `HardwareEvent`s. |
| `open_window` | [app_host.rs:4369](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:4369) | Opens any of the 23 lazy windows (`FanCurve â†’ ModeSettings` at `:4370`, `ModeSettings` pre-sync at `:4411`, `Keyboard` discovery trigger at `:4513`, fan demand sync at `:4528`). |
| `sync_open_window_snapshots` | [app_host.rs:4686](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:4686) | Pushes fresh config/telemetry/hardware state into each open surface (`Dashboard` `:4689`, `Diagnostics` `:4873`, `ModeSettings` `:4952`). |
| **Action Dispatch Handlers** | | |
| â€” `handle_tray_event` | [app_host.rs:5534](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:5534) | Routes tray clicks, global hotkeys, Predator chords, HID arrivals (`:5629`), and Fn brightness deltas. |
| â€” `handle_view_action` | [app_host.rs:5696](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:5696) | Routes all Group-1 `ViewAction` events (Dashboard, Settings, Personalization, Hotkeys, Battery, Diagnostics, Update). |
| â€” `handle_hw_view_action` | [app_host.rs:6547](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:6547) | Routes all Group-2 `HwViewAction` events (TuningWorkspace, Fans, Lighting, Games, QuickGaming, Metrics, OverlaySettings). |
| â€” `handle_power_event` | [app_host.rs:8570](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:8570) | Handles AC/battery transitions, sleep/resume invalidation, and auto power-mode/refresh-rate policies. |
| â€” `edit_game_tuning` / `apply_game_profile_settings` / `restore_active_game_session` | [game_session_tuning.rs:21](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host/game_session_tuning.rs:21) / [:77](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host/game_session_tuning.rs:77) / [:223](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host/game_session_tuning.rs:223) | Managed game-session tuning apply, live QuickGaming edits, and baseline restoration. |
| **`WindowSurfaceId::Diagnostics` sites** | [app_host.rs:2126](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:2126) (HWND lookup), [:3925](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:3925) (bg poll refresh), [:4873](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:4873) (`sync_open_window_snapshots`), [:5945](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:5945) / [:6265](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:6265) / [:6466](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:6466) (`handle_view_action` refreshes) | Ensures production identity, checks stalled transport lanes, triggers passive lighting discovery if empty, and pushes `DiagnosticsSnapshot`. |
| **`WindowSurfaceId::ModeSettings` sites** | [app_host.rs:2129](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:2129) (HWND lookup), [:3991â€“4061](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:3991) (EPO sync), [:4370](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:4370) / [:4411](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:4411) (`open_window`), [:4952](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:4952) (`sync_open_window_snapshots`), [:6567](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:6567) / [:6634](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:6634) / [:6814](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:6814) / [:6952](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:6952) (`handle_hw_view_action`) | Hosts merged `TuningWorkspace` (Tuning + Fans) and synchronizes fan-window telemetry demand alongside `FanCurve` / `NativeEcStageEditor`. |
| **`LightingHost::request_discovery` call sites** | Definition: [lighting_host.rs:1410](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/services/lighting_host.rs:1410). Callers in `app_host.rs`: [:4513](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:4513) (`open_window` for `Keyboard`), [:4916](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:4916) (`sync_open_window_snapshots` for `Diagnostics` when `discovered_devices().is_none()`), [:5629](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:5629) (`handle_tray_event` HID arrival while `Keyboard` is visible). | All 3 non-test production callers are demand-gated and skipped under `--simulate`. |
| `run_native_app_with_options` | [app_host.rs:8921](D:/Development/PreySense/preysense-rs/crates/preysense-app/src/app_host.rs:8921) | Process message-loop entry: DPI awareness, `SingleInstanceGuard`, `AppRuntimeCore::open`, panic hook, tray startup, Win32 event loop. |

---

## Workspace crates (except `preysense-app`)

Workspace: `D:\Development\PreySense\preysense-rs`. `preysense-app` is the only binary; the crates below are libraries. `preysense-ui` uses `preysense-i18n` only as a **dev-dependency**.

```
defs
  â† contracts
      â† platform
          â† driver, gpu, ui
          â† config
              â† lighting, overlay
                  â† core  (also â† driver, gpu, lighting)
i18n  (standalone; consumed by app)
```

| Crate | Purpose | Key exports | Depends on |
|---|---|---|---|
| `preysense-defs` | Build-time hardware constants, app/schema versions, embedded driver + USB layouts | `APP_VERSION`, `CONFIG_SCHEMA_VERSION` (`5`), `LEGACY_CONFIG_SCHEMA_VERSION` (`4`), `USER_POWER_LIMIT_*`, generated `pci`/`ec`/`registers`/`wmi`/`smbios_and_lighting`/`assets` | *(none)* |
| `preysense-contracts` | Domain types, 3-state capabilities, command/event protocol, telemetry snapshots, traits | `RuntimeCapabilityState`, `HardwareCommand`, `TelemetrySnapshot`, `ResolvedHardwarePolicy`, `HardwareBackend`, `TransportHealthTracker` | defs |
| `preysense-platform` | Win32/COM/WMI/HID/power/SHA-256 wrappers; shared `windows` features | `WmiSession`, `NativeWmiClient`, `HidDevice`, `HardwareOperationGate`, `ComGuard`, `try_lock_unpoisoned` | defs, contracts |
| `preysense-config` | Sparse `preysense.json` schema v5, v4 import/rollback, DPAPI, themes, bounded log | `ConfigurationStore`, `PreySenseConfigV5`, `validate_v5_document`, `BoundedFileLogger`, `CredentialCache` | defs, contracts, platform |
| `preysense-i18n` | Compile-time 7-locale RESX tables | `Locale`, `StringKey`, `get`/`get_str`/`format_key`, `SUPPORTED_LOCALES` | *(none)* |
| `preysense-driver` | Signed driver ABI, SCM, MSR/PROCHOT, MCHBAR, ERAM/ERM4/EUBC, PECI, Intel EPO | `DriverBackend`, `CpuPowerLimitController`, `DriverFactoryCalibration`, `AcerErm4Table`, `IntelEpoOverrideService` | defs, contracts, platform |
| `preysense-gpu` | NVIDIA NVML/NVAPI/NVPCF/RawRM, D3 gating, DDS mux | `GpuPowerCap`, `PowerGate`, `NvmlManager`, `NativeGpuPowerLimits`, `NvidiaDdsService` | defs, contracts, platform |
| `preysense-core` | Runtime orchestration, fans, CPU/battery/display, games, telemetry, diagnostics, updater | `HardwareRuntime`, `ProductionHardwareBackend`, `FanControlCoordinator`, `GameArtworkService`, `BatteryService` | defs, contracts, platform, config, driver, gpu, lighting |
| `preysense-lighting` | 128-cell lighting engine, effects, audio, screen mirror, device transports | `UnifiedLightingEngine`, `OemLightingController`, `EffectRegistry`, `WindowsKeyHook` | defs, contracts, platform, config |
| `preysense-overlay` | Click-through HUD, ETW FPS, themes, Studio presets | `HardwareOverlayManager`, `EtwFpsMonitor`, `OverlayTelemetrySnapshot`, `StudioOverlayRenderer` | defs, contracts, platform, config |
| `preysense-ui` | Retained Win32 + Direct2D/DirectWrite toolkit | `ThemeTokens`, `MotionEngine`, `DropdownPopup`, `RectangularSwitch`, `WindowHost`, `DashboardRenderer` | defs, contracts, platform |

---

## Key modules (larger crates)

### `preysense-core` â€” `src/lib.rs`

| Module | Path | Purpose | High-signal symbols |
|---|---|---|---|
| `hardware_runtime` | `src/hardware_runtime.rs` | Lazy production wiring of driver/GPU/lighting behind coordinator | `HardwareRuntime`, `HardwareRuntimeFactory`, `ProductionHardwareBackend`, `open_production_runtime_lazy`, `verify_erm4_predator_signature`, `build_gpu_power_cap` |
| `orchestrator` | `src/orchestrator.rs` | Serialized command/transaction queue | `HardwareCoordinator`, `CoordinatorHandle`, `execute_transaction` |
| `policy` | `src/policy.rs` | Authoritative profile resolver | `ProfileResolver`, `FactoryBaselinePolicy`, `PolicyResolutionInput` |
| `production_adapters` | `src/production_adapters.rs` | Lazy OS adapters (NVPCF, fans, WMI boost) | `build_production_gpu_power_cap_factory`, `WindowsNvpcfRuntimeTransport`, `build_production_fan_adapter` |
| `cpu` | `src/cpu.rs` + `cpu/` | PL/Tau/boost, ACTP adapter limits, mode cycling | `WindowsProcessorPolicy`, `CpuPowerLimitController` (driver), `AdapterPowerLimitService`, `HotkeyCoordinator` |
| `cpu::windows_policy` | `src/cpu/windows_policy.rs` | PowrProf processor policy + EPO conflict | `validate_cpu_power_limits`, `TAU_INFINITE_SECONDS` (`449`), `WindowsProcessorPolicy` |
| `cpu::windows_policy_powrprof` | `src/cpu/windows_policy_powrprof.rs` | Live PowrProf + Intel EPO probe | `PowrProfSchemeStore` |
| `cpu::adapter_power_limit` | `src/cpu/adapter_power_limit.rs` | Barrel/USB-C ACTP presets | `AdapterPowerLimitService`, `ACTP_PHYSICAL_ADDRESS`, `recover_zpc_actp` |
| `fans` | `src/fans.rs` + `fans/` | Unified fan orchestration + thin adapters | `FanControlCoordinator`, `FanCurveFollower`, `NativeEcFanTableController`, `FanHardwareProfileRegistry` |
| `fans::types` | `src/fans/types.rs` | Stage/firmware table types | `NativeEcStageConfig`, `NativeStageRole` (`LeadIn`/`Normal`/`Terminal`), `FactoryFanStage` |
| `fans::controllers` | `src/fans/controllers.rs` | Native table compile + Stage 11 ceilings | `NativeEcFanTableController`, `TERMINAL_RPM_CEILING_OFFSET`, `NativeEcSimulator` |
| `battery` | `src/battery.rs` | Charge limit + calibration | `BatteryService`, `evaluate_calibration_capability` |
| `display` | `src/display.rs` | CCD/EDID routing, refresh writes | `DisplayManager`, `DisplayRouteBinding` |
| `games` | `src/games/mod.rs` + `games/` | Store import, scan, artwork, session restore | `GameStoreDiscovery`, `GameArtworkService`, `GameProfileMatcher`, `GameSessionCoordinator`, `GlobalTuningSnapshot` |
| `telemetry` | `src/telemetry.rs` | Demand-driven CPU/RAM sampling | `TelemetryMetrics`, `TelemetryDemandTracker`, `CpuUsageMonitor` |
| `telemetry::cpu_details` | `src/telemetry/cpu_details.rs` | Observed PL1/PL2 + per-core clocks (`pub(crate)`) | uses `CpuPowerLimitController`, `CpuTelemetryReader` |
| `diagnostics` | `src/diagnostics/mod.rs` | Capability report + exporters | `collect_diagnostics`, `HardwareDiagnosticsReport`, `evaluate_gpu_power_limit` |
| `scheduler` | `src/scheduler.rs` | Single demand-driven wakeup loop | `DemandScheduler` |
| `updater` | `src/updater/mod.rs` | GitHub release check/download | `UpdateCoordinator` |
| `mock` | `src/mock.rs` | Deterministic hardware backend | `MockHardwareBackend`, `MockFault` |

### `preysense-driver`

| Module | Path | Purpose | High-signal symbols |
|---|---|---|---|
| `driver_abi` | `src/driver_abi.rs` | IOCTL ABI + driver handle | `DriverBackend`, `IOCTL_MSR_READ`/`WRITE`, `IOCTL_PHYS_READ`/`WRITE` |
| `scm` | `src/scm.rs` | Service ownership / extract `.sys` | `PreySenseDriverService`, `EmbeddedDriverExtractor`, `DEFAULT_DRIVER_FILE_NAME` |
| `msr` | `src/msr.rs` | CPU MSR telemetry, RAPL/MMIO limits, Tau, PROCHOT, factory capture | `CpuPowerLimitController`, `TAU_SLIDER_STEPS`, `INFINITE_TAU_SLIDER_VALUE`, `CpuProchotReadback`, `DriverFactoryCalibration`, `CpuAdvancedTuning` |
| `eram` | `src/eram.rs` | ERAM/ERM4/EUBC, ACTP, IT5570 XRAM | `AcerErm4Table`, `AcerEramRegion`, `ERM4_PHN16S_71_BASE` (`0xFE80_0400`), `try_decode_eram_power_watts`, `MAX_PLAUSIBLE_ERAM_POWER_WATTS` |
| `mchbar` | `src/mchbar.rs` | Intel host-bridge MCHBAR layouts | `try_get_layout`, `try_decode_base`, `is_supported_host_bridge` |
| `peci` | `src/peci.rs` | PECI mailbox constants/decoders | `PLATFORM_POWER_LIMIT_MSR` (`0x65C`), `MAILBOX_BASE` |
| `epo` | `src/epo.rs` | Intel DTT `.config` codec + override | `IntelDttConfigCodec`, `IntelEpoOverrideService`, `DEFAULT_DRIVER_DATA_PATH` |

### `preysense-gpu`

| Module | Path | Purpose | High-signal symbols |
|---|---|---|---|
| `nvpcf` | `src/nvpcf.rs` | PCF V2 Bank 0/3/5 + 1 W cap | `GpuPowerCap`, `GpuPowerCapState`, `clamp_requested_watts`, `RuntimePcfPacket` |
| `nvml` | `src/nvml.rs` | Telemetry + VBIOS string + power range | `NvmlManager`, `NvmlPowerRangeWatts`, `get_power_limit_range_watts`, `vbios_version` |
| `raw_rm` | `src/raw_rm.rs` | Sleep-safe Raw RM / native limits | `NativeGpuPowerLimits`, `RuntimeTransport`, `SELECTOR_F7`/`F8`/`FE` |
| `power_gate` | `src/power_gate.rs` | Passive D0 gating (never wake D3) | `PowerGate`, `POWER_DEVICE_D0`, `GPU_POWER_MAX_WATTS` (`999`) |
| `nvapi_thermal` | `src/nvapi_thermal.rs` | Hotspot / memory temps | `NvapiThermalReader` |
| `dds` | `src/dds.rs` | Advanced Optimus mux via NvCpl | `NvidiaDdsService`, `GpuModeCapabilityEvaluator` |

### `preysense-lighting`

| Module | Path | Purpose | High-signal symbols |
|---|---|---|---|
| `engine` | `src/engine.rs` | Multi-sink tick/FPS caps | `UnifiedLightingEngine`, `USB_PER_KEY_MAX_FPS` (`60`), `EC_WMI_MAX_FPS` (`10`) |
| `devices` | `src/devices.rs` | Discovery + HID/WMI/pipe devices | `OemLightingController::discover`, `LightingDiscoveryState`, `AcerEcLightingDevice`, `WmiEcDiscoverySource` is in `win32_adapters` |
| `transports` | `src/transports.rs` | Protocol codecs, no live writes | `AcerEcLightingProtocol`, `OemUsbLightingProtocol`, `transport_gate` |
| `win32_adapters` | `src/win32_adapters.rs` | Win32 HID/pipe/WMI EC discovery | `WmiEcDiscoverySource`, `Win32NamedPipeTransport` |
| `effects` | `src/effects.rs` + `effects/` | 128-cell frames + collections | `EffectRegistry`, `BuiltInEffect`, `Frame` |
| `layouts` | `src/layouts.rs` | Physical key maps | `FRAME_CELL_COUNT`, `LaptopLayouts` |
| `audio` | `src/audio.rs` | WASAPI loopback spectrum | `LoopbackSpectrum`, `SpectrumAnalyzer` |
| `screen_mirror` | `src/screen_mirror.rs` | DXGI desktop duplication | `WindowsScreenCapture` |
| `key_hook` | `src/key_hook.rs` | Low-level typing feed | `WindowsKeyHook`, `PreySenseKeyPressSource` |
| `profiles` / `doc_bridge` | `src/profiles.rs`, `src/doc_bridge.rs` | Profiles/animations â†” `lighting.json` | `LightingProfile`, `LightingLibrary` |

### `preysense-overlay`

| Module | Path | Purpose | High-signal symbols |
|---|---|---|---|
| `hud` | `src/hud.rs` | Overlay window + foreground policy | `HardwareOverlay`, `HardwareOverlayManager` |
| `telemetry` | `src/telemetry.rs` | Snapshot formatting + throttle text | `OverlayTelemetrySnapshot`, `OverlayHardwareState`, `decode_package_throttle_reasons` |
| `etw_fps` | `src/etw_fps.rs` | DXGI/DxgKrnl Present FPS | `EtwFpsMonitor`, `DXGI_PROVIDER_ID`, `SESSION_NAME` |
| `config` | `src/config.rs` | Slot coupling + demand flags | `OverlayMetricCouple`, `MAX_METRIC_SLOTS`, `OverlayTelemetrySelection` |
| `layout` / `graphs` / `themes` | `src/layout.rs`, `graphs.rs`, `themes.rs` | Placement, traces, 12 themes | `compute_overlay_layout`, `GraphStore`, `resolve_overlay_theme` |
| `renderer` / `native` | `src/renderer.rs`, `src/native.rs` | Direct2D paint + OSD HWND | `OverlayRenderer`, `OsdWindow` |
| `studio` / `studio_renderer` / `presets` | `src/studio.rs`, `studio_renderer.rs`, `presets.rs` | Custom HUD layouts | `StudioPreset`, `resolve_studio_config`, `StudioOverlayRenderer`, `ALL_OVERLAY_DESIGN_PRESETS` |

### `preysense-ui`

| Module | Path | Purpose | High-signal symbols |
|---|---|---|---|
| `theme` | `src/theme.rs` | Semantic tokens, 14 themes + Custom | `ThemeTokens`, `ThemeTokens::resolve`, `CustomThemePalette`, `BUILTIN_THEMES` |
| `motion` | `src/motion.rs` | Demand-driven animation + slider debounce | `MotionEngine`, `DURATION_POPUP`, `SliderDebounceState`, `UiDebouncer` |
| `controls::settings` | `src/controls/settings.rs` | Settings rows / popups / switches | `DropdownPopup`, `DropdownPopupState`, `RectangularSwitch`, `SettingSliderRow`, `CpuPowerLimitSliderRow` |
| `controls::primitives` | `src/controls/primitives.rs` | Title bar, buttons, cards, modals | `WindowTitleBar`, `Button`, `ModalShell` |
| `controls::fan_curve` | `src/controls/fan_curve.rs` | Curve canvas | `FanCurveCanvas`, `FIRMWARE_MAIN_GRAPH_MAX_STAGE` (`10`) |
| `controls::game_card` | `src/controls/game_card.rs` | 2:3 portrait cards | `PortraitGameCard`, `VirtualPortraitGrid` |
| `window` / `renderer` / `uia` | `src/window.rs`, `renderer.rs`, `uia.rs` | HWND host, D2D, UIA | `WindowHost`, `DashboardRenderer`, `UiaTreeStore` |

### `preysense-config`

| Module | Path | Purpose | High-signal symbols |
|---|---|---|---|
| `schema` | `src/schema.rs` | v5 model, parse/migrate, store | `PreySenseConfigV5`, `ConfigurationStore`, `SparseField`, `FactoryModeRecord`, `CpuThermalLimitSettings`, `IntelEpoOverrideState` |
| `json_schema` | `src/json_schema.rs` + `preysense.v5.schema.json` | Generated schema + validator | `generate_v5_json_schema`, `validate_v5_document` |
| `lighting_doc` | `src/lighting_doc.rs` | Lazy `lighting.json` | `LightingDocumentStore` |
| `themes` | `src/themes.rs` | Config palettes (UI tokens live in ui) | `ApplicationPalette`, `BUILTIN_APPLICATION_THEMES`, `DEFAULT_APPLICATION_THEME` |
| `atomic` / `dpapi` / `logger` | `src/atomic.rs`, `dpapi.rs`, `logger.rs` | Atomic save, secrets, log | `CoalescedSaver`, `CredentialCache`, `BoundedFileLogger` (`preysense.log`) |

Smaller crates, still useful:

- `preysense-defs/build.rs` generates modules from `PreySense.Core/Resources/HardwareDefinitions.json` and embeds `PreySenseDriver.sys`.
- `preysense-i18n/build.rs` parses `PreySense.Frontend/Localization/Strings*.resx`.
- `preysense-contracts/src/{capability,protocol,telemetry,policy}.rs`.
- `preysense-platform/src/{wmi,hid,power,com}.rs`.

---

## Where to look when debugging X

| Topic | First look | Then | Symbols |
|---|---|---|---|
| **CPU power limits / Tau** | `preysense-driver/src/msr.rs` | `preysense-core/src/hardware_runtime.rs` (`set_cpu_power_limits`), `preysense-core/src/cpu/windows_policy.rs`, `preysense-contracts/src/protocol.rs` | `CpuPowerLimitController`, `MSR_PKG_POWER_LIMIT` (`0x610`), `MMIO_PL1_OFFSET`/`MMIO_PL2_OFFSET`, `TAU_SLIDER_STEPS`, `HardwareCommand::SetCpuPowerLimits`, `USER_POWER_LIMIT_MIN/MAX_WATTS` |
| **Factory limits / ERM4** | `preysense-driver/src/eram.rs`, `msr.rs` (`DriverFactoryCalibration`) | `preysense-core/src/hardware_runtime.rs` (`verify_erm4_predator_signature`), `preysense-config/src/schema.rs` (`CalibrationSection` / `FactoryModeRecord`) | `AcerErm4Table::has_predator_signature`, `DriverFactoryCalibration::read_erm4_modes` / `capture`, `ERM4_PHN16S_71_BASE`, `ERM4_PHN16_71_BASE` |
| **ERAM telemetry / Panther Lake guards** | `preysense-driver/src/eram.rs` | `preysense-core/src/diagnostics/ec_telemetry.rs` | `try_decode_eram_power_watts`, `MIN/MAX_PLAUSIBLE_ERAM_POWER_WATTS`, `EUBC_OFFSET_FROM_ERAM` |
| **GPU power cap / VBIOS range** | `preysense-gpu/src/nvpcf.rs`, `nvml.rs`, `raw_rm.rs` | `preysense-core/src/production_adapters.rs`, `hardware_runtime.rs` (`set_gpu_power_cap_watts`), `power_gate.rs` | `GpuPowerCap`, `GpuPowerCapState::{minimum_watts,maximum_watts}`, `NvmlPowerRangeWatts`, `NativeGpuPowerLimits`, `PowerGate` (D3 = no NVML/NVAPI/NVPCF) |
| **Intel EPO** | `preysense-driver/src/epo.rs` | `preysense-core/src/cpu/windows_policy_powrprof.rs`, `windows_policy.rs`, `hardware_runtime.rs` (`verify_epo_config_header`) | `IntelEpoOverrideService::{apply,restore}`, `IntelDttConfigCodec`, `PowrProfSchemeStore::is_intel_epo_active`, `CONFLICTING_EPO_PROCESSOR_SETTINGS`, `SessionSection.intel_epo_override` |
| **PROCHOT / Tj-Max** | `preysense-driver/src/msr.rs` | `preysense-core/src/hardware_runtime.rs` (`set_cpu_thermal_limit`, `read_cpu_thermal_limit_status`) | `CpuProchotReadback`, `ProchotSnapshot`, `MSR_TEMPERATURE_TARGET` (`0x1A2`), `CpuProchotStatusSnapshot`, `Profiles.cpu_thermal_limit` / `CpuThermalLimitSettings` |
| **Fan curves / firmware stages** | `preysense-core/src/fans/` (`coordinator.rs`, `curve.rs`, `controllers.rs`, `types.rs`, `registry.rs`) | `preysense-ui/src/controls/fan_curve.rs` | `FanControlCoordinator`, `FanCurveFollower`, `NativeEcFanTableController`, `NativeStageRole`, `FIRMWARE_MAIN_GRAPH_MAX_STAGE` |
| **Lighting discovery** | `preysense-lighting/src/devices.rs` (`OemLightingController::discover`) | `win32_adapters.rs` (`WmiEcDiscoverySource`), `transports.rs` | `LightingDiscoveryState`, `LightingControllerBackends`, `AcerEcLightingDevice`, `OemUsbLightingDevice` |
| **Overlay telemetry** | `preysense-overlay/src/telemetry.rs`, `etw_fps.rs`, `hud.rs` | `preysense-core/src/telemetry.rs`, `preysense-contracts/src/telemetry.rs` | `OverlayTelemetrySnapshot`, `EtwFpsMonitor`, `HardwareOverlayManager`, `TelemetryDemand` |
| **Game library / artwork / tuning** | `preysense-core/src/games/` | `preysense-config/src/schema.rs` (`GameProfile` / `GamesSection`), `preysense-ui/src/controls/game_card.rs` | `GameStoreDiscovery`, `GameArtworkService`, `GameSessionCoordinator`, `GameProfile::{cpu_pl1_watts,gpu_power_cap_watts,tau_seconds}` |
| **Config schema** | `preysense-config/src/schema.rs`, `json_schema.rs`, `preysense.v5.schema.json` | `preysense-defs` (`CONFIG_SCHEMA_VERSION`) | `ConfigurationStore`, `load_or_migrate_file`, `parse_config_str`, `SparseField`/`SparseOverride` |
| **Localization** | `preysense-i18n/src/lib.rs` | `PreySense.Frontend/Localization/Strings*.resx` | `Locale`, `StringKey`, `get`/`get_str`/`format_key` |
| **Popups / theme / motion** | `preysense-ui/src/controls/settings.rs`, `theme.rs`, `motion.rs` | `window.rs` (DWM/Glass), `preysense-config/src/themes.rs` | `DropdownPopup`, `RectangularSwitch`, `ThemeTokens::resolve`, `MotionEngine`, `SliderDebounceState` |

Capability and command contracts for all of the above sit in `preysense-contracts`: `RuntimeCapabilityState` (`Available` / `Unavailable` / `TemporarilyInaccessible`) and `HardwareCommand`.

