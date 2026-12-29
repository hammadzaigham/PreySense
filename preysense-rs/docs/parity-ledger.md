# PreySense Rust Rewrite — Feature-Parity Ledger

**C# baseline** PreySense `v3.4.8.5` at `f6ddc88be338c9af3998cd7cb30c0b65926d4cbd`

**Audited Rust base** `rewrite/rust` at `0eb6e82fd2c1c3f811ebc6efb0d8d2e73501c983` (`4.0.0`)

**Status legend** `[ ]` Missing or unverified · `[~]` Partial · `[T]` Implemented with unit tests · `[R]` Cross-account audit of the mapped scope · `[H]` Hardware qualified

Status applies to the named port or test scope. Audited modules can still need host integration. This review checked source and test definitions across commits `008b8a56..0eb6e82f`. Pass counts refer to the cited earlier audits. The original audit assigned no `[H]` rows. The limited PHN16S-71 checks below cover individual operations only. The 724 rows track the C# baseline. Rust-only additions such as Boot (`0x06` + SMBIOS Type 172 custom boot logo) and `#188` appear in the relevant notes.

- The workspace is bumped to `4.0.0` with fat-LTO and `opt-level = "s"` release profile (`20f6eb43`) and single-source `APP_VERSION` metadata (`c37aa0a6`).
- `app_host.rs` uses `WindowHostManager` for all 23 lazy windows, exhaustive `ViewAction`/`HwViewAction` handlers (`1274531a`), `LightingHost`, `HotkeyHostSync`, `HidModeKeyLoop` (`4a60af07`), `GameSessionCoordinator`/`GameProfileMatcher` on `ForegroundWinEventHook` (`b31a774a`, `885e2b9d`), `Win32NamedPipeTransport` + `WmiEcDiscoverySource` + shared EC lighting memory (`1d74fbcc`, `f0e71431`), lazy `DisplayManager`/`BatteryService`/`BatteryPowerReader` (`b6733dc0`), live charge limit and USB power-off charging writes (`f0e71431`), live 4-state `0x06` boot toggle + SMBIOS Type 172 (`>= 2.96`) / ESP-gated `boot_logo` (`6f7b8423`, `5e890da2`, `f0e71431`), and `#188` `TransportHealthTracker` surfaced in `DiagnosticsWindow` (`33c9dd51`, `aaa807cc`).
- `WM_PRINT` and `WM_PRINTCLIENT` render via a 32-bpp DIB section and `BitBlt` (`86eb80fd`, `ded9925e`, `0eb6e82f`).
- CLI `--tune` now executes against live `HardwareRuntime` (`run_tuning_on_runtime`) alongside the simulator fallback (`c37aa0a6`); diagnostics continue directing to Acer-Firmware-Archive.
- The root schema remains v4. The Rust [v5 schema](../crates/preysense-config/preysense.v5.schema.json), generator and validator have tests for byte equality, migration and invalid calibration records (`698cc89a`, `660343d4`).
- `preysense-platform::sha256` is now shared by `preysense-core::updater::sha256` and `preysense-lighting::devices` (`ed073c34`).
- Lighting device and hook notes refer to [devices_and_key_hook_tests.rs](../crates/preysense-lighting/tests/devices_and_key_hook_tests.rs), [reference_parity.rs](../crates/preysense-lighting/tests/reference_parity.rs), and [lighting_parity_extended.rs](../crates/preysense-lighting/tests/lighting_parity_extended.rs). Working-tree lighting pacing matches **v3.4.8.5** completion-driven zero-sleep per-frame/per-write pacing with stall-deadline protection (replacing the earlier `6536b9d9`/`0a49fdf1` fixed-sleep pacing while retaining one-time init, mode spacing, Chicony 20 ms `GetFeature` wait, and PH16-71 `3×65 ms` static lightbar commits); overlay, UI, and config hot-path optimizations (including `ConfigurationStore::read` eliminating full-config clones) landed in `181b0772` and `1b18d374`.
- **Recent working-tree updates (post-`0eb6e82f`):** `AdvancedCpuTuning` (`preysense-driver::msr::CpuAdvancedTuning` processor-dependent Intel hybrid Core qualification via CPUID `0x07:EDX[15]`/`0x1A`/`0x1F`, `MSR 0x194` lock check, and OC Mailbox `0x150` `0x1C`/`0x1D` readback/rollback; `preysense-config` strict JSON-only schema, validation, and v4→v5 preservation; startup/resume runtime apply wired in `preysense-core`/`preysense-app`; `PHN16S-71` `0xC6` live-verified, other listed models await live validation). `AcerEcHidBacklight` (`0xA0`) timeout write and post-write rearm are wired in `app_host.rs`/`lighting_host.rs`/`lighting_restore.rs` (live validation pending). `ModeToast` (`show_mode_toast`, `mode_toast_deadline`) is wired into `app_host.rs` for mode-change confirmation. Release profile uses `strip = "symbols"` (single `PreySense.exe`, no shipped `.pdb`). `preysense-lighting::profiles` normalizes US English Title Case names (`Static Color`, `Custom Animation`, `Rainbow Wave`, `Color Wave`, `Edit as Animation`) and generates `Waterfall`, `Spiral Galaxy`, and `Radial Rainbow` procedurally. Overlay Studio ships 12 distinct layouts and 8 palettes via `studio_renderer.rs`.

## Native tuning and game session integration

- The Rust Dashboard opens a single Tuning window. One selector drives tuning and cooling. Reset and Save target both profiles. Apply previews tuning. Fan Settings opens from the gear and Tuning Settings stays inline. Curve models retain the graph in Auto and Max. Slider models show boost controls only in Custom.
- Game Launcher and Game Tuning share the Predator + G surface. Game Tuning uses the selected mode as its base and hides inherited values. Tests cover temporary edits, explicit game saves, stale session rejection, handoff and restoration. Managed processor policy changes retain the ownership, readback and EPO conflict checks.
- The telemetry path caches SMBIOS memory speed and identity. CPU details and GPU metrics follow demand. CPU VID remains limited to supported family 6 C5/C6 processors. RAM-only demand does not require GPU sensors.
- Reviewed the [inventory](../../docs/hardware/compatibility-inventory.json), [matrix](../../docs/hardware/compatibility-matrix.md) and [equivalence evidence](../../docs/hardware/equivalence-evidence.md). The PHN16S-71 ZBJ-KQ EC 1.08 graph and Advanced Stage Editor share a validated 11-row configuration with independent optional ceilings. Tests cover five modes and both factory variants, the protected terminal record, a zero ceiling and stale mode saves. These checks use offline tables and the simulator. They do not qualify live EC writes.
- PHN16-73 and PH16-73 retain their own evidence for direct fan control. Other Quanta layouts, Nitro ACTP variants, Compal, ENE, legacy and unidentified devices retain existing capability gates. Neither a common EC family nor a matching row count enables the PHN16S-71 stage editor. This integration introduces no controller promotions or new EC writer.

## Working-tree release readiness review

The game recovery, display identification and lighting changes were checked against the [inventory](../../docs/hardware/compatibility-inventory.json), [matrix](../../docs/hardware/compatibility-matrix.md) and [firmware evidence](../../docs/hardware/equivalence-evidence.md). The same host rules cover all 25 inventory entries and the additional matrix variants, including Quanta Predator and Nitro, Compal and ProjectHook, ENE Haru, legacy and unverified models. Game rollback uses the existing mode, CPU, GPU and fan handlers. Native tables, direct EFN, software control and factory restoration retain their separate qualification gates. Panther Lake stays read-only where required. No firmware family gains a writer. Passive Windows display enumeration rejects malformed, incomplete or ambiguous results before adapter changes. Frame scheduling preserves each lighting transport's rate limit. These checks cover simulated hardware and Windows process and timer APIs. Live device validation remains open.

The cross-model review covers all 25 inventory entries. Live checks below apply only to PHN16S-71 on AC power.


| Area | Implementation and tests | Hardware validation | Remaining gap |
| --- | --- | --- | --- |
| GPU switching | Background jobs verify live routing, MUX readback and NVIDIA device state. Confirmed switches refresh display state and persist the preference. DDS dGPU and staged or active BIOS Discrete block iGPU Only without a fallback. | Pending | Verify driver timing, application warnings and rollback on a laptop. |
| Tray and system notifications | The hidden top-level window receives power, display, end-session and Explorer restart messages. Tests cover background wake, event coalescing and tray icon recovery. | Pending | Verify Modern Standby and end-session recovery on a laptop. Windows can terminate the process after the end-session callback. |
| Manual display previews | The selector defaults to the verified internal panel. Manual previews and rollbacks check physical monitor identity and rate. Automatic writes remain internal only. | Pending | Check hot unplug, clone mode and external-primary setups. |
| Optimus display return | Game exit and protected manual switches release NVIDIA resources and defer background access. The guard ends on panel return or another release condition, with a 15-second ceiling. | Pending (#95 closed on GitHub) | Verify timing with an active external display and during rapid game restarts. |
| Mode switching | The first click dispatches on the hardware owner. Further clicks coalesce during the 2,000 ms settle interval. The host repaints follow-mode lighting after 1,550 ms. | Supported modes read on PHN16S-71 | Check physical mode-key and lighting timing. |
| CPU power limits | Only a requested PL1 or PL2 strictly above its static factory value can change the corresponding MSR field. Lower, equal and Tau-only requests use MMIO. Recovery restores owned fields independently. | PHN16S-71 reductions and exact restoration passed | Above-factory writes tested on simulated transports only. |
| GPU power cap | Tuning and diagnostics use cached data while asleep. A qualified adapter accepts a Bank 5 SET or CLEAR without a GET. The worker verifies after natural D0 and preserves external caps. | PHN16S-71 remained in D3 during cold range lookup | Exercise a previously qualified adapter through live SET, CLEAR and natural wake. |
| Cooling and telemetry | The hardware owner samples on demand and runs the Software fan loop. Session restoration applies the selected fan profile. | Pending | Check cadence and restoration under load. |

### Additional integration checks

- The frequency controls use separate P-core and E-core base and turbo clocks. Unlimited is one 50 MHz step above turbo. Explicit zero remains distinct from inheritance. Processor policy ownership is saved in `Session.ProcessorPolicySnapshot`.
- Startup and resume reconcile source-specific mode, processor policy, thermal settings, fans, battery, USB charging, display settings and lighting. Automatic wake waits for display return. The USB cutoff round trip passed on PHN16S-71. LCD overdrive returned no supported value.
- Lighting restoration covers saved animation, overlay, secondary device sync and Dynamic Bar effects. Physical device coverage remains open.
- Game exit retains failed recovery work for retries at 1, 3 and 10 seconds. Missing baselines block affected writes.
- Update scheduling, download verification and installation handoff are wired. No live install was run.
- Manual mode switching, policy writes, GPU caps, telemetry, battery writes, and game launching run off the UI thread. `ConfigurationStore` releases its state mutex before write-through disk I/O (serialized via `io_gate`).

## Remaining 4.0.0 Gaps

1. **Live qualification.** The limited checks above do not establish full-device parity. The remaining hardware suites and models still require physical testing. See the [hardware audit](../../docs/hardware/fan-and-hardware-restrictions-audit.md).
2. **Deferred / unextracted models.** Five inventory models stay `[ ]` because their firmware is blocked, legacy WMI-only, or unverified (`PT14-52T`, `PH315-54`, `PH315-53`, `PH315-52`, `ANV16-42`), though `compatibility_inventory_parity.rs` tests that they never promote to native fan control or ACTP.
3. **Host and UI integrations.**
   - Implemented and tested: `TelemetryCollector` (`sample_telemetry`) wires metric-gated CPU usage (`GetSystemTimes`), MSR and ERAM temp/RPM/stage with stall-lane fallback, GPU, and battery telemetry on the hardware owner thread; `SystemMemoryMonitor` (`Win32MemoryStatusSource`) is wired into `OverlayServiceBridge::on_telemetry_snapshot` strictly when `OverlayTelemetrySelection::RAM_USAGE` is selected. Hardware validation pending.
   - Implemented and tested: `BuiltInKeyboardWatcher` is wired into `TrayHost` (`WM_INPUT` / `WM_INPUT_DEVICE_CHANGE`) and `AppRuntimeCore` strictly when `!simulate_mode` and `backlight_timeout_seconds > 0`, driving `SetSoftwareIdleDimmed` on continuous lighting effects and recovering on resume; `WindowSurfaceDiagnostics` is wired into `WindowEvent::Created` in both `views/common.rs` and `views_hw/host.rs` behind `PREYSENSE_WINDOW_DIAG=1` (zero overhead when unset). `WindowSystemShadowController` is retained as a tested utility (live DWM rounded/dark/shadow/backdrop ownership lives directly in `preysense-ui::window::WindowHost`), and `PopupGlassBackdrop` has no separate Win32 popup HWNDs because all dropdown popups render in-canvas via Direct2D.
   - `LocalLightingEditorHost` (`lighting_doc` / `doc_bridge`) library actions (favorites/custom swatches/animations) are wired through `app_host.rs`; discovered `hw:<n>` modes, live `EffectThumbnail` deck previews on the `Lighting` tab, `Demo Beat` (`LightingHostCommand::SetDemoAudio`), and per-device `Link to Fn Keys` switches in `LightingSettings` are wired (with lighting hotkeys removed from `Hotkeys`). Secondary sync and Dynamic Bar effects await live validation.
   - `AnimationEditorPanel`, `ColorEditorPanel`, and `EffectGalleryPanel` remain integrated inside `views_hw::keyboard` (using `EffectThumbnail` directly rather than extracted standalone `preysense-ui` panels).
   - Implemented and unit-tested: `AcerEcHidBacklight` (`0xA0`) timeout writes (wired in `app_host.rs`, `lighting_host.rs`, and `lighting_restore.rs`), `CpuAdvancedTuning` (`preysense-driver` / `preysense-config` / `preysense-core` / `preysense-app`), and `Settings.ExportConfig` (`ViewAction::ExportConfigV4`). Hardware validation is pending for `AcerEcHidBacklight` and for `CpuAdvancedTuning` on models other than `PHN16S-71`.
   - Only issue `#184` remains open on GitHub (`#93`, `#94`, `#95`, `#99`, `#101`, `#185`, `#187`, `#188`, and `#189` are closed on GitHub); live hardware validation remains pending.
4. **Pending UI/test coverage & build-script duplication.** `SettingsWindowInitializationTests.cs` (WPF init harness), four C# test harness files (`MSTestSettings.cs`, `TestHelpers.cs`, `TestSettingsDirectory.cs`, `WpfTestApplication.cs`), and live UI automation (`tools/ui/UiAutomation.ps1` / UIA) remain unported/pending. `AcerEcHidBacklightTests.cs`, `AllDeviceModeLightingTests.cs`, `BugFixAndOptimizationRegressionTests.cs`, `BuiltInKeyboardWakeTests.cs`, `ChiconySpecialKeyTests.cs`, `LatestBackgroundWorkerTests.cs`, and `UI/LightingEditorUiTests.cs` remain `[~]` for app/UI/matrix/probe gaps. `preysense-defs/build.rs` retains a standalone build-script copy of the SHA-256 round constants (runtime crates share `preysense-platform::sha256`).

## Summary Totals

| Section | `[ ]` | `[~]` | `[T]` | `[R]` | `[H]` | Total |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| PreySense.Core | 0 | 0 | 27 | 150 | 0 | 177 |
| PreySense.GpuPower | 0 | 0 | 0 | 16 | 0 | 16 |
| PreySense.Lighting | 0 | 0 | 0 | 53 | 0 | 53 |
| PreySense.Overlay | 0 | 0 | 0 | 18 | 0 | 18 |
| PreySense.Frontend | 0 | 20 | 37 | 93 | 0 | 150 |
| Window XAML Surfaces | 0 | 0 | 0 | 23 | 0 | 23 |
| Shared Control / Style / Theme / App XAML | 0 | 3 | 1 | 21 | 0 | 25 |
| Localization RESX | 0 | 0 | 0 | 7 | 0 | 7 |
| Embedded & Canonical Assets | 0 | 0 | 6 | 1 | 0 | 7 |
| Hardware Compatibility Inventory | 5 | 0 | 20 | 0 | 0 | 25 |
| Reference Test Suite | 17 | 7 | 65 | 134 | 0 | 223 |
| **Total** | **22** | **30** | **156** | **516** | **0** | **724** |

## PreySense.Core (177 .cs files -> `preysense-core / driver / gpu / config / defs`)

| Status | Source File | LOC | Target Crate/Module | Notes |
| :---: | --- | ---: | --- | --- |
| [R] | `PreySense.Core/Battery/BatteryCalibration.cs` | 685 | preysense-core::battery | Audited Phase 4 (fc901f1c); 6 tests in battery.rs |
| [R] | `PreySense.Core/Battery/BatteryControl.cs` | 83 | preysense-core::battery | Audited Phase 4 (fc901f1c); serialized (1,2,1/0,[0;5]) contract; live charge limit and USB charging wired in app_host.rs (`f0e71431`) |
| [R] | `PreySense.Core/Battery/BatteryDetails.cs` | 56 | preysense-core::battery | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Battery/BatteryPowerTelemetry.cs` | 577 | preysense-core::battery | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Configuration/AtomicJsonDocumentStore.cs` | 68 | preysense-config::atomic | Audited in `40019059`. See `config_suite.rs` for atomic writes and recovery. |
| [R] | `PreySense.Core/Configuration/ConfigurationChange.cs` | 39 | preysense-config::schema | Audited Phase 4 (40019059) |
| [R] | `PreySense.Core/Configuration/ConfigurationService.cs` | 895 | preysense-config::schema | Audited Phase 4 (40019059); sparse SchemaVersion 5 + v4 import/export |
| [R] | `PreySense.Core/Configuration/CpuThermalLimitSettings.cs` | 7 | preysense-config::schema | Audited Phase 4 (40019059) |
| [R] | `PreySense.Core/Configuration/DpapiStringProtector.cs` | 21 | preysense-config::dpapi | Audited Phase 4 (40019059) |
| [R] | `PreySense.Core/Configuration/FanConfig.cs` | 147 | preysense-config::schema | Audited Phase 4 (40019059) |
| [R] | `PreySense.Core/Configuration/HotkeyConfig.cs` | 80 | preysense-config::schema | Audited Phase 4 (40019059) |
| [R] | `PreySense.Core/Configuration/KeyboardShortcut.cs` | 80 | preysense-config::schema | Audited Phase 4 (40019059); also hotkey_capture.rs [T] |
| [R] | `PreySense.Core/Configuration/LightingConfig.cs` | 105 | preysense-config::lighting_doc | Audited Phase 4 (40019059) |
| [R] | `PreySense.Core/Configuration/OverlayConfig.cs` | 164 | preysense-config::schema | Audited Phase 4 (40019059); also preysense-overlay::config |
| [R] | `PreySense.Core/Configuration/OverlayMetricCoupling.cs` | 145 | preysense-overlay::config | Audited Phase 4 (40019059) |
| [R] | `PreySense.Core/Configuration/PredatorShortcutKeys.cs` | 57 | preysense-config::schema | Audited Phase 4 (40019059); also hotkey_codes.rs (`32318abc`) |
| [R] | `PreySense.Core/Configuration/PreySenseConfig.cs` | 180 | preysense-config::schema | Audited Phase 4 (40019059); SchemaVersion 5 sparse model |
| [R] | `PreySense.Core/Configuration/ThemePalettes.cs` | 92 | preysense-config::themes | Audited Phase 4 (40019059); 14 built-in + CustomTheme |
| [R] | `PreySense.Core/Configuration/TuningConfig.cs` | 254 | preysense-config::schema | Audited Phase 4 (40019059) |
| [T] | `PreySense.Core/Diagnostics/CompassFanValidation.cs` | 337 | preysense-core::diagnostics::compass_validation | Unit-tested; cross-account audit pending |
| [T] | `PreySense.Core/Diagnostics/DiagnosticReportSanitizer.cs` | 94 | preysense-core::diagnostics::sanitizer | Unit-tested; cross-account audit pending |
| [T] | `PreySense.Core/Diagnostics/HardwareDiagnosticsModels.cs` | 251 | preysense-core::diagnostics | Unit-tested; cross-account audit pending |
| [T] | `PreySense.Core/Diagnostics/HardwareDiagnosticsService.cs` | 1351 | preysense-core::diagnostics | 6/6 tests in diagnostics/mod.rs; cross-account audit pending |
| [T] | `PreySense.Core/Diagnostics/ZpcFanValidation.cs` | 959 | preysense-core::diagnostics::zpc_validation | Unit-tested; cross-account audit pending |
| [R] | `PreySense.Core/Display/DisplayManager.cs` | 276 | preysense-core::display | Audited Phase 4 (fc901f1c); 3 tests in display.rs |
| [R] | `PreySense.Core/Display/DisplayTargets.cs` | 94 | preysense-core::display | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Display/InternalDisplay.cs` | 247 | preysense-core::display | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Display/RgbProfile.cs` | 17 | preysense-core::display | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Driver/CpuPowerLimitConfiguration.cs` | 115 | preysense-driver::msr | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Driver/GpuPowerBaseline.cs` | 24 | preysense-gpu::{nvml, power_gate} | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Driver/GpuPowerLimitConfiguration.cs` | 6 | preysense-gpu::nvpcf | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Games/GameArtworkService.cs` | 1107 | preysense-core::games::artwork | Stable IDs reuse the updater digest, with casing tests in `008b8a56` (earlier audit `fc901f1c`). |
| [R] | `PreySense.Core/Games/GameDirectoryScanner.cs` | 399 | preysense-core::games::scanner | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Games/GameLauncher.cs` | 545 | preysense-core::games::launcher | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Games/GameMetadataHelper.cs` | 474 | preysense-core::games::metadata | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Games/GameProfileMatcher.cs` | 86 | preysense-core::games::matcher | Audited Phase 4 (fc901f1c); wired to ForegroundWinEventHook in app_host.rs (`885e2b9d`) |
| [R] | `PreySense.Core/Games/GameSessionCoordinator.cs` | 250 | preysense-core::games::session / preysense-app::app_host::game_session_tuning | Implemented and tested: activation, handoff, exit restore and `RecoveryRequired`. Hardware validation pending. Host-level gaps are listed under `MainViewModel.Games.cs`. |
| [R] | `PreySense.Core/Games/GameStoreDiscovery.cs` | 98 | preysense-core::games::store_discovery | Audited Phase 4 (fc901f1c); 2 tests |
| [R] | `PreySense.Core/Games/LocalStoreImporters.cs` | 988 | preysense-core::games::importers | Audited Phase 4 (fc901f1c); 3 tests |
| [R] | `PreySense.Core/Games/SteamLibraryImporter.cs` | 451 | preysense-core::games::importers | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Gpu/GpuClockReading.cs` | 7 | preysense-gpu::nvml | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Gpu/GpuModeCapabilities.cs` | 287 | preysense-gpu::dds | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Gpu/GpuPowerCap.cs` | 302 | preysense-gpu::nvpcf | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Gpu/GpuSensorSupply.cs` | 23 | preysense-gpu::power_gate | Audited Phase 4 (9c089e33); also preysense-contracts |
| [R] | `PreySense.Core/Gpu/NvapiThermal.cs` | 105 | preysense-gpu::nvapi_thermal | Audited Phase 4 (9c089e33); 3 tests |
| [R] | `PreySense.Core/Gpu/NvidiaDdsService.cs` | 403 | preysense-gpu::dds / preysense-core::gpu_switch | Implemented and tested offline (`dds` and `gpu_switch` tests). Hardware validation pending. |
| [R] | `PreySense.Core/Gpu/NvidiaGpuControl.cs` | 433 | preysense-gpu::{dds, nvml, nvpcf} | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Gpu/NvmlHelper.cs` | 236 | preysense-gpu::nvml | Audited Phase 4 (9c089e33); 4 tests |
| [R] | `PreySense.Core/Hardware/AcerEcHidBacklight.cs` | 213 | preysense-lighting::devices | HID get/set, status decoding and reconnect backoff covered by the device suite (`1f66e705`); timeout write and post-write rearm wired in `app_host.rs` / `lighting_host.rs` / `lighting_restore.rs` (live validation pending) |
| [R] | `PreySense.Core/Hardware/AcerEramRegion.cs` | 254 | preysense-driver::eram | Audited Phase 4 (9c089e33); 5 tests |
| [R] | `PreySense.Core/Hardware/AcerErm4Table.cs` | 140 | preysense-driver::eram | Audited Phase 4 (9c089e33) |
| [T] | `PreySense.Core/Hardware/AcerModel.cs` | 60 | preysense-app::services::acer_model | Four tests cover model matching, SMBIOS and WMI parsing. The host reads identity on first production dispatch. |
| [R] | `PreySense.Core/Hardware/AcerOperatingModeTiming.cs` | 11 | preysense-core::cpu::profile_manager | Audited Phase 4; 4 tests |
| [R] | `PreySense.Core/Hardware/AcerWmi.cs` | 61 | preysense-platform::wmi / preysense-defs::wmi | Audited Phase 4 (fc901f1c); constants in preysense-defs |
| [R] | `PreySense.Core/Hardware/AdapterPowerLimitService.cs` | 915 | preysense-core::cpu::adapter_power_limit | Audited Phase 4 (8e0cfa9f) + identity gate (a75afc92); 5 tests |
| [R] | `PreySense.Core/Hardware/CpuAdvancedTuning.cs` | 168 | preysense-driver::msr / preysense-config::schema | Audited Phase 4 (9c089e33); working-tree update adds processor-dependent Intel hybrid Core CPUID `0x1A`/`0x1F` topology, `MSR 0x194` lock check, `MSR 0x150` `0x1C`/`0x1D` readback/rollback, JSON-only `preysense-config` schema/validation, and startup/resume runtime apply in `preysense-core`/`preysense-app` (`PHN16S-71` `0xC6` live-verified, other listed models await live validation) |
| [R] | `PreySense.Core/Hardware/CpuDriverRuntime.cs` | 136 | preysense-driver::driver_abi | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/CpuPowerLimitController.cs` | 638 | preysense-driver::msr | Audited Phase 4 (9c089e33); 5 tests |
| [R] | `PreySense.Core/Hardware/CpuProchotReadback.cs` | 58 | preysense-driver::msr | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/CpuTelemetryReader.cs` | 531 | preysense-driver::msr | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/CpuThermalLimitController.cs` | 179 | preysense-driver::msr | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/CpuTurboFrequencyLimits.cs` | 136 | preysense-driver::msr | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/DeviceHelper.cs` | 269 | preysense-platform::power / preysense-gpu::power_gate | Audited Phase 4 (fc901f1c, 9c089e33) |
| [R] | `PreySense.Core/Hardware/DisplayPowerStateCache.cs` | 26 | preysense-platform::power | Audited Phase 4 (fc901f1c); 4 tests |
| [R] | `PreySense.Core/Hardware/DriverFactoryCalibration.cs` | 160 | preysense-driver::msr | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/EcDiagnosticsReader.cs` | 624 | preysense-driver::eram | Audited Phase 4 (9c089e33); diagnostic mirror in ec_telemetry.rs [T] |
| [R] | `PreySense.Core/Hardware/EcPowerInletTelemetry.cs` | 192 | preysense-driver::eram / adapter_power_limit | Audited Phase 4 (9c089e33, 8e0cfa9f) |
| [T] | `PreySense.Core/Hardware/EcThermalTelemetrySelection.cs` | 98 | preysense-core::diagnostics::ec_telemetry / hardware_runtime | Implemented: `sample_telemetry` prefers MSR package temperature and falls back to ERAM. Hardware validation pending. |
| [R] | `PreySense.Core/Hardware/EnekRgbClient.cs` | 647 | preysense-lighting::devices | Keyboard and logo sessions, arrival, reconnect and split-collection backoff (`1f66e705`). |
| [T] | `PreySense.Core/Hardware/GeneratedHardwareDefinitions.g.cs` | 105 | preysense-defs | Build-time codegen from HardwareDefinitions.json; 2 tests; audit pending |
| [R] | `PreySense.Core/Hardware/HidArrivalHub.cs` | 44 | preysense-platform::hid | Audited Phase 4 (fc901f1c) |
| [T] | `PreySense.Core/Hardware/HidModeKeyWatcher.cs` | 785 | preysense-platform::hid / preysense-app::{hotkey_codes, services::{turbo_key_watcher, hid_mode_key_loop}} | Event-driven overlapped HID pump `HidModeKeyLoop` (`f9d84f6c`; 6 unit tests) wired into `app_host.rs` (`4a60af07`); cross-account audit pending |
| [R] | `PreySense.Core/Hardware/HotkeyCodeTable.cs` | 69 | preysense-app::hotkey_codes | Scan codes, ACPI filters and cooldown tests (`32318abc`). |
| [R] | `PreySense.Core/Hardware/HotkeyCoordinator.cs` | 79 | preysense-core::cpu::profile_manager | Audited Phase 4; also hotkey_codes.rs (`32318abc`) |
| [R] | `PreySense.Core/Hardware/ICpuDriverBackend.cs` | 45 | preysense-driver::driver_abi | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/IntelMchbarLayouts.cs` | 151 | preysense-driver::mchbar | Audited Phase 4 (9c089e33); 6 tests |
| [R] | `PreySense.Core/Hardware/IntelTccTempMasks.cs` | 94 | preysense-driver::msr | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/IPhysicalMemoryByteAccess.cs` | 15 | preysense-driver::driver_abi | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/LcdOverdriveControl.cs` | 27 | preysense-platform::wmi | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Hardware/PeciMailboxLayout.cs` | 85 | preysense-driver::peci | Audited Phase 4 (9c089e33); 5 tests |
| [R] | `PreySense.Core/Hardware/PreySenseDriverBackend.cs` | 689 | preysense-driver::driver_abi | Audited Phase 4 (9c089e33); 7 tests |
| [R] | `PreySense.Core/Hardware/PreySenseDriverExtractor.cs` | 101 | preysense-driver::scm | Audited Phase 4 (9c089e33); 8 tests |
| [R] | `PreySense.Core/Hardware/PreySenseDriverService.cs` | 233 | preysense-driver::scm | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/ThreadAffinityScope.cs` | 126 | preysense-driver::msr | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/TurboKeyWatcher.cs` | 286 | preysense-app::services::turbo_key_watcher | WMI subscription, HID edges and concurrent restart tests (`660343d4`); wired into `HidModeKeyLoop` in `app_host.rs` (`4a60af07`) |
| [R] | `PreySense.Core/Hardware/Win32PreySenseDriverDeviceOperations.cs` | 509 | preysense-driver::driver_abi | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/WindowsPowerModeService.cs` | 60 | preysense-platform::power / preysense-core::cpu::windows_policy | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Hardware/WmiController.cs` | 1037 | preysense-platform::wmi / preysense-core::hardware_runtime | Runtime WMI status checks (`1785504b`), bounded waits (`ba5cc8eb`), 4-state `0x06` boot decode (`f0e71431`), and WMI fixes (`0a49fdf1`) |
| [R] | `PreySense.Core/Hardware/WmiController.Fans.cs` | 339 | preysense-core::hardware_runtime | Fan behavior, CoolBoost status and partial restoration tests (`1785504b`). The host dispatches fan mode commands. |
| [R] | `PreySense.Core/Hardware/WmiController.PowerSource.cs` | 25 | preysense-platform::{wmi, power} | Audited Phase 4 (fc901f1c) |
| [T] | `PreySense.Core/Input/KeyboardActivity.cs` | 136 | preysense-app::services::keyboard_activity | Idle timeout, wake reset, repeat and AltGr tests; instantiated in `app_host.rs` (`b31a774a`); audit pending |
| [R] | `PreySense.Core/Logging/AppLogger.cs` | 579 | preysense-config::logger / app::services::app_logger | Audited Phase 4 (40019059); single bounded preysense.log |
| [R] | `PreySense.Core/Mode/ClubmanFanReference.cs` | 89 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/CompalFanBoost.cs` | 117 | preysense-core::fans::controllers | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/CompalFanCurve.cs` | 155 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/CompassFanController.cs` | 393 | preysense-core::fans::coordinator | Audited Phase 4 (8e0cfa9f) |
| [T] | `PreySense.Core/Mode/CompassFanProbeTransaction.cs` | 148 | preysense-core::diagnostics::compass_validation | Unit-tested behind trait; audit pending |
| [R] | `PreySense.Core/Mode/CompassFanReference.cs` | 151 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [T] | `PreySense.Core/Mode/CompassFanRpmWindow.cs` | 19 | preysense-core::diagnostics | RpmWindowSummary; audit pending |
| [R] | `PreySense.Core/Mode/CompassFanTableCompiler.cs` | 309 | preysense-core::fans::controllers | Audited Phase 4 (8e0cfa9f) |
| [T] | `PreySense.Core/Mode/CompassFanTransition.cs` | 67 | preysense-core::fans::compass_transition | Ported ZGRJ per-fan transition and counter replay (`9bb56aa0`; 6 unit tests) plus `fan_hot_path_and_regressions.rs`; audit pending |
| [R] | `PreySense.Core/Mode/CpuEfficiencyTopology.cs` | 177 | preysense-core::cpu::windows_policy | Audited Phase 4; 4 tests |
| [R] | `PreySense.Core/Mode/DirectEcFanBoostController.cs` | 276 | preysense-core::fans::controllers | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/DiscoveryFanReference.cs` | 147 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [T] | `PreySense.Core/Mode/DiscoveryFirmwareFanController.cs` | 170 | preysense-core::fans::discovery_controller / production_adapters | Live EC table ownership, verification, apply and restore controller (`e650abf5`; 8 unit tests) wired via `LiveDiscoveryFanAdapter` (`291daca8`); audit pending |
| [R] | `PreySense.Core/Mode/EcFanPolicy.cs` | 30 | preysense-core::fans::types | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/EtronFanAdapter.cs` | 125 | preysense-core::fans::coordinator | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/EtronFanReference.cs` | 42 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/FactoryFanReference.cs` | 309 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/FanControlAuthority.cs` | 69 | preysense-core::fans::types | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/FanControlCoordinator.cs` | 167 | preysense-core::fans::coordinator | Audited Phase 4 (8e0cfa9f); 7 tests |
| [T] | `PreySense.Core/Mode/FanControlDiagnostics.cs` | 65 | preysense-core::diagnostics / fans::coordinator | Audit pending |
| [R] | `PreySense.Core/Mode/FanCurveFollower.cs` | 727 | preysense-core::fans::curve | Implemented and tested offline (`fan_hot_path_and_regressions.rs`, `reference_parity.rs`). Hardware validation pending. |
| [R] | `PreySense.Core/Mode/FanCurveProfile.cs` | 635 | preysense-core::fans::types | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/FanHardwareAdapters.cs` | 288 | preysense-core::fans::coordinator | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/FanHardwareCapabilities.cs` | 156 | preysense-core::fans::types | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/FanHardwareProfile.cs` | 184 | preysense-core::fans::registry | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/FanReferenceResolver.cs` | 469 | preysense-core::fans::registry | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/FanStage.cs` | 109 | preysense-core::fans::types | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/GameModeSession.cs` | 19 | preysense-core::cpu::profile_manager | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/GameProfile.cs` | 82 | preysense-core::games::profile | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Mode/IFanHardwareAdapter.cs` | 19 | preysense-core::fans::coordinator | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/IntelCpuTemperature.cs` | 52 | preysense-driver::msr | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Mode/IntelCpuVoltage.cs` | 27 | preysense-driver::msr | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Mode/IntelDttConfigCodec.cs` | 535 | preysense-driver::epo | Audited Phase 4 (9c089e33); 5 tests |
| [R] | `PreySense.Core/Mode/IntelEpoOverrideService.cs` | 623 | preysense-driver::epo | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Mode/LzmaAloneCodec.cs` | 430 | preysense-driver::epo | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Mode/MacanFanReference.cs` | 127 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/NativeEcFanTableController.cs` | 1142 | preysense-core::fans::controllers | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/NativeEcFanTableController.Macan.cs` | 150 | preysense-core::fans::controllers | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/NativeEcSimulator.cs` | 104 | preysense-core::fans::controllers | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/NativeFanTableLayout.cs` | 417 | preysense-core::fans::types | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/Phn1672FanReference.cs` | 187 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/PowerLimitController.cs` | 97 | preysense-core::cpu::windows_policy | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/ProfileManager.cs` | 195 | preysense-core::cpu::profile_manager | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/QuantaFanLayoutSupport.cs` | 254 | preysense-core::fans::quanta | Audited Phase 4; 2 tests |
| [R] | `PreySense.Core/Mode/SoftwareGpuThermalPolicy.cs` | 55 | preysense-core::fans::curve | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/WindowsCpuBoostPolicy.cs` | 77 | preysense-core::cpu::windows_policy | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/WindowsPowerPolicy.cs` | 64 | preysense-core::policy | Audited Phase 4; 5 tests |
| [R] | `PreySense.Core/Mode/WindowsProcessorPolicy.cs` | 742 | preysense-core::cpu::windows_policy | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/ZgrjSoftwareFanController.cs` | 225 | preysense-core::fans::controllers | Audited Phase 4 (8e0cfa9f) |
| [T] | `PreySense.Core/Mode/ZpcFanProbeTransaction.cs` | 1049 | preysense-core::diagnostics::zpc_validation | Unit-tested behind trait; audit pending |
| [R] | `PreySense.Core/Mode/ZpcFanReference.cs` | 132 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/ZpcFanTableCompiler.cs` | 510 | preysense-core::fans::controllers | Audited Phase 4 (8e0cfa9f) |
| [T] | `PreySense.Core/Mode/ZpcFirmwareFanController.cs` | 330 | preysense-core::fans::zpc_controller / production_adapters | Live ZPC/ZPD 11x11 EC table ownership, verification, apply and restore controller (`e650abf5`; 12 unit tests) wired via `LiveZpcFanAdapter` (`291daca8`); audit pending |
| [R] | `PreySense.Core/Mode/ZpdFanReference.cs` | 30 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [T] | `PreySense.Core/ReleaseVersion.cs` | 11 | preysense-defs / preysense-core::updater | Single-source `APP_VERSION` (`4.0.0`, `c37aa0a6`, `20f6eb43`) + `updater::ReleaseVersion`; audit pending |
| [R] | `PreySense.Core/Rgb/AcerEcLightingCapabilities.cs` | 39 | preysense-lighting::transports | Audited Phase 4 (9c089e33); 16/16 lighting_tests |
| [R] | `PreySense.Core/Rgb/AcerEcLightingDevice.cs` | 767 | preysense-lighting::{devices, win32_adapters} | WMI session and PSEE readback, replay and rollback tests (`1f66e705`); `WmiEcDiscoverySource` (`1e9df459`) and shared EC physical memory (`f0e71431`) attached in `app_host.rs` (`1d74fbcc`); working tree restores v3.4.8.5 zero per-write sleep (retaining PH16-71 `3×65 ms` static lightbar commits) |
| [R] | `PreySense.Core/Rgb/AcerEcLightingProtocol.cs` | 171 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/AcerHidLightingCapabilities.cs` | 65 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/AcerHidLightingDevice.cs` | 199 | preysense-lighting::devices | Win32 HID opener and sink with batching, brightness and LED count tests (`1f66e705`). |
| [R] | `PreySense.Core/Rgb/AcerHidLightingProtocol.cs` | 94 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [T] | `PreySense.Core/Rgb/AcerLightingPipeClient.cs` | 188 | preysense-lighting::{devices, win32_adapters} | Framing/truncation guards audited (`1f66e705`); `Win32NamedPipeTransport` and `Win32NamedPipeSession` implemented (`1e9df459`; 16 `win32_adapters` tests) and attached in `app_host.rs` (`1d74fbcc`); audit pending |
| [R] | `PreySense.Core/Rgb/AcerLightingTransportGate.cs` | 7 | preysense-lighting::transports | Audited Phase 4 (9c089e33); transport_gate mutex |
| [R] | `PreySense.Core/Rgb/DarfonCoverLogoDevice.cs` | 260 | preysense-lighting::devices | HID header cache, error recovery and session reset tested in the device suite (`1f66e705`). |
| [R] | `PreySense.Core/Rgb/LightingDeviceInfo.cs` | 220 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/LightingTransportSinks.cs` | 450 | preysense-lighting::transports | Audited Phase 4 (9c089e33); recording sinks + helpers |
| [R] | `PreySense.Core/Rgb/ModeKeyLighting.cs` | 109 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/OemLightingController.cs` | 635 | preysense-lighting::devices | Discovery, apply, sink creation and reassertion (`1f66e705`); wired via `LightingHost` (`4a60af07`), Win32 pipe/WMI EC adapters (`1d74fbcc`), resume reassertion (`b03729af`), stall isolation (`5c5f0116`), and working-tree v3.4.8.5 completion-driven zero-sleep per-frame pacing |
| [R] | `PreySense.Core/Rgb/OemUsbLightingDevice.cs` | 322 | preysense-lighting::devices | Per-key HID initialization, batching, mutex backoff and resume tests (`1f66e705`). |
| [R] | `PreySense.Core/Rgb/OemUsbLightingModes.cs` | 199 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/OemUsbLightingProtocol.cs` | 185 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/PreySenseKeyPressSource.cs` | 49 | preysense-lighting::key_hook | Lazy shared feed and fallback source with decoder and reactive engine tests (`1f66e705`). |
| [R] | `PreySense.Core/Services/AsyncChangeSignal.cs` | 26 | preysense-platform::power | Audited Phase 4 (fc901f1c) |
| [T] | `PreySense.Core/Services/CpuUsageMonitor.cs` | 487 | preysense-core::telemetry | Hybrid usage, rebaseline and buffer reuse tests (`008b8a56`); `read_system_cpu_times` (`GetSystemTimes`) wired into `sample_telemetry` (`9922abbc`) |
| [R] | `PreySense.Core/Services/ForegroundWindowEvents.cs` | 41 | preysense-overlay::native / preysense-platform::win32 | Audited Phase 4 (40019059, fc901f1c) |
| [R] | `PreySense.Core/Services/GpuDisplayPolicyGate.cs` | 24 | preysense-gpu::dds | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Services/HardwareOperationGate.cs` | 28 | preysense-platform::power | Audited Phase 4 (fc901f1c) |
| [T] | `PreySense.Core/Services/IHardwareService.cs` | 189 | preysense-contracts::traits | HardwareBackend trait; audit pending |
| [R] | `PreySense.Core/Services/MockHardwareService.cs` | 150 | preysense-core::mock | Audited Phase 4; 1 test in mock.rs + orchestrator tests |
| [T] | `PreySense.Core/Services/RuntimeCapabilityState.cs` | 106 | preysense-contracts::capability | Three capability states plus `TransportHealthTracker` stall isolation wired around live calls and surfaced in `DiagnosticsWindow` (`33c9dd51`, `aaa807cc`) |
| [T] | `PreySense.Core/Services/SystemMemoryMonitor.cs` | 95 | preysense-core::telemetry / preysense-app::services::overlay_bridge | Implemented and tested: `Win32MemoryStatusSource` feeds overlay RAM usage on demand. Hardware validation pending. |
| [T] | `PreySense.Core/Services/TelemetryCollector.cs` | 97 | preysense-core::{telemetry, hardware_runtime} | Implemented and tested: metric-gated `sample_telemetry` for CPU, fans, GPU and battery, with overlay RAM usage in `overlay_bridge`. Hardware validation pending. |
| [T] | `PreySense.Core/Services/TelemetryCoordinator.cs` | 567 | preysense-core::telemetry / preysense-app::services::hardware_owner | Implemented and tested: demand-driven sampling on the hardware owner thread. Hardware validation pending. |
| [T] | `PreySense.Core/Services/TelemetryMetrics.cs` | 72 | preysense-core::telemetry | Audit pending |
| [T] | `PreySense.Core/Services/TemperatureDisplay.cs` | 49 | preysense-app::formatting / preysense-overlay::telemetry | Localized C/F formatting; audit pending |

## PreySense.GpuPower (16 .cs files -> `preysense-gpu`)

| Status | Source File | LOC | Target Crate/Module | Notes |
| :---: | --- | ---: | --- | --- |
| [R] | `PreySense.GpuPower/Core/Policy.cs` | 21 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Runtime.Windows/BootSession.cs` | 19 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Runtime.Windows/WindowsRawRmSession.cs` | 562 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Runtime/RawRmAbi.cs` | 59 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Runtime/RawRmChannel.cs` | 22 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Runtime/RawRmPacket.cs` | 40 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Runtime/RecoveryAcknowledgement.cs` | 4 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Runtime/RecoveryTransitions.cs` | 20 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Runtime/RuntimeClient.cs` | 25 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Runtime/RuntimeControl.cs` | 303 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Runtime/RuntimeCoordinator.cs` | 181 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Runtime/RuntimeRecovery.cs` | 104 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Windows/NativeGpuMetrics.cs` | 154 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Windows/NativeRuntimeTransport.cs` | 391 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Windows/ReadOnlyReader.cs` | 7 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |
| [R] | `PreySense.GpuPower/Windows/WindowsAdapters.cs` | 27 | `preysense-gpu` | Audited Phase 4 (9c089e33); 21/21 tests pass |

## PreySense.Lighting (53 .cs files -> `preysense-lighting`)

| Status | Source File | LOC | Target Crate/Module | Notes |
| :---: | --- | ---: | --- | --- |
| [R] | `PreySense.Lighting/Engine/HardwarePreviewEffects.cs` | 183 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Engine/ILightingTransportSink.cs` | 113 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Engine/PerKeyEffects.cs` | 39 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Engine/PreciseTimer.cs` | 36 | `preysense-platform::frame_timer` and `preysense-app::services::lighting_host` | Rolling deadlines, interruptible high-resolution one-shot waits and a condition variable fallback. Device timing needs physical validation. |
| [R] | `PreySense.Lighting/Engine/ScreenGrid.cs` | 73 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Engine/UnifiedLightingEngine.cs` | 1603 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Engine/WindowsScreenCapture.cs` | 149 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Layout/OemKeyBridge.cs` | 152 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Layout/ThreeZoneLayout.cs` | 84 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Layout/ZoneLayout.cs` | 108 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/ScreenMirrorEffects.cs` | 37 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/SpatialEffects.cs` | 95 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Audio/BeatDetector.cs` | 42 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Audio/DemoAudio.cs` | 47 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Audio/IAudioSpectrum.cs` | 24 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Audio/LoopbackSpectrum.cs` | 92 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Audio/OutputMeter.cs` | 46 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Audio/SpectrumAnalyzer.cs` | 147 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Input/IKeyPressSource.cs` | 10 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Input/SpecialKeys.cs` | 48 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Input/WindowsKeyHook.cs` | 84 | preysense-lighting::key_hook | Low-level hook, bounded event ring and single-owner teardown tests (`1f66e705`). |
| [R] | `PreySense.Lighting/Upstream/Layout/KeyMap.cs` | 58 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Layout/LaptopLayouts.cs` | 149 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Layout/PhysicalLayout.cs` | 91 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Layout/ScanCodes.cs` | 57 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/AnimatedEffects.cs` | 396 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/AnimationStarters.cs` | 74 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Collections/AmbientEffects.cs` | 197 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Collections/CelebrationEffects.cs` | 190 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Collections/HandyEffects.cs` | 146 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Collections/MusicCollection.cs` | 309 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Collections/NatureCollection.cs` | 314 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Collections/PatternEffects.cs` | 259 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Collections/RetroEffects.cs` | 375 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Collections/SciFiEffects.cs` | 278 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Collections/SpaceEffects.cs` | 265 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Collections/TypingCollection.cs` | 272 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/EffectKit.cs` | 130 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/EffectMath.cs` | 65 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Effects.cs` | 343 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Frame.cs` | 22 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/IEffect.cs` | 87 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/KeyAnimation.cs` | 339 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/LedCurve.cs` | 28 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/MoreZoneEffects.cs` | 209 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/NitroEffects.cs` | 463 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/Rgb.cs` | 63 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/StartupShow.cs` | 98 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Lighting/TypingEffects.cs` | 273 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Profiles/AnimationStore.cs` | 102 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Profiles/Profile.cs` | 97 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Profiles/ProfileStore.cs` | 92 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
| [R] | `PreySense.Lighting/Upstream/Profiles/SharedAnimations.cs` | 112 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |

## PreySense.Overlay (18 .cs files -> `preysense-overlay`)

| Status | Source File | LOC | Target Crate/Module | Notes |
| :---: | --- | ---: | --- | --- |
| [R] | `PreySense.Overlay/AppConfig.cs` | 52 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/CpuThrottleReasonText.cs` | 40 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/EtwFpsMonitor.cs` | 482 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/GpuThrottleReasonText.cs` | 46 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/GraphicsExtensions.cs` | 28 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/HardwareControl.cs` | 90 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/HardwareOverlay.cs` | 408 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/HardwareOverlay.Foreground.cs` | 77 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/HardwareOverlay.Graphs.cs` | 191 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/HardwareOverlay.Layout.cs` | 354 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/HardwareOverlay.Lifecycle.cs` | 180 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/HardwareOverlay.PositionAndStyle.cs` | 226 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/HardwareOverlay.Rendering.cs` | 346 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/HardwareOverlayManager.cs` | 76 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/NativeMethods.cs` | 86 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/OsdNativeForm.cs` | 252 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/TelemetryGraphValue.cs` | 23 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |
| [R] | `PreySense.Overlay/TelemetryText.cs` | 15 | `preysense-overlay` | Audited Phase 4 (40019059); 23/23 tests pass |

## PreySense.Frontend (150 .cs files -> `preysense-ui / preysense-app / preysense-i18n`)

| Status | Source File | LOC | Target Crate/Module | Notes |
| :---: | --- | ---: | --- | --- |
| [~] | `PreySense.Frontend/App.xaml.cs` | 426 | preysense-app::{app_host, main} | Startup, tray, session restoration, automatic update scheduling and session-ending messages are wired. Check termination timing on Windows. |
| [T] | `PreySense.Frontend/AssemblyInfo.cs` | 9 | preysense-app/build.rs | Embeds single-source `APP_VERSION` `4.0.0` (`c37aa0a6`, `20f6eb43`), file version `4.0.0.0`, manifest and icon |
| [R] | `PreySense.Frontend/Controls/ColorSwatchPicker.xaml.cs` | 77 | preysense-ui::controls::color_picker | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/ColorWheelControl.cs` | 297 | preysense-ui::controls::color_picker | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/CpuPowerLimitSliderRow.cs` | 75 | preysense-ui::controls::settings | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/GameArtworkFrame.cs` | 50 | preysense-ui::controls::game_card | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/GameRowScrollViewer.cs` | 84 | preysense-ui::controls::game_card | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/LabeledTabSwitcher.cs` | 106 | preysense-ui::controls::tabs | Audited Phase 4 (fc901f1c) |
| [~] | `PreySense.Frontend/Controls/Lighting/AnimationEditorPanel.xaml.cs` | 1376 | preysense-app::views_hw::keyboard | Integrated tab/actions in keyboard.rs [R]; standalone reusable panel not extracted in preysense-ui |
| [~] | `PreySense.Frontend/Controls/Lighting/ColorEditorPanel.xaml.cs` | 425 | preysense-app::views_hw::keyboard | Integrated color wheel/swatches in keyboard.rs [R]; standalone panel not extracted |
| [T] | `PreySense.Frontend/Controls/Lighting/ContinuousHeliosLightBarArtwork.cs` | 178 | preysense-app::views_hw::light_bar_artwork | Cached SVG layers, scanline precision, LED geometry and software drawing tests (`5de3f521`). |
| [~] | `PreySense.Frontend/Controls/Lighting/EffectGalleryPanel.xaml.cs` | 555 | preysense-app::views_hw::keyboard | Lazy Effect Gallery tab in keyboard.rs [R]; standalone panel not extracted |
| [T] | `PreySense.Frontend/Controls/Lighting/EffectThumbnailControl.cs` | 187 | preysense-app::views_hw::effect_thumbnail | Implemented and tested: lazy effect state and bounded raster cache, used by `views_hw::keyboard`. |
| [T] | `PreySense.Frontend/Controls/Lighting/LightingStudioModels.cs` | 495 | preysense-app::{lighting_editor_state, lighting_device_state} | Unit-tested; cross-account audit pending |
| [T] | `PreySense.Frontend/Controls/Lighting/LocalLightingEditorHost.cs` | 795 | preysense-config::lighting_doc / preysense-lighting::doc_bridge / preysense-app::app_host | Implemented: favorites, swatches and animation commit/import/export are routed through `app_host.rs` to `lighting.json`. |
| [T] | `PreySense.Frontend/Controls/Lighting/SecondaryDevicePreview.cs` | 1078 | preysense-app::views_hw::secondary_device_preview | Keyboard tabs use the preview. Tests cover hit testing, synced frames, cached drawing and release on hide (`5de3f521`). |
| [R] | `PreySense.Frontend/Controls/NativeFanStageGraph.cs` | 460 | preysense-ui::controls::fan_curve | Audited Phase 4 (fc901f1c); 3 tests |
| [R] | `PreySense.Frontend/Controls/PortraitGameCard.xaml.cs` | 137 | preysense-ui::controls::game_card | Audited Phase 4 (fc901f1c); 3 tests |
| [R] | `PreySense.Frontend/Controls/RectangularSwitch.cs` | 47 | preysense-ui::controls::settings | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/RgbKeyboardLayout.cs` | 1342 | preysense-ui::controls::keyboard | Audited Phase 4 (fc901f1c); 2 tests |
| [R] | `PreySense.Frontend/Controls/SettingActionRow.xaml.cs` | 70 | preysense-ui::controls::settings | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/SettingDropdownRow.xaml.cs` | 133 | preysense-ui::controls::settings | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/SettingProgressIndicator.xaml.cs` | 58 | preysense-ui::controls::settings | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/SettingSliderRow.xaml.cs` | 397 | preysense-ui::controls::settings | Audited Phase 4 (fc901f1c); 3 tests |
| [R] | `PreySense.Frontend/Controls/SettingSwitchRow.xaml.cs` | 143 | preysense-ui::controls::settings | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/SettingValueRow.xaml.cs` | 305 | preysense-ui::controls::settings | Audited Phase 4 (fc901f1c) |
| [T] | `PreySense.Frontend/Controls/ThemeChoices.cs` | 103 | preysense-app::theme_choices | 1 test; cross-account audit pending |
| [R] | `PreySense.Frontend/Controls/ThemedIcon.cs` | 109 | preysense-ui::controls::primitives | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/WindowTitleBar.xaml.cs` | 101 | preysense-ui::controls::primitives | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/WpfFanCurveControl.cs` | 814 | preysense-ui::controls::fan_curve | Audited Phase 4 (fc901f1c); 3 tests |
| [R] | `PreySense.Frontend/Localization/Strings.Designer.cs` | 1067 | preysense-i18n | Build-time StringKey enum codegen; 7/7 tests |
| [R] | `PreySense.Frontend/MainWindow.QuickGaming.cs` | 135 | preysense-app::views_hw::quick_gaming | Audited Phase 4 (80006cb0); dwm_bounds.rs (`32318abc`) |
| [T] | `PreySense.Frontend/MainWindow.Visibility.cs` | 471 | preysense-app::{visibility, window_coordinator} | Visibility and coordinator tests cover primary and owned windows. Coordinator audit in `32318abc`. |
| [R] | `PreySense.Frontend/MainWindow.xaml.cs` | 422 | preysense-app::views::dashboard | Audited Phase 4 (220e98bb); 3 tests; `WM_PRINT`/`WM_PRINTCLIENT` rendered via 32-bpp DIB section and `BitBlt` (`86eb80fd`, `ded9925e`, `0eb6e82f`) |
| [R] | `PreySense.Frontend/ModeIconData.cs` | 32 | preysense-ui::icons | Audited Phase 4 (fc901f1c); 4 tests |
| [T] | `PreySense.Frontend/Services/AdapterPowerLimitSliderHelper.cs` | 22 | preysense-app::tuning_view_state | Audit pending |
| [T] | `PreySense.Frontend/Services/ApplicationHotkeys.cs` | 138 | preysense-app::{hotkey_codes, services::hotkey_host} | Five hotkey code tests (`32318abc`); `HotkeyHostSync` wired in `app_host.rs` (`4a60af07`); audit pending |
| [T] | `PreySense.Frontend/Services/AutoHideScope.cs` | 32 | preysense-app::visibility | 2 tests; audit pending |
| [R] | `PreySense.Frontend/Services/BuiltInKeyboardWatcher.cs` | 465 | preysense-app::services::built_in_keyboard_watcher | Implemented and tested: Raw Input classification and wake, routed by `TrayHost` and `app_host.rs`. Hardware validation pending. |
| [T] | `PreySense.Frontend/Services/DashboardNavigationFocus.cs` | 146 | preysense-app::navigation_focus | 1 test; audit pending |
| [R] | `PreySense.Frontend/Services/ExperimentalBuild.cs` | 14 | preysense-app::cli | CLI startup and experimental gating tested in `cli.rs` (`32318abc`). |
| [R] | `PreySense.Frontend/Services/FanWindowTelemetry.cs` | 36 | preysense-app::services::fan_window_telemetry | Visible demand, throttling, readout and concurrent disposal tests (`16fc4e83`); wired in `app_host.rs` (`b31a774a`, `cda3c10a`) |
| [R] | `PreySense.Frontend/Services/FnBrightnessEventFilter.cs` | 19 | preysense-app::slider_debounce | Cross-source brightness echo suppression test (`32318abc`). |
| [R] | `PreySense.Frontend/Services/GameArtworkBitmapCache.cs` | 244 | preysense-app::views_hw::artwork_cache | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Services/GameCardArtworkLoader.cs` | 119 | preysense-app::views_hw::artwork_cache / core::games::artwork | Audited Phase 4 (80006cb0, fc901f1c) |
| [R] | `PreySense.Frontend/Services/GameLaunchWatcher.cs` | 799 | preysense-app::services::game_launch_watcher | Foreground and direct launch detection use the process creation time. Hosted windows resolve the UWP child. On exit, queued foreground events precede a one-time background replacement search. Live UWP verification remains open. |
| [T] | `PreySense.Frontend/Services/GameStoreLabels.cs` | 18 | preysense-app::game_library_view_state | 2 tests; audit pending |
| [T] | `PreySense.Frontend/Services/HidDeviceArrivalWatcher.cs` | 76 | preysense-app::services::hid_arrival_watcher | Interface broadcasts, subscriptions and thread teardown tested; instantiated in `app_host.rs` (`b31a774a`); audit pending |
| [R] | `PreySense.Frontend/Services/KeyboardHook.cs` | 323 | preysense-app::tray_host | Audited Phase 4 (220e98bb, c8685d15); KeyboardHookThread |
| [R] | `PreySense.Frontend/Services/LatestBackgroundWorker.cs` | 53 | preysense-app::services::latest_background_worker | Coalescing, cancellation, drain, panic and reentrant stop tests (`16fc4e83`); backs `LightingHost` (`f9d84f6c`, `4a60af07`) |
| [R] | `PreySense.Frontend/Services/LocalizationService.cs` | 96 | preysense-i18n | 7/7 tests; 7 locales exact key parity |
| [R] | `PreySense.Frontend/Services/ManualModeScheduler.cs` | 114 | preysense-app::manual_mode_scheduler | Cooldown expiry, coalescing and stale request tests (`32318abc`). |
| [R] | `PreySense.Frontend/Services/MarkdownNotesRenderer.cs` | 262 | preysense-app::markdown_notes | Sanitization, tables and UTF-8 boundary tests (`32318abc`). |
| [R] | `PreySense.Frontend/Services/Motion.cs` | 465 | preysense-ui::motion | Audited Phase 4 (fc901f1c); 7 tests |
| [R] | `PreySense.Frontend/Services/NativeWindowBackdrop.cs` | 68 | preysense-ui::window | Audited Phase 4 (fc901f1c); 3 tests |
| [~] | `PreySense.Frontend/Services/OverlayBridge.cs` | 16 | preysense-app::services::overlay_bridge | Startup and resume call `sync_running_state` for an enabled overlay. The HUD is click-through. Appearance owns position and scale. |
| [T] | `PreySense.Frontend/Services/OverlayHotkeyRegistration.cs` | 142 | preysense-app::{services::hotkey_host, tray_host, views_hw::overlay_settings} | `HotkeyHostSync` registers all 9 configured global shortcuts including `Overlay` (`f9d84f6c`; 4 unit tests) on startup in `app_host.rs` (`4a60af07`); audit pending |
| [T] | `PreySense.Frontend/Services/OverlayMetricDisplayConverter.cs` | 25 | preysense-app::{formatting, overlay_settings_state} | Audit pending |
| [T] | `PreySense.Frontend/Services/PopupGlassBackdrop.cs` | 111 | preysense-app::services::popup_glass_backdrop | Desktop Acrylic lifecycle helper ported (`9bb56aa0`, exported `f8dd7119`; 6 unit tests); `refresh_theme` wired in `app_host.rs`, per-popup HWND hooks pending; audit pending |
| [R] | `PreySense.Frontend/Services/PredatorShortcutState.cs` | 114 | preysense-app::hotkey_codes | Tap, chord, deduplication and timestamp tests (`32318abc`). |
| [T] | `PreySense.Frontend/Services/ProcessorPolicyDisplayHelper.cs` | 162 | preysense-app::tuning_view_state | 1 test; audit pending |
| [R] | `PreySense.Frontend/Services/ProductionHardwareService.cs` | 903 | preysense-core::{hardware_runtime, production_adapters} | Implemented and tested offline: runtime safety, lazy adapters, telemetry and fan control. Hardware validation pending. The display return guard defers background NVIDIA access after a game. |
| [R] | `PreySense.Frontend/Services/SearchBoxBehavior.cs` | 33 | preysense-ui::controls::inputs | Audited Phase 4 (fc901f1c) |
| [~] | `PreySense.Frontend/Services/SessionPowerWatcher.cs` | 66 | preysense-app::{tray_host, services::system_events} | Display state gates unattended wake recovery and screen capture. Modern Standby validation remains open. |
| [R] | `PreySense.Frontend/Services/SliderDebounce.cs` | 149 | preysense-app::slider_debounce / preysense-ui::motion | Drag, release, timeout and superseded draft tests (`32318abc`, `fc901f1c`). |
| [T] | `PreySense.Frontend/Services/StartupDiagnostics.cs` | 14 | preysense-app::crash_report | 1 test; audit pending |
| [R] | `PreySense.Frontend/Services/StartupTaskService.cs` | 309 | preysense-app::services::startup_service | Audited Phase 4 (220e98bb); 2 tests; startup_task.rs (`32318abc`) |
| [R] | `PreySense.Frontend/Services/ThemeManager.cs` | 272 | preysense-ui::theme / preysense-config::themes | Audited Phase 4 (fc901f1c, 40019059); 8 tests |
| [R] | `PreySense.Frontend/Services/TranslateConverter.cs` | 23 | preysense-i18n | 7/7 tests; direct typed lookup |
| [R] | `PreySense.Frontend/Services/TranslateExtension.cs` | 38 | preysense-i18n | 7/7 tests; direct typed lookup |
| [~] | `PreySense.Frontend/Services/TrayIconManager.cs` | 258 | preysense-app::tray_host | Two-item tray menu and callbacks are implemented and tested. The hidden top-level system event window forwards `TaskbarCreated` for recovery. |
| [R] | `PreySense.Frontend/Services/TuningCommand.cs` | 94 | preysense-app::cli | Parsing, independent limits and conflict tests (`32318abc`). |
| [R] | `PreySense.Frontend/Services/TuningCommandExecution.cs` | 130 | preysense-app::services::cli_runner | Audited in `c8685d15`; `run_tuning_on_runtime` wired for live `--tune` CLI alongside simulator execution (`c37aa0a6`) |
| [R] | `PreySense.Frontend/Services/UiDebouncer.cs` | 41 | preysense-ui::motion | Audited Phase 4 (fc901f1c) |
| [~] | `PreySense.Frontend/Services/UpdateCheckService.cs` | 959 | preysense-core::updater / app::services::http_client | Scheduled and manual checks, verified downloads and install handoff are wired. Live upgrade pending. |
| [R] | `PreySense.Frontend/Services/WindowSurfaceDiagnostics.cs` | 44 | preysense-app::services::window_surface_diagnostics | Opt-in capture, redaction and nonblocking recording tests (`16fc4e83`). Host calls pending. |
| [R] | `PreySense.Frontend/Services/WindowSystemShadow.cs` | 349 | preysense-app::services::window_system_shadow | DWM helper with work-area clamping and refresh coalescing tests (`16fc4e83`). Host message integration pending. |
| [R] | `PreySense.Frontend/Services/WindowTransition.cs` | 213 | preysense-ui::motion | Audited Phase 4 (fc901f1c); opacity fade cancellation fix on enter-interrupting-exit (`a0ba0a58`) |
| [T] | `PreySense.Frontend/Services/WindowVisibilitySession.cs` | 68 | preysense-app::visibility | 2 tests; audit pending |
| [R] | `PreySense.Frontend/ViewModels/GameCardItem.cs` | 186 | preysense-ui::controls::game_card | Audited Phase 4 (fc901f1c) |
| [T] | `PreySense.Frontend/ViewModels/LightingDeviceEditors.cs` | 42 | preysense-app::lighting_device_state | 1 test; audit pending |
| [R] | `PreySense.Frontend/ViewModels/LightingEditorViewModel.cs` | 760 | preysense-app::lighting_editor_state | Lazy tabs, frame duplication, undo and redo tested in the editor state (`32318abc`). |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.AdapterPowerLimit.cs` | 521 | preysense-app::{app_state, tuning_view_state} | Audit pending; UI in views_hw::mode_settings [R] |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.CpuBoostTuning.cs` | 58 | preysense-app::tuning_view_state | Audit pending |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.CpuThermalLimit.cs` | 28 | preysense-app::tuning_view_state | PROCHOT draft and save semantics tested in the editor (`32318abc`). |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.cs` | 467 | preysense-app::{app_state, dashboard_view_state} | Dirty sections, generation checks and dashboard model tests (`32318abc`). |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.Display.cs` | 580 | preysense-app::app_host / core::display | Manual display previews and automatic internal-panel refresh are wired. External display and Advanced Optimus testing remain open. |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.DisplayTargets.cs` | 171 | preysense-core::display / views_hw::mode_settings | Audited Phase 4 (fc901f1c, 80006cb0) |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.DynamicBarSync.cs` | 24 | preysense-app::views_hw::keyboard | The keyboard editor emits `SetSyncAllBarLeds` and applies the shared LED selection. Physical device check pending. |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.Fans.cs` | 1447 | preysense-app::{fan_editor_state, app_host} | Implemented and tested offline: curve editing, zero RPM, stage boundaries and fan profile application. Hardware validation pending. Startup restore covers only Software curves. |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.GameFavorites.cs` | 26 | preysense-app::game_library_view_state | Favorite ordering tests in the library state (`32318abc`). |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.Games.cs` | 664 | preysense-app::{game_library_view_state, app_host::game_session_tuning} | Activation commits after tuning succeeds. Failed activation restores the baseline, failed edits revert to prior tuning and failed recovery retains the snapshot for retry. Launch and detection update play history even with tuning disabled. Verify game recovery on hardware. |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.GameSessionHelpers.cs` | 52 | preysense-app::{game_session_guard, app_host} | Implemented and tested: session handoff and foreground-hook integration. Hardware validation pending. |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.GameTuning.cs` | 226 | preysense-app::{game_tuning, app_host::game_session_tuning} | Implemented and tested: temporary edits, explicit saves, stale-session rejection and restoration. Hardware validation pending. |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.Gpu.cs` | 1241 | preysense-core::gpu_switch / preysense-app::{services::gpu_worker, app_host} | Implemented and tested offline: DDS, iGPU Only and BIOS MUX switching with confirmation dialogs. Hardware validation pending. |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.GpuBaseline.cs` | 57 | preysense-gpu::{nvml, power_gate} | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.GpuModeIndex.cs` | 17 | preysense-app::views_hw::mode_settings | Audited Phase 4 (80006cb0) |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.GpuPowerCap.cs` | 651 | preysense-gpu::nvpcf / preysense-app::app_host::mode_tuning | Qualified sleeping adapters receive only SET or CLEAR. Natural D0 verification and deferred retry are wired. Live D3 writes remain unverified. |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.GpuProfileTarget.cs` | 10 | preysense-app::views_hw::mode_settings | Audited Phase 4 (80006cb0) |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.KeyboardModeColors.cs` | 117 | preysense-app::{views_hw::lighting_settings, app_host} | Palette reset includes the implicit keyboard follower and shared mode brightness. Hardware validation pending. |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.LcdOverdrive.cs` | 141 | preysense-platform::wmi / views_hw::mode_settings | Audited Phase 4 (fc901f1c, 80006cb0) |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.Lighting.cs` | 1093 | preysense-app::{lighting_editor_state, app_host} | Saved device lighting is reapplied at startup and resume. Hardware validation pending. |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.LightingApply.cs` | 388 | preysense-app::{lighting_editor_state, app_host} | Software effects, saved animations and typing overlays use the lighting host. Hardware validation pending. |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.LightingCover.cs` | 136 | preysense-app::views_hw::keyboard | Cover tab, preview, sinks and `app_host.rs` `CoverLogo` dispatch via `LightingHost` exist (`4a60af07`); full cover topology/editor parity remains |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.LightingDevices.cs` | 870 | preysense-app::{lighting_device_state, app_host} | Implemented: discovery results are pushed to the keyboard view by `sync_lighting_devices_to_view`. Hardware validation pending. |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.LightingDevicesApply.cs` | 385 | preysense-app::{lighting_device_state, app_host} | All-device recovery retries include synchronised devices. Hardware validation pending. |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.LightingDirection.cs` | 35 | preysense-app::lighting_editor_state | Audit pending |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.ModeTuning.cs` | 121 | preysense-app::tuning_view_state | Audit pending |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.PowerModes.cs` | 678 | preysense-app::{app_state, app_host} | Implemented and tested: confirmed mode switches, source preferences, saved tuning and toast. Hardware validation pending. |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.ProcessorPolicy.cs` | 446 | preysense-app::app_host::game_session_tuning / core::cpu::windows_policy | Session.ProcessorPolicySnapshot preserves ownership through restart. Hardware validation pending. |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.QuickTuning.cs` | 538 | preysense-app::tuning_view_state | Audit pending; UI in views_hw::quick_gaming [R] |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.RequestedTuning.cs` | 29 | preysense-app::app_state | Audit pending |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.SecondaryLighting.cs` | 752 | preysense-app::{views_hw::keyboard, lighting_device_state} | Sync uses resolved device modes and the Dynamic Bar supports software effects. Hardware validation pending. |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.Services.cs` | 116 | preysense-app::app_state | Audit pending |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.Session.cs` | 570 | preysense-app::app_host | Session restore runs on the hardware owner. Unattended resume waits for display return. Suspend requests calibration cancellation when active. Hardware validation pending. |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.Telemetry.cs` | 144 | preysense-app::{app_state, dashboard_view_state, app_host} | Implemented: demand-driven telemetry presentation for visible windows and the overlay. Hardware validation pending. |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.Theme.cs` | 15 | preysense-app::{app_state, theme_choices} | Audit pending |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.Tuning.cs` | 81 | preysense-app::tuning_view_state | Audit pending |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.TuningApply.cs` | 301 | preysense-app::{tuning_view_state, app_host::mode_tuning} | Implemented and tested: saved mode tuning on switch and launch. Hardware validation pending. Resume does not reapply it. |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.TuningCalibration.cs` | 246 | preysense-app::tuning_view_state | Audit pending |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.UsbCharging.cs` | 44 | preysense-app::views_hw::mode_settings / core::battery | Audited Phase 4 (80006cb0, fc901f1c) |
| [R] | `PreySense.Frontend/Views/BatteryWindow.xaml.cs` | 407 | preysense-app::views::battery_window | Audited Phase 4 (220e98bb) |
| [R] | `PreySense.Frontend/Views/CustomModalDialog.xaml.cs` | 150 | preysense-app::views::custom_modal | Audited Phase 4 (220e98bb) |
| [R] | `PreySense.Frontend/Views/CustomThemeWindow.xaml.cs` | 66 | preysense-app::views::custom_theme | Audited Phase 4 (220e98bb) |
| [R] | `PreySense.Frontend/Views/DiagnosticsWindow.xaml.cs` | 781 | preysense-app::views::diagnostics_window | View audited in `220e98bb` and `c8685d15`; host surfaces `TransportHealthTracker` lane states and stall warnings (`aaa807cc`) |
| [R] | `PreySense.Frontend/Views/FanCurveWindow.Firmware.cs` | 309 | preysense-app::views_hw::fan_curve | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/FanCurveWindow.xaml.cs` | 876 | preysense-app::views_hw::fan_curve | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/FanSettingsWindow.xaml.cs` | 20 | preysense-app::views_hw::fan_settings | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/GameConfigWindow.xaml.cs` | 854 | preysense-app::views_hw::game_config | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/GameDiscoveryDialog.Presentation.cs` | 16 | preysense-app::views_hw::game_discovery | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/GameDiscoveryDialog.xaml.cs` | 288 | preysense-app::views_hw::game_discovery | Audited Phase 4 (80006cb0) |
| [T] | `PreySense.Frontend/Views/GamesLibraryViewport.cs` | 27 | preysense-app::game_library_view_state | 2 tests; UI in views_hw::games [R] |
| [R] | `PreySense.Frontend/Views/GamesWindow.xaml.cs` | 559 | preysense-app::views_hw::games | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/HotkeysWindow.xaml.cs` | 214 | preysense-app::views::hotkeys | Audited Phase 4 (220e98bb, c8685d15) |
| [R] | `PreySense.Frontend/Views/KeyboardWindow.xaml.cs` | 1035 | preysense-app::views_hw::keyboard | Audited Phase 4 (80006cb0) |
| [T] | `PreySense.Frontend/Views/LauncherRowViewport.cs` | 25 | preysense-app::game_library_view_state | 2 tests; UI in views_hw::quick_gaming [R] |
| [R] | `PreySense.Frontend/Views/LightingSettingsWindow.xaml.cs` | 35 | preysense-app::views_hw::lighting_settings | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/MetricsWindow.Power.cs` | 126 | preysense-app::views_hw::metrics | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/MetricsWindow.xaml.cs` | 482 | preysense-app::views_hw::metrics | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/ModeSettingsWindow.CpuThermalLimit.cs` | 160 | preysense-app::views_hw::mode_settings | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/ModeSettingsWindow.xaml.cs` | 946 | preysense-app::views_hw::mode_settings | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/ModeToastWindow.xaml.cs` | 191 | preysense-app::views::mode_toast | Implemented and tested: `ModeToastLayeredHost` shows confirmed mode changes. Hardware validation pending. |
| [R] | `PreySense.Frontend/Views/NativeEcStageEditorWindow.xaml.cs` | 368 | preysense-app::views_hw::native_ec_stage_editor | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/OverlaySettingsWindow.xaml.cs` | 269 | preysense-app::views_hw::overlay_settings | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/PersonalizationWindow.xaml.cs` | 165 | preysense-app::views::personalization | Base view audited (`220e98bb`, `c8685d15`); live 4-state `0x06` boot toggle (`aaa807cc`, `f0e71431`) and SMBIOS Type 172 `>= 2.96` / ESP-gated custom boot logo (`6f7b8423`, `5e890da2`) wired in `app_host.rs` |
| [R] | `PreySense.Frontend/Views/QuickGamingWindow.Controller.cs` | 160 | preysense-app::views_hw::quick_gaming | Audited Phase 4 (80006cb0); controller_poll.rs [R] |
| [R] | `PreySense.Frontend/Views/QuickGamingWindow.xaml.cs` | 933 | preysense-app::views_hw::quick_gaming | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/SettingsWindow.xaml.cs` | 190 | preysense-app::views::settings | Audited Phase 4 (220e98bb) |
| [R] | `PreySense.Frontend/Views/TuningSettingsWindow.xaml.cs` | 20 | preysense-app::views_hw::tuning_settings | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/UpdateWindow.xaml.cs` | 241 | preysense-app::views::update_window | Audited Phase 4 (220e98bb) |

## Window XAML Surfaces (23 windows/dialogs)

| Status | XAML Surface | LOC | Target View Module | Automation / Accessibility | Notes |
| :---: | --- | ---: | --- | --- | --- |
| [R] | `PreySense.Frontend/MainWindow.xaml` | 507 | `preysense-app` | UIA pending | Audited (220e98bb); wired in app_host.rs |
| [R] | `PreySense.Frontend/Views/BatteryWindow.xaml` | 98 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/CustomModalDialog.xaml` | 107 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/CustomThemeWindow.xaml` | 85 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/DiagnosticsWindow.xaml` | 373 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/FanCurveWindow.xaml` | 186 | `preysense-app` | UIA pending | Audited (80006cb0); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/FanSettingsWindow.xaml` | 32 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/GameConfigWindow.xaml` | 389 | `preysense-app` | UIA pending | Audited (80006cb0); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/GameDiscoveryDialog.xaml` | 153 | `preysense-app` | UIA pending | Audited (80006cb0); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/GamesWindow.xaml` | 254 | `preysense-app` | UIA pending | Audited (80006cb0); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/HotkeysWindow.xaml` | 95 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/KeyboardWindow.xaml` | 890 | `preysense-app` | UIA pending | Audited (80006cb0); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/LightingSettingsWindow.xaml` | 99 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/MetricsWindow.xaml` | 222 | `preysense-app` | UIA pending | Audited (80006cb0); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/ModeSettingsWindow.xaml` | 390 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/ModeToastWindow.xaml` | 44 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/NativeEcStageEditorWindow.xaml` | 206 | `preysense-app` | UIA pending | Audited (80006cb0); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/OverlaySettingsWindow.xaml` | 132 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/PersonalizationWindow.xaml` | 124 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/QuickGamingWindow.xaml` | 329 | `preysense-app` | UIA pending | Audited (80006cb0); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/SettingsWindow.xaml` | 127 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/TuningSettingsWindow.xaml` | 97 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |
| [R] | `PreySense.Frontend/Views/UpdateWindow.xaml` | 126 | `preysense-app` | UIA pending | Audited (220e98bb/c8685d15); lazy host slot in `WindowHostManager` |

## Shared Control / Style / Theme / App XAML (25 files)

| Status | XAML File | LOC | Target | Notes |
| :---: | --- | ---: | --- | --- |
| [T] | `PreySense.Frontend/App.xaml` | 28 | preysense-app::{app_host, main} | Lazy native shell with 10 standard and 13 hardware views. Host startup tests check for zero idle graphics allocations. |
| [R] | `PreySense.Frontend/Controls/ColorSwatchPicker.xaml` | 69 | preysense-ui::controls | Audited Phase 4 (fc901f1c) |
| [~] | `PreySense.Frontend/Controls/Lighting/AnimationEditorPanel.xaml` | 615 | preysense-app::views_hw::keyboard | Integrated tab in keyboard.rs [R]; standalone panel not extracted in preysense-ui |
| [~] | `PreySense.Frontend/Controls/Lighting/ColorEditorPanel.xaml` | 302 | preysense-app::views_hw::keyboard | Integrated controls in keyboard.rs [R]; standalone panel not extracted |
| [~] | `PreySense.Frontend/Controls/Lighting/EffectGalleryPanel.xaml` | 191 | preysense-app::views_hw::keyboard | Integrated lazy tab in keyboard.rs [R]; standalone panel not extracted |
| [R] | `PreySense.Frontend/Controls/PortraitGameCard.xaml` | 200 | preysense-ui::controls | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/SettingActionRow.xaml` | 36 | preysense-ui::controls | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/SettingDropdownRow.xaml` | 79 | preysense-ui::controls | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/SettingProgressIndicator.xaml` | 31 | preysense-ui::controls | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/SettingSliderRow.xaml` | 114 | preysense-ui::controls | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/SettingSwitchRow.xaml` | 61 | preysense-ui::controls | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/SettingValueRow.xaml` | 55 | preysense-ui::controls | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Controls/WindowTitleBar.xaml` | 39 | preysense-ui::controls | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Styles/Colors.xaml` | 106 | preysense-ui::{theme, controls} | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Styles/Controls.xaml` | 1840 | preysense-ui::{theme, controls} | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Styles/LucideIcons.xaml` | 78 | preysense-ui::icons | Compile-time SVG vector codegen in preysense-ui/build.rs; audited (fc901f1c) |
| [R] | `PreySense.Frontend/Styles/Spacing.xaml` | 11 | preysense-ui::{theme, controls} | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Styles/Typography.xaml` | 69 | preysense-ui::{theme, controls} | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Themes/Ember.xaml` | 16 | preysense-ui::theme / preysense-config::themes | Audited Phase 4 (fc901f1c, 40019059) |
| [R] | `PreySense.Frontend/Themes/Forest.xaml` | 16 | preysense-ui::theme / preysense-config::themes | Audited Phase 4 (fc901f1c, 40019059) |
| [R] | `PreySense.Frontend/Themes/Graphite.xaml` | 16 | preysense-ui::theme / preysense-config::themes | Audited Phase 4 (fc901f1c, 40019059) |
| [R] | `PreySense.Frontend/Themes/Midnight.xaml` | 16 | preysense-ui::theme / preysense-config::themes | Audited Phase 4 (fc901f1c, 40019059) |
| [R] | `PreySense.Frontend/Themes/Obsidian.xaml` | 16 | preysense-ui::theme / preysense-config::themes | Audited Phase 4 (fc901f1c, 40019059) |
| [R] | `PreySense.Frontend/Themes/OledBlack.xaml` | 16 | preysense-ui::theme / preysense-config::themes | Audited Phase 4 (fc901f1c, 40019059) |
| [R] | `PreySense.Frontend/Themes/Paper.xaml` | 16 | preysense-ui::theme / preysense-config::themes | Audited Phase 4 (fc901f1c, 40019059) |

## Localization RESX (7 locales -> `preysense-i18n`)

Counts reflect the `1058+` baseline across all 7 locales; exact final key count is pending verification after the active i18n update completes.

| Status | File | Keys |
| :---: | --- | ---: |
| [R] | `PreySense.Frontend/Localization/Strings.es-ES.resx` | 1058+ |
| [R] | `PreySense.Frontend/Localization/Strings.fr-FR.resx` | 1058+ |
| [R] | `PreySense.Frontend/Localization/Strings.hi-IN.resx` | 1058+ |
| [R] | `PreySense.Frontend/Localization/Strings.resx` | 1058+ |
| [R] | `PreySense.Frontend/Localization/Strings.tr-TR.resx` | 1058+ |
| [R] | `PreySense.Frontend/Localization/Strings.zh-CN.resx` | 1058+ |
| [R] | `PreySense.Frontend/Localization/Strings.zh-TW.resx` | 1058+ |

## Embedded & Canonical Assets

| Status | Asset | Bytes | Target | Rule |
| :---: | --- | ---: | --- | --- |
| [T] | `PreySense.Core/Resources/HardwareDefinitions.json` | 5075 | build-time embed/codegen | Byte-for-byte / canonical source |
| [T] | `PreySense.Core/Resources/PreySenseDriver.sys` | 50216 | build-time embed/codegen | Byte-for-byte / canonical source |
| [T] | `PreySense.Core/Resources/Rgb/OemUsbKeyboardLayouts.json.gz` | 5782 | build-time embed/codegen | Byte-for-byte / canonical source |
| [T] | `PreySense.Frontend/appicon.ico` | 79740 | build-time embed/codegen | Byte-for-byte / canonical source |
| [T] | `PreySense.Frontend/Assets/predator_neo_logo.svg` | 382 | build-time embed/codegen | Byte-for-byte / canonical source |
| [T] | `PreySense.Frontend/Styles/LucideIcons.xaml` | 20139 | build-time embed/codegen | Byte-for-byte / canonical source |
| [R] | `preysense.schema.json` | 38647 | preysense-config::json_schema | Root asset remains v4. `preysense.v5.schema.json` in the config crate has generator equality, validation and calibration tests (`660343d4`). |

## Hardware Compatibility Inventory (25 systems)

| Status | Model | Board / EC | Current Status | Notes |
| :---: | --- | --- | --- | --- |
| [T] | Predator PHN16S-71 | FTYPE_ARX / ZBJ-KQ / 1.08 | `production_verified` | Deterministic: FactoryFanReference, HardwareSimulator::Phn16s71, runtime_integration, coordinator, diagnostics; live HW not run |
| [T] | Predator PHN16-73 | Macan_ARX / ZBJ-ACD / 1.08 | `newly_production_qualifiable` | Deterministic: MacanFanReference, read_macan_live_table, coordinator, adapter_power_limit, diagnostics; live HW not run |
| [T] | Predator PH16-73 | Emira_ARX / ZPC / 1.05 | `physical_turbo_ac_fans_and_barrel_actp_230_330` | Deterministic: ZpcFanReference, ZpcFanAdapter, zpc_validation, HardwareSimulator::Ph1673, diagnostics; live HW not run |
| [T] | Predator PH18-73 | Vantage_ARX / ZPD / 1.09 | `firmware_qualified_with_physical_baseline` | Deterministic: ZpdFanReference, FanHardwareProfileRegistry, coordinator, adapter_power_limit; live HW not run |
| [T] | Predator PHN16-71 | Compass_RTX / ZGRJ / 1.05 | `production_verified_native_tables` | Deterministic: CompassFanReference, CompassFanAdapter, ZgrjSoftwareFanController, compass_validation; live HW not run |
| [T] | Predator PHN16-72 | EQE_RTX (SMBIOS) / Compal JH63T / JH83T (EC) / 1.15 (EnE-NMND---- / KaFAN_HEADJH63T; XRAM 0xF750 selects JH63T/JH83T) | `firmware_qualified_direct_factory_boost` | Deterministic: Phn1672FanReference, CompalFanAdapter, supports_rom_boost in coordinator tests; live HW not run |
| [T] | Predator PH16-72 | eTron_RTX / ZGWB-E / 1.05 | `firmware_qualified_direct_factory_boost` | Deterministic: EtronFanReference, EtronFanAdapter, DirectEcFanBoostController in coordinator tests; live HW not run |
| [T] | Predator PH16-71 | Discovery_RTX / 1.06 (ZGRB-E) | `firmware_qualified_native_fans_and_actp` | Deterministic: DiscoveryFanReference, DiscoveryFanAdapter, adapter_power_limit tests; live HW not run |
| [ ] | Predator PT14-52T | ZPS (Quanta) / Unextracted | `blocked_protected_sfx` | Safety gate verified in `compatibility_inventory_parity.rs` (no native fan/ACTP promotion); blocked protected SFX / unextracted, live HW not run |
| [ ] | Predator PH315-54 | Compal GH53G / GH73G / GH57G / Unversioned (Compal 8051) | `wmi_only_legacy_compal` | Safety gate verified in `compatibility_inventory_parity.rs` (no native fan/ACTP promotion); legacy WMI-only Compal, live HW not run |
| [ ] | Predator PH315-53 | Compal FH53M / GH53M / ENE Haru | `wmi_only_legacy_ene` | Safety gate verified in `compatibility_inventory_parity.rs` (no native fan/ACTP promotion); legacy WMI-only ENE, live HW not run |
| [ ] | Predator PH315-52 | Acer Covini CFLH Non-DSx / ITE EC-V14.0 (legacy) | `wmi_only_legacy_quanta` | Safety gate verified in `compatibility_inventory_parity.rs` (no native fan/ACTP promotion); legacy WMI-only Quanta, live HW not run |
| [T] | Nitro ANV16-41 | Compal JH6FH / Unversioned string (JH6FH) | `actp_verified_wmi_fans` | Deterministic: Compal ProjectHook profile in `adapter_power_limit` and `compatibility_inventory_parity.rs`; live HW not run |
| [T] | Nitro ANV15-51 | Quanta Nitro (ZYQ / ZYP) / Unextracted | `actp_verified_wmi_fans` | Deterministic: Quanta Nitro ACTP profile in `adapter_power_limit` and `compatibility_inventory_parity.rs`; live HW not run |
| [T] | Nitro ANV15-41 | Quanta Nitro / Unextracted | `actp_verified_wmi_fans` | Deterministic: `compatibility_inventory_parity.rs` verifies inventory tier, ACTP register, presets, write gates and no native fan promotion; live HW not run |
| [T] | Nitro ANV15-52 | Quanta Nitro / Unextracted | `actp_verified_wmi_fans` | Deterministic: `compatibility_inventory_parity.rs` verifies inventory tier, ACTP register, presets, write gates and no native fan promotion; live HW not run |
| [T] | Nitro ANV15-42 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Deterministic: `compatibility_inventory_parity.rs` verifies inventory tier, ACTP register, presets, write gates and no native fan promotion; live HW not run |
| [T] | Nitro ANV15-A31 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Deterministic: `compatibility_inventory_parity.rs` verifies inventory tier, ACTP register, presets, write gates and no native fan promotion; live HW not run |
| [T] | Nitro ANV16S-41 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Deterministic: `compatibility_inventory_parity.rs` verifies inventory tier, ACTP register, presets, write gates and no native fan promotion; live HW not run |
| [T] | Nitro ANV16S-61 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Deterministic: `compatibility_inventory_parity.rs` verifies inventory tier, ACTP register, presets, write gates and no native fan promotion; live HW not run |
| [T] | Predator PHN16S-I51 | FPACE_PTB / 1.02 | `b002_mmio_and_erm4_verified_wmi_fans` | Deterministic: Panther Lake recognize_platform, B002 MCHBAR, ERAM byte guard tests (eram.rs, runtime_integration.rs); live HW not run |
| [T] | Nitro ANV16-72 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Deterministic: `compatibility_inventory_parity.rs` verifies inventory tier, ACTP register, presets, write gates and no native fan promotion; live HW not run |
| [T] | Nitro ANV16-61 | Compal ProjectHook / Unextracted | `actp_static_wmi_fans` | Deterministic: `compatibility_inventory_parity.rs` verifies inventory tier, ProjectHook register, presets, write gates and no native fan promotion; live HW not run |
| [ ] | Nitro ANV16-42 | Compal ProjectHook / Unextracted | `unverified_candidate` | Safety gate verified in `compatibility_inventory_parity.rs` (no native fan/ACTP promotion); unverified candidate, live HW not run |
| [T] | Predator PT314-51s | Clubman_TLM / GH47H (Compal EC) / 1.08 | `firmware_qualified_direct_factory_boost` | Deterministic: ClubmanFanReference, CompalFanAdapter, supports_rom_boost in coordinator tests; live HW not run |

## Reference Test Suite (223 .cs files)

| Status | Test File | LOC | Rust Test Target |
| :---: | --- | ---: | --- |
| [~] | `PreySense.Tests/AcerEcHidBacklightTests.cs` | 108 | `devices_and_key_hook_tests.rs` and `lighting_parity_extended.rs` (`a0ba0a58`) cover set/get, encoding and PHN16-73 status replies. The physical channel probe stays out of this suite. |
| [R] | `PreySense.Tests/AcerEcLightingCapabilitiesTests.cs` | 36 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/AcerEcLightingProtocolTests.cs` | 141 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/AcerHidLightingCapabilitiesTests.cs` | 29 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/AcerHidLightingProtocolTests.cs` | 46 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/AcerLightingPipeClientTests.cs` | 55 | `lighting_tests.rs` and `devices_and_key_hook_tests.rs` cover framing, truncation, oversized chunks and identity checks. |
| [R] | `PreySense.Tests/AdapterPowerLimitDiagnosticsInitTests.cs` | 384 | preysense-core::cpu::adapter_power_limit tests |
| [ ] | `PreySense.Tests/AdapterPowerLimitHardwareTests.cs` | 72 | Live HW test not run (offline register read/apply/restore/abort subset in `preysense-core/tests/reference_parity.rs`, `aad04d75`) |
| [R] | `PreySense.Tests/AdapterPowerLimitTests.cs` | 744 | preysense-core::cpu::adapter_power_limit tests |
| [ ] | `PreySense.Tests/AdvancedOptimusGameHardwareTests.cs` | 74 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [~] | `PreySense.Tests/AllDeviceModeLightingTests.cs` | 294 | `reference_parity.rs`, `lighting_parity_extended.rs` and `app_host.rs` follow-mode tests cover persistence, catalogs and restore timing. Synced-device restore awaits live validation. |
| [R] | `PreySense.Tests/AppLoggerTests.cs` | 243 | preysense-config/tests/config_suite.rs + app::services::app_logger |
| [R] | `PreySense.Tests/AutomaticDriverTuningTests.cs` | 261 | preysense-driver::msr / peci unit tests |
| [R] | `PreySense.Tests/BatteryCalibrationTests.cs` | 537 | preysense-core::battery unit tests + runtime_integration.rs |
| [R] | `PreySense.Tests/BatteryControlTests.cs` | 75 | preysense-core::battery unit tests + runtime_integration.rs |
| [R] | `PreySense.Tests/BatteryPowerTelemetryTests.cs` | 298 | preysense-core::battery unit tests + runtime_integration.rs |
| [R] | `PreySense.Tests/BatteryWindowTests.cs` | 238 | preysense-app::views::battery_window + views::tests |
| [~] | `PreySense.Tests/BugFixAndOptimizationRegressionTests.cs` | 314 | Partial coverage across `fan_hot_path_and_regressions.rs` (`a0ba0a58`) and audited crate regression tests; no single 1:1 suite |
| [~] | `PreySense.Tests/BuiltInKeyboardWakeTests.cs` | 268 | `built_in_keyboard_watcher.rs` and `keyboard_activity.rs` cover classification, isolation and wake. Host routing exists; a cross-hook integration test remains. |
| [~] | `PreySense.Tests/ChiconySpecialKeyTests.cs` | 55 | `hid.rs` and `turbo_key_watcher.rs` cover paths, capabilities and report edges. The complete PID and invalid-report matrix remains. |
| [R] | `PreySense.Tests/ClubmanFanReferenceTests.cs` | 65 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/ClubmanPlatformCapabilitiesTests.cs` | 142 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/ClubmanRgbProtocolTests.cs` | 498 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/ColorSwatchPickerTests.cs` | 234 | preysense-ui::controls::* / views_hw::keyboard tests |
| [T] | `PreySense.Tests/CompassFanCaptureTests.cs` | 152 | preysense-core::diagnostics unit tests (audit pending) |
| [R] | `PreySense.Tests/CompassFanControllerTests.cs` | 177 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/CompassFanReferenceTests.cs` | 171 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/CompressedLightingResourceTests.cs` | 24 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/ConfigurationJsonUsabilityTests.cs` | 275 | preysense-config/tests/config_suite.rs |
| [R] | `PreySense.Tests/ConfigurationPersistenceHardeningTests.cs` | 335 | preysense-config/tests/config_suite.rs |
| [R] | `PreySense.Tests/ConfigurationServiceTests.cs` | 336 | preysense-config/tests/config_suite.rs |
| [R] | `PreySense.Tests/CpuAdvancedTuningTests.cs` | 63 | preysense-driver::msr / peci unit tests |
| [T] | `PreySense.Tests/CpuBoostTuningSwitchTests.cs` | 86 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [R] | `PreySense.Tests/CpuPowerLimitControllerTests.cs` | 510 | preysense-driver::msr / peci unit tests |
| [R] | `PreySense.Tests/CpuProchotReadbackTests.cs` | 130 | preysense-driver::msr / peci unit tests |
| [R] | `PreySense.Tests/CpuTelemetryReaderTests.cs` | 386 | preysense-driver::msr / peci unit tests |
| [R] | `PreySense.Tests/CpuThermalLimitControllerTests.cs` | 173 | preysense-driver::msr / peci unit tests |
| [T] | `PreySense.Tests/CpuUsageMonitorTests.cs` | 311 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [T] | `PreySense.Tests/DashboardNavigationFocusTests.cs` | 120 | preysense-app unit tests (state/helper audit pending) |
| [R] | `PreySense.Tests/DdsAndGpuModeTests.cs` | 311 | preysense-gpu unit tests |
| [R] | `PreySense.Tests/DiscoveryFanReferenceTests.cs` | 191 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/DisplayTargetingBaselineTests.cs` | 170 | preysense-core::display / platform::wmi / runtime_integration.rs |
| [R] | `PreySense.Tests/DriverFactoryCalibrationTests.cs` | 298 | preysense-driver::msr / peci unit tests |
| [T] | `PreySense.Tests/EcDiagnosticsReaderTests.cs` | 315 | preysense-core::diagnostics unit tests (audit pending) |
| [T] | `PreySense.Tests/EcPowerInletTelemetrySelectionTests.cs` | 250 | preysense-core::diagnostics unit tests (audit pending) |
| [ ] | `PreySense.Tests/EcTemperatureComparisonHardwareTests.cs` | 55 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [T] | `PreySense.Tests/EcThermalTelemetrySelectionTests.cs` | 146 | preysense-core::diagnostics unit tests (audit pending) |
| [T] | `PreySense.Tests/EnekRgbSelectionTests.cs` | 170 | `lighting_tests.rs`, `devices_and_key_hook_tests.rs` and `lighting_parity_extended.rs` (`a0ba0a58`) cover split targets, legacy fallback, ambiguous/malformed rejection and feature caps |
| [T] | `PreySense.Tests/EnekStaticBatchTests.cs` | 40 | `lighting_tests.rs`, device suite and `lighting_parity_extended.rs` (`a0ba0a58`) cover uniform/mixed masks and mixed-batch failure reopen/replay |
| [R] | `PreySense.Tests/EventAndSimpleFanTests.cs` | 134 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [T] | `PreySense.Tests/ExperimentalDiagnosticRoutingTests.cs` | 27 | preysense-core::diagnostics unit tests (audit pending) |
| [R] | `PreySense.Tests/ExtendedLightingEditorTests.cs` | 576 | preysense-ui::controls::* / views_hw::keyboard tests |
| [R] | `PreySense.Tests/FactoryBoostTests.cs` | 267 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FactoryFanReferenceTests.cs` | 73 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FallbackPolicyTests.cs` | 56 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanBoostEditorTests.cs` | 35 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanControlCoordinatorTests.cs` | 150 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [ ] | `PreySense.Tests/FanControlSanityHardwareTests.cs` | 276 | Live HW test not run (offline simulator table checks in `preysense-core/tests/reference_parity.rs`, `aad04d75`) |
| [R] | `PreySense.Tests/FanCurveAutonomyTests.cs` | 72 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanCurveFollowerTests.cs` | 456 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanCurveMathParityTests.cs` | 37 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanCurveRestrictionRemovalTests.cs` | 81 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanCurveStorageTests.cs` | 306 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanDefaultRequestTests.cs` | 71 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanHardwareAdaptersTests.cs` | 63 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanHardwareProfileRegistryTests.cs` | 93 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [T] | `PreySense.Tests/FanHotPathLatencyTests.cs` | 552 | `preysense-core/tests/reference_parity.rs` (`aad04d75`) and `fan_hot_path_and_regressions.rs` (`a0ba0a58`) cover redundant write suppression, readback invalidation, takeover reentry, stage-11 ordering and hysteresis |
| [R] | `PreySense.Tests/FanMaxRpmTests.cs` | 79 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanModeRuntimeTests.cs` | 1130 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanReferenceResolverTests.cs` | 313 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanWindowTelemetryTests.cs` | 64 | `services/fan_window_telemetry.rs` covers demand, visibility, zero RPM, missing readings and concurrent disposal (`16fc4e83`). |
| [R] | `PreySense.Tests/FanZeroRpmAnchorTests.cs` | 622 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FirmwareStageEditorTests.cs` | 936 | preysense-app::views_hw::native_ec_stage_editor tests |
| [T] | `PreySense.Tests/FnBrightnessStepTests.cs` | 75 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/ForegroundShortcutTests.cs` | 159 | preysense-app unit tests (state/helper audit pending) |
| [R] | `PreySense.Tests/GameFanInheritanceTests.cs` | 597 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/GameModeTests.cs` | 58 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/GameProcessorPolicyTests.cs` | 1596 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/Games/ExclusiveGameSessionTests.cs` | 474 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/Games/GameArtworkServiceTests.cs` | 905 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/Games/GameConfigWindowTests.cs` | 308 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/Games/GameDirectoryScannerTests.cs` | 91 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/Games/GameDiscoveryDialogTests.cs` | 121 | preysense-core::games::* / policy / windows_policy tests |
| [T] | `PreySense.Tests/Games/GameFavoriteOrderingTests.cs` | 20 | preysense-app unit tests (state/helper audit pending) |
| [R] | `PreySense.Tests/Games/GameLauncherAndMatcherTests.cs` | 111 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/Games/GameProfileSerializationTests.cs` | 193 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/Games/GameStoreDiscoveryTests.cs` | 191 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/Games/QuickGamingCardSyncTests.cs` | 1025 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/Games/SteamLibraryImporterTests.cs` | 111 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/GameTuningTests.cs` | 598 | preysense-core::games::* / policy / windows_policy tests |
| [R] | `PreySense.Tests/GpuBaselineAndSummaryTests.cs` | 38 | preysense-gpu unit tests |
| [R] | `PreySense.Tests/GpuCapabilityDetectionTests.cs` | 363 | preysense-gpu unit tests |
| [R] | `PreySense.Tests/GpuClockTelemetryTests.cs` | 63 | preysense-gpu unit tests |
| [R] | `PreySense.Tests/GpuDisplayStateTests.cs` | 838 | preysense-gpu unit tests |
| [R] | `PreySense.Tests/GpuPowerCapTests.cs` | 958 | preysense-gpu unit tests |
| [R] | `PreySense.Tests/GpuProcessWarningTests.cs` | 178 | preysense-gpu unit tests |
| [R] | `PreySense.Tests/HardwareCapabilityDetectionTests.cs` | 179 | preysense-core::{policy, cpu::*} / driver::epo / runtime_integration.rs |
| [T] | `PreySense.Tests/HardwareDiagnosticsLayoutTests.cs` | 255 | `preysense-ui/tests/ui_regression_parity.rs` (`a0ba0a58`) covers narrow single-line trimming and scrolling rows with fixed actions |
| [T] | `PreySense.Tests/HardwareDiagnosticsTests.cs` | 588 | preysense-core::diagnostics unit tests (audit pending) |
| [T] | `PreySense.Tests/HidModeKeyWatcherTests.cs` | 350 | `preysense-platform::hid` and `services/turbo_key_watcher.rs` exercise classification and edge handling. |
| [T] | `PreySense.Tests/HotkeyModeFilterTests.cs` | 195 | `hotkey_codes.rs` and `turbo_key_watcher.rs` exercise ACPI mode filtering and cooldowns. |
| [R] | `PreySense.Tests/IntegratedFanConfigurationTests.cs` | 62 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/IntelEpoOverrideTests.cs` | 600 | preysense-core::{policy, cpu::*} / driver::epo / runtime_integration.rs |
| [R] | `PreySense.Tests/KeyboardBrightnessTests.cs` | 209 | preysense-ui::controls::* / views_hw::keyboard tests |
| [T] | `PreySense.Tests/KeyboardHookTests.cs` | 298 | preysense-app unit tests (state/helper audit pending) |
| [R] | `PreySense.Tests/KeyboardLayoutTests.cs` | 189 | preysense-ui::controls::* / views_hw::keyboard tests |
| [R] | `PreySense.Tests/KeyboardModeColorEditorTests.cs` | 95 | preysense-ui::controls::* / views_hw::keyboard tests |
| [T] | `PreySense.Tests/KeyboardShortcutTests.cs` | 148 | preysense-app unit tests (state/helper audit pending) |
| [~] | `PreySense.Tests/LatestBackgroundWorkerTests.cs` | 383 | `latest_background_worker.rs` covers coalescing, drain, panic and cancellation, and backs `LightingHost`; lighting-specific merge and persistence tests remain |
| [R] | `PreySense.Tests/LcdOverdriveSettingsTests.cs` | 102 | preysense-core::display / platform::wmi / runtime_integration.rs |
| [R] | `PreySense.Tests/LcdOverdriveTests.cs` | 82 | preysense-core::display / platform::wmi / runtime_integration.rs |
| [R] | `PreySense.Tests/LightingDevicePresentationTests.cs` | 82 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [T] | `PreySense.Tests/LightingDirectionAndDiscoveryTests.cs` | 103 | `devices_and_key_hook_tests.rs` and `lighting_parity_extended.rs` (`a0ba0a58`) cover directions, native OEM order, deduplication and key bridge scan codes |
| [R] | `PreySense.Tests/LightingEngine/AnimationSharingTests.cs` | 176 | preysense-lighting/tests/lighting_tests.rs |
| [R] | `PreySense.Tests/LightingEngine/AnimationTests.cs` | 212 | preysense-lighting/tests/lighting_tests.rs |
| [R] | `PreySense.Tests/LightingEngine/CollectionTests.cs` | 189 | preysense-lighting/tests/lighting_tests.rs |
| [R] | `PreySense.Tests/LightingEngine/EffectCustomizationTests.cs` | 307 | preysense-lighting/tests/lighting_tests.rs |
| [R] | `PreySense.Tests/LightingEngine/EffectTests.cs` | 125 | preysense-lighting/tests/lighting_tests.rs |
| [R] | `PreySense.Tests/LightingEngine/LaptopLayoutTests.cs` | 168 | preysense-lighting/tests/lighting_tests.rs |
| [R] | `PreySense.Tests/LightingEngine/LedCurveTests.cs` | 33 | preysense-lighting/tests/lighting_tests.rs |
| [R] | `PreySense.Tests/LightingEngine/MusicAnimationTests.cs` | 335 | preysense-lighting/tests/lighting_tests.rs |
| [R] | `PreySense.Tests/LightingEngine/NitroEffectTests.cs` | 434 | preysense-lighting/tests/lighting_tests.rs |
| [R] | `PreySense.Tests/LightingEngine/ScreenMirrorTests.cs` | 73 | preysense-lighting/tests/lighting_tests.rs |
| [R] | `PreySense.Tests/LightingEngine/SharedAnimationTests.cs` | 121 | preysense-lighting/tests/lighting_tests.rs |
| [R] | `PreySense.Tests/LightingEngine/UnifiedLightingEngineTests.cs` | 807 | preysense-lighting/tests/lighting_tests.rs |
| [T] | `PreySense.Tests/LightingFailureTests.cs` | 40 | `preysense-lighting/tests/reference_parity.rs` (`aad04d75`) and `lighting_parity_extended.rs` (`a0ba0a58`) cover failing sink error handling and logo backoff isolation |
| [T] | `PreySense.Tests/LightingIdleEventTests.cs` | 124 | `lighting_tests.rs`, `keyboard_activity.rs` and `lighting_parity_extended.rs` (`a0ba0a58`) cover one-shot idle dimming and valid-key reassertion |
| [T] | `PreySense.Tests/LightingIntegrationTests.cs` | 219 | `devices_and_key_hook_tests.rs` and `lighting_parity_extended.rs` (`a0ba0a58`) cover reactive reuse, EC sessions, editor profile round-trip, Darfon partial failure and resume reassertion |
| [R] | `PreySense.Tests/LightingSettingsLayoutTests.cs` | 156 | preysense-app::views_hw::lighting_settings / views_hw::tests |
| [T] | `PreySense.Tests/LightingSyncEffectTests.cs` | 105 | `preysense-lighting/tests/reference_parity.rs` (`aad04d75`) and `lighting_parity_extended.rs` (`a0ba0a58`) cover synchronized frames, hardware effects and preview independence |
| [ ] | `PreySense.Tests/LiveFanHardwareValidationTests.cs` | 319 | Live HW test not run (offline portions in `preysense-core/tests/reference_parity.rs` `mod fans`, `aad04d75`) |
| [R] | `PreySense.Tests/LocalizationTests.cs` | 319 | preysense-i18n unit tests (7/7) |
| [R] | `PreySense.Tests/MacanFanReferenceTests.cs` | 487 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [T] | `PreySense.Tests/MainWindowTelemetryTests.cs` | 120 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/ManualModeSchedulerTests.cs` | 139 | `manual_mode_scheduler.rs` covers coalescing, stale cooldowns and no-op selection. |
| [T] | `PreySense.Tests/MetricsPowerTests.cs` | 191 | preysense-app unit tests (state/helper audit pending) |
| [R] | `PreySense.Tests/ModeKeyLightingTests.cs` | 122 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [T] | `PreySense.Tests/ModeSwitchShutdownTests.cs` | 26 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/ModeToastThemeTests.cs` | 53 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/ModeToastWindowTests.cs` | 36 | preysense-app unit tests (state/helper audit pending) |
| [ ] | `PreySense.Tests/MSTestSettings.cs` | 1 | C#/MSTest/WPF harness only (N/A in Rust) |
| [T] | `PreySense.Tests/NativeEcFanCapabilityResearchTests.cs` | 510 | preysense-core::diagnostics unit tests (audit pending) |
| [R] | `PreySense.Tests/NativeEcFanTableTests.cs` | 512 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/NativeFanArchitectureAndZpcTests.cs` | 501 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/NativeLeadInAndStagePermissionsTests.cs` | 724 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/NativeWindowBackdropTests.cs` | 116 | preysense-ui::{theme, window} tests |
| [R] | `PreySense.Tests/OemUsbLightingModeTests.cs` | 178 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/OemUsbLightingProtocolTests.cs` | 203 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/OverlayAppearanceTests.cs` | 733 | preysense-overlay/tests/overlay_tests.rs |
| [R] | `PreySense.Tests/OverlayEfficiencyTests.cs` | 237 | preysense-overlay/tests/overlay_tests.rs |
| [R] | `PreySense.Tests/OverlayThemeTests.cs` | 109 | preysense-overlay/tests/overlay_tests.rs |
| [ ] | `PreySense.Tests/PantherLakeI51QualificationTests.cs` | 383 | Live HW test not run (in-memory ERM4/B002/EUBC/EC2I guard subset in `preysense-core/tests/reference_parity.rs`, `aad04d75`) |
| [ ] | `PreySense.Tests/PassiveGpuPowerStateHardwareTests.cs` | 51 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [R] | `PreySense.Tests/PeciMailboxLayoutTests.cs` | 66 | preysense-driver::msr / peci unit tests |
| [ ] | `PreySense.Tests/PeciMailboxLiveCaptureHardwareTests.cs` | 73 | Live HW test not run (synthetic read-only subset in `preysense-core/tests/reference_parity.rs`, `aad04d75`) |
| [R] | `PreySense.Tests/Ph1671DiscoveryTuningAndActpTests.cs` | 321 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [T] | `PreySense.Tests/Ph1672LogoLightingTests.cs` | 197 | `lighting_tests.rs`, device suite and `lighting_parity_extended.rs` (`a0ba0a58`) cover PH16-72 stable ordering, base logo opcodes, PSEE rollback and 3-zone EC wave |
| [R] | `PreySense.Tests/Phn1671IntegrationTests.cs` | 391 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/Phn1672FanReferenceTests.cs` | 93 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [ ] | `PreySense.Tests/Phn16s71HardwareValidationTests.cs` | 475 | Live HW test not run (offline table/ENEK subsets in `preysense-core` and `preysense-lighting` `reference_parity.rs`, `aad04d75`) |
| [T] | `PreySense.Tests/PopupGlassBackdropTests.cs` | 47 | `preysense-app/src/services/popup_glass_backdrop.rs` (`9bb56aa0`; 6 unit tests covering theme tracking, layered style, one-shot layout, unsupported glass, disable/reenable and thread-local refresh) |
| [R] | `PreySense.Tests/PowerCommandFailureTests.cs` | 45 | preysense-core::{policy, cpu::*} / driver::epo / runtime_integration.rs |
| [R] | `PreySense.Tests/PowerLimitRestrictionRemovalTests.cs` | 120 | preysense-core::{policy, cpu::*} / driver::epo / runtime_integration.rs |
| [R] | `PreySense.Tests/PowerModeEventEfficiencyTests.cs` | 101 | preysense-core::{policy, cpu::*} / driver::epo / runtime_integration.rs |
| [R] | `PreySense.Tests/PowerPolicyAndFanTests.cs` | 279 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/PowerSourceModeAndGpuLimitTests.cs` | 244 | preysense-core::{policy, cpu::*} / driver::epo / runtime_integration.rs |
| [R] | `PreySense.Tests/PreySenseDriverBackendTests.cs` | 737 | preysense-driver::{driver_abi, scm} tests |
| [R] | `PreySense.Tests/PreySenseDriverLifecycleTests.cs` | 349 | preysense-driver::{driver_abi, scm} tests |
| [R] | `PreySense.Tests/ProcessorPolicyPowerSourceTests.cs` | 564 | preysense-core::{policy, cpu::*} / driver::epo / runtime_integration.rs |
| [R] | `PreySense.Tests/RefreshRateReadbackTests.cs` | 249 | preysense-core::display / platform::wmi / runtime_integration.rs |
| [T] | `PreySense.Tests/RequiredCalibrationTests.cs` | 45 | preysense-app unit tests (state/helper audit pending) |
| [R] | `PreySense.Tests/ResourceDrivenThemeTests.cs` | 139 | preysense-ui::{theme, window} tests |
| [T] | `PreySense.Tests/ResumeLightingRecoveryTests.cs` | 430 | Device suite PSEE replay plus `lighting_parity_extended.rs` (`a0ba0a58`) cover timeout reassertion after resume, suspend cancelling retries and invalidation-gated reapply |
| [R] | `PreySense.Tests/RuntimeCapabilityArchitectureTests.cs` | 229 | preysense-core::{policy, cpu::*} / driver::epo / runtime_integration.rs |
| [T] | `PreySense.Tests/SelectedTelemetryTests.cs` | 271 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [T] | `PreySense.Tests/SettingSliderRowResponsivenessTests.cs` | 190 | `preysense-ui/tests/ui_regression_parity.rs` (`a0ba0a58`) plus `tuning_view_state.rs`, `slider_debounce.rs` and `motion.rs` cover snapped drafts, 1 W steps, debounce restart and refresh cancellation |
| [ ] | `PreySense.Tests/SettingsWindowInitializationTests.cs` | 945 | Missing full parity test (live device I/O, UIA, or dedicated test not ported) |
| [T] | `PreySense.Tests/SettingValueRowBindingTests.cs` | 75 | `preysense-ui/tests/ui_regression_parity.rs` (`a0ba0a58`) covers power reading sizing and unclamped factory values |
| [T] | `PreySense.Tests/SharedHardwareDefinitionsParityTests.cs` | 65 | preysense-defs unit tests (audit pending) |
| [T] | `PreySense.Tests/SharedSystemTelemetryTests.cs` | 169 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [T] | `PreySense.Tests/SharedTelemetryDemandTests.cs` | 167 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [T] | `PreySense.Tests/SharedUiRegressionTests.cs` | 538 | `preysense-ui/tests/ui_regression_parity.rs` (`a0ba0a58`) covers semantic theme colors, titlebar close hit target, dialog clamp, offscreen recovery and focus ring rules |
| [T] | `PreySense.Tests/SliderDebounceTests.cs` | 173 | `slider_debounce.rs` and `motion.rs` cover drag, release, timeout and cancellation. |
| [ ] | `PreySense.Tests/SoftwareClosedLoopThermalHardwareTests.cs` | 187 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [R] | `PreySense.Tests/SoftwareCpuTempFilterTests.cs` | 283 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/SoftwareCpuThermalDemandResearchTests.cs` | 341 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [ ] | `PreySense.Tests/SoftwareOwnedAbHardwareTests.cs` | 297 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [T] | `PreySense.Tests/StartupDiagnosticsTests.cs` | 49 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/StartupPreferenceRefreshTests.cs` | 38 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/StartupSourceModeTests.cs` | 36 | preysense-app unit tests (state/helper audit pending) |
| [R] | `PreySense.Tests/StartupTaskRegistrationTests.cs` | 306 | preysense-app::{tray_host, services::startup_service} tests |
| [T] | `PreySense.Tests/SubsystemSimplificationTests.cs` | 126 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/TelemetryAndBoostRegressionTests.cs` | 145 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [T] | `PreySense.Tests/TelemetryCoordinatorTests.cs` | 365 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [T] | `PreySense.Tests/TelemetryCoordinatorTests.FreshnessAndDemand.cs` | 399 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [T] | `PreySense.Tests/TelemetryCoordinatorTests.RateLimitingAndTimers.cs` | 326 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [T] | `PreySense.Tests/TemperatureAndMissingReadingTests.cs` | 46 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [T] | `PreySense.Tests/TemperatureDisplayTests.cs` | 91 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [ ] | `PreySense.Tests/TestHelpers.cs` | 37 | C#/MSTest/WPF harness only (N/A in Rust) |
| [ ] | `PreySense.Tests/TestSettingsDirectory.cs` | 62 | C#/MSTest/WPF harness only (N/A in Rust) |
| [R] | `PreySense.Tests/ThemeConfigurationTests.cs` | 160 | preysense-config/tests/config_suite.rs |
| [R] | `PreySense.Tests/TrayAndStartupTests.cs` | 228 | preysense-app::{tray_host, services::startup_service} tests |
| [T] | `PreySense.Tests/TuningCalibrationTests.cs` | 282 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/TuningCommandTests.cs` | 62 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/TuningLayoutTests.cs` | 105 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/TuningNavigationTests.cs` | 41 | preysense-app unit tests (state/helper audit pending) |
| [~] | `PreySense.Tests/UI/LightingEditorUiTests.cs` | 2167 | `preysense-core/tests/reference_parity.rs` (`aad04d75`) covers library round-trip and zone brightness; `preysense-lighting/tests/reference_parity.rs` covers layouts, Darfon modes and capabilities; WPF UIA harness not ported |
| [T] | `PreySense.Tests/UpdateCheckFrequencyTests.cs` | 407 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/UpdateCheckServiceTests.cs` | 839 | preysense-app unit tests (state/helper audit pending) |
| [R] | `PreySense.Tests/UsbChargingTests.cs` | 34 | preysense-core::display / platform::wmi / runtime_integration.rs |
| [ ] | `PreySense.Tests/UsbCPdLiveCaptureHardwareTests.cs` | 175 | Live HW test not run (synthetic read-only EUBC arbitration subset in `preysense-core/tests/reference_parity.rs`, `aad04d75`) |
| [R] | `PreySense.Tests/UsbCPowerSourceUiTests.cs` | 94 | preysense-core::display / platform::wmi / runtime_integration.rs |
| [T] | `PreySense.Tests/WindowsPowerModeRelocationTests.cs` | 80 | preysense-app unit tests (state/helper audit pending) |
| [R] | `PreySense.Tests/WindowsProcessorPolicyTests.cs` | 1074 | preysense-core::{policy, cpu::*} / driver::epo / runtime_integration.rs |
| [T] | `PreySense.Tests/WindowTransitionTests.cs` | 123 | `preysense-ui/tests/ui_regression_parity.rs` (`a0ba0a58`) covers opaque entry, segment reversals, exit/enter interruption, reduced motion and stale opacity fade cancellation |
| [T] | `PreySense.Tests/WindowVisibilitySessionTests.cs` | 290 | preysense-app unit tests (state/helper audit pending) |
| [ ] | `PreySense.Tests/WpfTestApplication.cs` | 55 | C#/MSTest/WPF harness only (N/A in Rust) |
| [R] | `PreySense.Tests/ZgrjSoftwareFanControllerTests.cs` | 248 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/ZoneColorPickerTests.cs` | 38 | preysense-ui::controls::* / views_hw::keyboard tests |
| [T] | `PreySense.Tests/ZpcActpDiagnosticsTests.cs` | 494 | preysense-core::diagnostics unit tests (audit pending) |
| [R] | `PreySense.Tests/ZpcFanReferenceTests.cs` | 59 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [T] | `PreySense.Tests/ZpcFanValidationTests.cs` | 820 | preysense-core::diagnostics unit tests (audit pending) |
| [R] | `PreySense.Tests/ZpcFirmwareFanControllerTests.cs` | 352 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |

