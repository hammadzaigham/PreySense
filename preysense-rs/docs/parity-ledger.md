# PreySense Rust Rewrite — Feature-Parity Ledger

**C# baseline** PreySense `v3.4.8.5` at `f6ddc88be338c9af3998cd7cb30c0b65926d4cbd`

**Audited Rust base** `rewrite/rust` at `008b8a563dd3e9acbec25e1da142abb2994e9d38` (`4.0.0-alpha.1`)

**Status legend** `[ ]` Missing or unverified · `[~]` Partial · `[T]` Implemented with unit tests · `[R]` Cross-account audit of the mapped scope · `[H]` Hardware qualified

Status applies to the named port or test scope. Audited modules can still need host integration. This review checked source and test definitions. Pass counts refer to the cited earlier audits. Live hardware qualification has not run, so `[H]` stays at zero. The 724 rows track the C# baseline. Rust-only additions such as Boot and #188 appear in the relevant notes.

- `app_host.rs` uses `WindowHostManager` for all 23 lazy windows and dispatches to the simulator or a lazy production runtime with SMBIOS identity and MTA WMI. The CLI still runs `--tune` on the simulator and directs diagnostics to Acer-Firmware-Archive.
- The root schema remains v4. The Rust [v5 schema](../crates/preysense-config/preysense.v5.schema.json), generator and validator have tests for byte equality, migration and invalid calibration records (`698cc89a`, `660343d4`).
- Lighting device and hook notes refer to [devices_and_key_hook_tests.rs](../crates/preysense-lighting/tests/devices_and_key_hook_tests.rs). The performance changes in `b47c4b5c` and `008b8a56` cover overlay layout caching, UI/config allocation reductions and demand-gated ERAM reads.

## Remaining 4.0.0-beta.1 Gaps

1. **Production hardware and diagnostics.** Connect the missing production providers for battery, display, GPU power caps and fan control. Complete Discovery and ZPC writers, demand-driven CPU and RAM sampling, and `FanWindowTelemetry` subscriptions. Use #188’s tested `TransportHealthTracker` around live calls and expose lane health in `DiagnosticsWindow`.
2. **Lighting, input and games.** Connect `OemLightingController`, device sinks, reactive input and `LatestBackgroundWorker` to apply and resume. Supply production pipe, EC discovery and memory adapters. Wire `KeyboardActivityMonitor`, `TurboKeyWatcher`, `HidDeviceArrivalWatcher`, `BuiltInKeyboardWatcher`, the HID report loop and configured hotkeys into `app_host.rs`. Connect `GameLaunchWatcher` (`ForegroundWinEventHook`) to session handoff and restoration.
3. **Personalization and windows.** The collapsed Boot section needs capability/readback and action handling for the verified `0x06` factory animation and sound toggle only. Custom boot logo, animation and sound uploads remain unavailable pending qualification. Finish gallery thumbnails, editor panels, surface diagnostics and shadow handling.
4. **Missing ports and validation.** The two `[ ]` source ports are `CompassFanTransition` and `PopupGlassBackdrop`. The remaining unverified rows cover 13 models and 26 reference test files, including 12 live hardware cases and four C# harness files. Live UI automation remains pending.
5. **SHA-256 duplication.** Artwork now reuses `preysense-core/src/updater/sha256.rs`. Two additional copies of the round constants remain in `preysense-lighting/src/devices.rs` and `preysense-defs/build.rs`.

## Summary Totals

| Section | `[ ]` | `[~]` | `[T]` | `[R]` | `[H]` | Total |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| PreySense.Core | 1 | 6 | 20 | 150 | 0 | 177 |
| PreySense.GpuPower | 0 | 0 | 0 | 16 | 0 | 16 |
| PreySense.Lighting | 0 | 0 | 0 | 53 | 0 | 53 |
| PreySense.Overlay | 0 | 0 | 0 | 18 | 0 | 18 |
| PreySense.Frontend | 1 | 10 | 40 | 99 | 0 | 150 |
| Window XAML Surfaces | 0 | 0 | 0 | 23 | 0 | 23 |
| Shared Control / Style / Theme / App XAML | 0 | 3 | 1 | 21 | 0 | 25 |
| Localization RESX | 0 | 0 | 0 | 7 | 0 | 7 |
| Embedded & Canonical Assets | 0 | 0 | 6 | 1 | 0 | 7 |
| Hardware Compatibility Inventory | 13 | 0 | 12 | 0 | 0 | 25 |
| Reference Test Suite | 26 | 14 | 49 | 134 | 0 | 223 |
| **Total** | **41** | **33** | **128** | **522** | **0** | **724** |

## PreySense.Core (177 .cs files -> `preysense-core / driver / gpu / config / defs`)

| Status | Source File | LOC | Target Crate/Module | Notes |
| :---: | --- | ---: | --- | --- |
| [R] | `PreySense.Core/Battery/BatteryCalibration.cs` | 685 | preysense-core::battery | Audited Phase 4 (fc901f1c); 6 tests in battery.rs |
| [R] | `PreySense.Core/Battery/BatteryControl.cs` | 83 | preysense-core::battery | Audited Phase 4 (fc901f1c); serialized (1,2,1/0,[0;5]) contract |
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
| [R] | `PreySense.Core/Games/GameProfileMatcher.cs` | 86 | preysense-core::games::matcher | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Games/GameSessionCoordinator.cs` | 250 | preysense-core::games::session | Audited Phase 4 (fc901f1c); 1 test |
| [R] | `PreySense.Core/Games/GameStoreDiscovery.cs` | 98 | preysense-core::games::store_discovery | Audited Phase 4 (fc901f1c); 2 tests |
| [R] | `PreySense.Core/Games/LocalStoreImporters.cs` | 988 | preysense-core::games::importers | Audited Phase 4 (fc901f1c); 3 tests |
| [R] | `PreySense.Core/Games/SteamLibraryImporter.cs` | 451 | preysense-core::games::importers | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Gpu/GpuClockReading.cs` | 7 | preysense-gpu::nvml | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Gpu/GpuModeCapabilities.cs` | 287 | preysense-gpu::dds | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Gpu/GpuPowerCap.cs` | 302 | preysense-gpu::nvpcf | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Gpu/GpuSensorSupply.cs` | 23 | preysense-gpu::power_gate | Audited Phase 4 (9c089e33); also preysense-contracts |
| [R] | `PreySense.Core/Gpu/NvapiThermal.cs` | 105 | preysense-gpu::nvapi_thermal | Audited Phase 4 (9c089e33); 3 tests |
| [R] | `PreySense.Core/Gpu/NvidiaDdsService.cs` | 403 | preysense-gpu::dds | Audited Phase 4 (9c089e33); 4 tests |
| [R] | `PreySense.Core/Gpu/NvidiaGpuControl.cs` | 433 | preysense-gpu::{dds, nvml, nvpcf} | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Gpu/NvmlHelper.cs` | 236 | preysense-gpu::nvml | Audited Phase 4 (9c089e33); 4 tests |
| [R] | `PreySense.Core/Hardware/AcerEcHidBacklight.cs` | 213 | preysense-lighting::devices | HID get/set, status decoding and reconnect backoff covered by the device suite (`1f66e705`). |
| [R] | `PreySense.Core/Hardware/AcerEramRegion.cs` | 254 | preysense-driver::eram | Audited Phase 4 (9c089e33); 5 tests |
| [R] | `PreySense.Core/Hardware/AcerErm4Table.cs` | 140 | preysense-driver::eram | Audited Phase 4 (9c089e33) |
| [T] | `PreySense.Core/Hardware/AcerModel.cs` | 60 | preysense-app::services::acer_model | Four tests cover model matching, SMBIOS and WMI parsing. The host reads identity on first production dispatch. |
| [R] | `PreySense.Core/Hardware/AcerOperatingModeTiming.cs` | 11 | preysense-core::cpu::profile_manager | Audited Phase 4; 4 tests |
| [R] | `PreySense.Core/Hardware/AcerWmi.cs` | 61 | preysense-platform::wmi / preysense-defs::wmi | Audited Phase 4 (fc901f1c); constants in preysense-defs |
| [R] | `PreySense.Core/Hardware/AdapterPowerLimitService.cs` | 915 | preysense-core::cpu::adapter_power_limit | Audited Phase 4 (8e0cfa9f) + identity gate (a75afc92); 5 tests |
| [R] | `PreySense.Core/Hardware/CpuAdvancedTuning.cs` | 168 | preysense-driver::msr | Audited Phase 4 (9c089e33) |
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
| [T] | `PreySense.Core/Hardware/EcThermalTelemetrySelection.cs` | 98 | preysense-core::diagnostics::ec_telemetry | Implemented; cross-account audit pending |
| [R] | `PreySense.Core/Hardware/EnekRgbClient.cs` | 647 | preysense-lighting::devices | Keyboard and logo sessions, arrival, reconnect and split-collection backoff (`1f66e705`). |
| [T] | `PreySense.Core/Hardware/GeneratedHardwareDefinitions.g.cs` | 105 | preysense-defs | Build-time codegen from HardwareDefinitions.json; 2 tests; audit pending |
| [R] | `PreySense.Core/Hardware/HidArrivalHub.cs` | 44 | preysense-platform::hid | Audited Phase 4 (fc901f1c) |
| [~] | `PreySense.Core/Hardware/HidModeKeyWatcher.cs` | 785 | preysense-platform::hid / preysense-app::{hotkey_codes, services::turbo_key_watcher} | HID classification, deduplication and Turbo report handling exist. The live input report loop is missing. |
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
| [R] | `PreySense.Core/Hardware/TurboKeyWatcher.cs` | 286 | preysense-app::services::turbo_key_watcher | WMI subscription, HID edges and concurrent restart tests (`660343d4`). Host activation pending. |
| [R] | `PreySense.Core/Hardware/Win32PreySenseDriverDeviceOperations.cs` | 509 | preysense-driver::driver_abi | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Hardware/WindowsPowerModeService.cs` | 60 | preysense-platform::power / preysense-core::cpu::windows_policy | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Core/Hardware/WmiController.cs` | 1037 | preysense-platform::wmi / preysense-core::hardware_runtime | Runtime WMI status checks audited in `1785504b`. The host uses the lazy MTA session tested in `runtime_integration.rs`. |
| [R] | `PreySense.Core/Hardware/WmiController.Fans.cs` | 339 | preysense-core::hardware_runtime | Fan behavior, CoolBoost status and partial restoration tests (`1785504b`). The host dispatches fan mode commands. |
| [R] | `PreySense.Core/Hardware/WmiController.PowerSource.cs` | 25 | preysense-platform::{wmi, power} | Audited Phase 4 (fc901f1c) |
| [T] | `PreySense.Core/Input/KeyboardActivity.cs` | 136 | preysense-app::services::keyboard_activity | Idle timeout, wake reset, repeat and AltGr tests. The host still needs to connect input events. |
| [R] | `PreySense.Core/Logging/AppLogger.cs` | 579 | preysense-config::logger / app::services::app_logger | Audited Phase 4 (40019059); single bounded preysense.log |
| [R] | `PreySense.Core/Mode/ClubmanFanReference.cs` | 89 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/CompalFanBoost.cs` | 117 | preysense-core::fans::controllers | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/CompalFanCurve.cs` | 155 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/CompassFanController.cs` | 393 | preysense-core::fans::coordinator | Audited Phase 4 (8e0cfa9f) |
| [T] | `PreySense.Core/Mode/CompassFanProbeTransaction.cs` | 148 | preysense-core::diagnostics::compass_validation | Unit-tested behind trait; audit pending |
| [R] | `PreySense.Core/Mode/CompassFanReference.cs` | 151 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [T] | `PreySense.Core/Mode/CompassFanRpmWindow.cs` | 19 | preysense-core::diagnostics | RpmWindowSummary; audit pending |
| [R] | `PreySense.Core/Mode/CompassFanTableCompiler.cs` | 309 | preysense-core::fans::controllers | Audited Phase 4 (8e0cfa9f) |
| [ ] | `PreySense.Core/Mode/CompassFanTransition.cs` | 67 |  | Missing ZGRJ per-fan transition and counter replay. The ZBJ-KQ simulator models a shared stage. |
| [R] | `PreySense.Core/Mode/CpuEfficiencyTopology.cs` | 177 | preysense-core::cpu::windows_policy | Audited Phase 4; 4 tests |
| [R] | `PreySense.Core/Mode/DirectEcFanBoostController.cs` | 276 | preysense-core::fans::controllers | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/DiscoveryFanReference.cs` | 147 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [~] | `PreySense.Core/Mode/DiscoveryFirmwareFanController.cs` | 170 | preysense-core::fans::coordinator | DiscoveryFanAdapter validation/tracking ported [R]; live EC write controller pending |
| [R] | `PreySense.Core/Mode/EcFanPolicy.cs` | 30 | preysense-core::fans::types | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/EtronFanAdapter.cs` | 125 | preysense-core::fans::coordinator | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/EtronFanReference.cs` | 42 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/FactoryFanReference.cs` | 309 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [R] | `PreySense.Core/Mode/FanControlAuthority.cs` | 69 | preysense-core::fans::types | Audited Phase 4 |
| [R] | `PreySense.Core/Mode/FanControlCoordinator.cs` | 167 | preysense-core::fans::coordinator | Audited Phase 4 (8e0cfa9f); 7 tests |
| [T] | `PreySense.Core/Mode/FanControlDiagnostics.cs` | 65 | preysense-core::diagnostics / fans::coordinator | Audit pending |
| [R] | `PreySense.Core/Mode/FanCurveFollower.cs` | 727 | preysense-core::fans::curve | Audited Phase 4 (8e0cfa9f) |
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
| [~] | `PreySense.Core/Mode/ZpcFirmwareFanController.cs` | 330 | preysense-core::fans::coordinator | ZpcFanAdapter validation/tracking ported [R]; live EC write controller pending |
| [R] | `PreySense.Core/Mode/ZpdFanReference.cs` | 30 | preysense-core::fans::references | Audited Phase 4 (8e0cfa9f) |
| [T] | `PreySense.Core/ReleaseVersion.cs` | 11 | preysense-defs / preysense-core::updater | BASELINE_VERSION + updater::ReleaseVersion; audit pending |
| [R] | `PreySense.Core/Rgb/AcerEcLightingCapabilities.cs` | 39 | preysense-lighting::transports | Audited Phase 4 (9c089e33); 16/16 lighting_tests |
| [R] | `PreySense.Core/Rgb/AcerEcLightingDevice.cs` | 767 | preysense-lighting::devices | WMI session and PSEE readback, replay and rollback tests (`1f66e705`). Production discovery and physical memory adapters pending. |
| [R] | `PreySense.Core/Rgb/AcerEcLightingProtocol.cs` | 171 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/AcerHidLightingCapabilities.cs` | 65 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/AcerHidLightingDevice.cs` | 199 | preysense-lighting::devices | Win32 HID opener and sink with batching, brightness and LED count tests (`1f66e705`). |
| [R] | `PreySense.Core/Rgb/AcerHidLightingProtocol.cs` | 94 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [~] | `PreySense.Core/Rgb/AcerLightingPipeClient.cs` | 188 | preysense-lighting::devices | Client framing and truncation guards audited in `1f66e705`. Only test implementations of `PipeTransport` and `PipeSession` exist. |
| [R] | `PreySense.Core/Rgb/AcerLightingTransportGate.cs` | 7 | preysense-lighting::transports | Audited Phase 4 (9c089e33); transport_gate mutex |
| [R] | `PreySense.Core/Rgb/DarfonCoverLogoDevice.cs` | 260 | preysense-lighting::devices | HID header cache, error recovery and session reset tested in the device suite (`1f66e705`). |
| [R] | `PreySense.Core/Rgb/LightingDeviceInfo.cs` | 220 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/LightingTransportSinks.cs` | 450 | preysense-lighting::transports | Audited Phase 4 (9c089e33); recording sinks + helpers |
| [R] | `PreySense.Core/Rgb/ModeKeyLighting.cs` | 109 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/OemLightingController.cs` | 635 | preysense-lighting::devices | Discovery, deduplication, apply, sink creation and reassertion tests (`1f66e705`). Host integration pending. |
| [R] | `PreySense.Core/Rgb/OemUsbLightingDevice.cs` | 322 | preysense-lighting::devices | Per-key HID initialization, batching, mutex backoff and resume tests (`1f66e705`). |
| [R] | `PreySense.Core/Rgb/OemUsbLightingModes.cs` | 199 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/OemUsbLightingProtocol.cs` | 185 | preysense-lighting::transports | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Rgb/PreySenseKeyPressSource.cs` | 49 | preysense-lighting::key_hook | Lazy shared feed and fallback source with decoder and reactive engine tests (`1f66e705`). |
| [R] | `PreySense.Core/Services/AsyncChangeSignal.cs` | 26 | preysense-platform::power | Audited Phase 4 (fc901f1c) |
| [T] | `PreySense.Core/Services/CpuUsageMonitor.cs` | 487 | preysense-core::telemetry | Hybrid usage, rebaseline and buffer reuse tests, including `008b8a56`. |
| [R] | `PreySense.Core/Services/ForegroundWindowEvents.cs` | 41 | preysense-overlay::native / preysense-platform::win32 | Audited Phase 4 (40019059, fc901f1c) |
| [R] | `PreySense.Core/Services/GpuDisplayPolicyGate.cs` | 24 | preysense-gpu::dds | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Core/Services/HardwareOperationGate.cs` | 28 | preysense-platform::power | Audited Phase 4 (fc901f1c) |
| [T] | `PreySense.Core/Services/IHardwareService.cs` | 189 | preysense-contracts::traits | HardwareBackend trait; audit pending |
| [R] | `PreySense.Core/Services/MockHardwareService.cs` | 150 | preysense-core::mock | Audited Phase 4; 1 test in mock.rs + orchestrator tests |
| [T] | `PreySense.Core/Services/RuntimeCapabilityState.cs` | 106 | preysense-contracts::capability | Three capability states. The separate `transport_health` contract tests stall isolation and permit recovery (`e3a43054`). |
| [~] | `PreySense.Core/Services/SystemMemoryMonitor.cs` | 95 | preysense-core::telemetry | Sampling and caching helper exists. A concrete `MemoryStatusSource` and dedicated memory tests are missing. |
| [~] | `PreySense.Core/Services/TelemetryCollector.cs` | 97 | preysense-core::{telemetry, hardware_runtime} | Demand-gated `sample_telemetry` and ERAM cache tests (`008b8a56`). CPU usage and RAM collection remain incomplete. |
| [T] | `PreySense.Core/Services/TelemetryCoordinator.cs` | 567 | preysense-core::telemetry | Demand-driven tracker; audit pending |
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
| [R] | `PreySense.Lighting/Engine/PreciseTimer.cs` | 36 | `preysense-lighting` | Audited Phase 4 (9c089e33, f55db175); 16/16 tests pass |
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
| [T] | `PreySense.Frontend/App.xaml.cs` | 426 | preysense-app::{app_host, main} | Lazy 23-window host, production and simulator dispatch, config persistence and idle shutdown tests. |
| [T] | `PreySense.Frontend/AssemblyInfo.cs` | 9 | preysense-app/build.rs | Embeds product version 4.0.0-alpha.1, file version 4.0.0.0, manifest and icon. |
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
| [T] | `PreySense.Frontend/Controls/Lighting/EffectThumbnailControl.cs` | 187 | preysense-app::views_hw::effect_thumbnail | Lazy effect state, bounded raster cache and drawing tests. Gallery integration pending. |
| [T] | `PreySense.Frontend/Controls/Lighting/LightingStudioModels.cs` | 495 | preysense-app::{lighting_editor_state, lighting_device_state} | Unit-tested; cross-account audit pending |
| [~] | `PreySense.Frontend/Controls/Lighting/LocalLightingEditorHost.cs` | 795 | preysense-config::lighting_doc / preysense-lighting::doc_bridge | Document store and bridge audited. Editor actions still need to reach the controller. |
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
| [R] | `PreySense.Frontend/MainWindow.xaml.cs` | 422 | preysense-app::views::dashboard | Audited Phase 4 (220e98bb); 3 tests |
| [R] | `PreySense.Frontend/ModeIconData.cs` | 32 | preysense-ui::icons | Audited Phase 4 (fc901f1c); 4 tests |
| [T] | `PreySense.Frontend/Services/AdapterPowerLimitSliderHelper.cs` | 22 | preysense-app::tuning_view_state | Audit pending |
| [T] | `PreySense.Frontend/Services/ApplicationHotkeys.cs` | 138 | preysense-app::hotkey_codes | Five hotkey code tests (`32318abc`). Configured global registration pending. |
| [T] | `PreySense.Frontend/Services/AutoHideScope.cs` | 32 | preysense-app::visibility | 2 tests; audit pending |
| [R] | `PreySense.Frontend/Services/BuiltInKeyboardWatcher.cs` | 465 | preysense-app::services::built_in_keyboard_watcher | Raw Input and PnP classification, isolation, wake and disposal tests (`16fc4e83`). Host routing pending. |
| [T] | `PreySense.Frontend/Services/DashboardNavigationFocus.cs` | 146 | preysense-app::navigation_focus | 1 test; audit pending |
| [R] | `PreySense.Frontend/Services/ExperimentalBuild.cs` | 14 | preysense-app::cli | CLI startup and experimental gating tested in `cli.rs` (`32318abc`). |
| [R] | `PreySense.Frontend/Services/FanWindowTelemetry.cs` | 36 | preysense-app::services::fan_window_telemetry | Visible demand, throttling, readout and concurrent disposal tests (`16fc4e83`). Host subscription pending. |
| [R] | `PreySense.Frontend/Services/FnBrightnessEventFilter.cs` | 19 | preysense-app::slider_debounce | Cross-source brightness echo suppression test (`32318abc`). |
| [R] | `PreySense.Frontend/Services/GameArtworkBitmapCache.cs` | 244 | preysense-app::views_hw::artwork_cache | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Services/GameCardArtworkLoader.cs` | 119 | preysense-app::views_hw::artwork_cache / core::games::artwork | Audited Phase 4 (80006cb0, fc901f1c) |
| [R] | `PreySense.Frontend/Services/GameLaunchWatcher.cs` | 799 | preysense-app::services::game_launch_watcher | `ForegroundWinEventHook` and process lookup tested (`c8685d15`). Host install, event drain and session handoff pending. |
| [T] | `PreySense.Frontend/Services/GameStoreLabels.cs` | 18 | preysense-app::game_library_view_state | 2 tests; audit pending |
| [T] | `PreySense.Frontend/Services/HidDeviceArrivalWatcher.cs` | 76 | preysense-app::services::hid_arrival_watcher | Interface broadcasts, subscriptions and thread teardown tested. The host ignores `HidDeviceChanged`. |
| [R] | `PreySense.Frontend/Services/KeyboardHook.cs` | 323 | preysense-app::tray_host | Audited Phase 4 (220e98bb, c8685d15); KeyboardHookThread |
| [R] | `PreySense.Frontend/Services/LatestBackgroundWorker.cs` | 53 | preysense-app::services::latest_background_worker | Coalescing, cancellation, drain, panic and reentrant stop tests (`16fc4e83`). Lighting integration pending. |
| [R] | `PreySense.Frontend/Services/LocalizationService.cs` | 96 | preysense-i18n | 7/7 tests; 7 locales exact key parity |
| [R] | `PreySense.Frontend/Services/ManualModeScheduler.cs` | 114 | preysense-app::manual_mode_scheduler | Cooldown expiry, coalescing and stale request tests (`32318abc`). |
| [R] | `PreySense.Frontend/Services/MarkdownNotesRenderer.cs` | 262 | preysense-app::markdown_notes | Sanitization, tables and UTF-8 boundary tests (`32318abc`). |
| [R] | `PreySense.Frontend/Services/Motion.cs` | 465 | preysense-ui::motion | Audited Phase 4 (fc901f1c); 7 tests |
| [R] | `PreySense.Frontend/Services/NativeWindowBackdrop.cs` | 68 | preysense-ui::window | Audited Phase 4 (fc901f1c); 3 tests |
| [R] | `PreySense.Frontend/Services/OverlayBridge.cs` | 16 | preysense-app::services::overlay_bridge | Audited Phase 4 (220e98bb); lazy D2D/ETW lifecycle |
| [~] | `PreySense.Frontend/Services/OverlayHotkeyRegistration.cs` | 142 | preysense-app::{tray_host, views_hw::overlay_settings} | The host handles overlay actions. It does not register configured shortcuts through the tray registry. |
| [T] | `PreySense.Frontend/Services/OverlayMetricDisplayConverter.cs` | 25 | preysense-app::{formatting, overlay_settings_state} | Audit pending |
| [ ] | `PreySense.Frontend/Services/PopupGlassBackdrop.cs` | 111 |  | Missing: no dedicated popup glass backdrop helper ported |
| [R] | `PreySense.Frontend/Services/PredatorShortcutState.cs` | 114 | preysense-app::hotkey_codes | Tap, chord, deduplication and timestamp tests (`32318abc`). |
| [T] | `PreySense.Frontend/Services/ProcessorPolicyDisplayHelper.cs` | 162 | preysense-app::tuning_view_state | 1 test; audit pending |
| [R] | `PreySense.Frontend/Services/ProductionHardwareService.cs` | 903 | preysense-core::hardware_runtime | Runtime safety audit `1785504b`, lazy MTA and identity tests in `runtime_integration.rs`. Host dispatch wired, optional providers pending. |
| [R] | `PreySense.Frontend/Services/SearchBoxBehavior.cs` | 33 | preysense-ui::controls::inputs | Audited Phase 4 (fc901f1c) |
| [R] | `PreySense.Frontend/Services/SessionPowerWatcher.cs` | 66 | preysense-app::tray_host | Audited Phase 4 (220e98bb, c8685d15) |
| [R] | `PreySense.Frontend/Services/SliderDebounce.cs` | 149 | preysense-app::slider_debounce / preysense-ui::motion | Drag, release, timeout and superseded draft tests (`32318abc`, `fc901f1c`). |
| [T] | `PreySense.Frontend/Services/StartupDiagnostics.cs` | 14 | preysense-app::crash_report | 1 test; audit pending |
| [R] | `PreySense.Frontend/Services/StartupTaskService.cs` | 309 | preysense-app::services::startup_service | Audited Phase 4 (220e98bb); 2 tests; startup_task.rs (`32318abc`) |
| [R] | `PreySense.Frontend/Services/ThemeManager.cs` | 272 | preysense-ui::theme / preysense-config::themes | Audited Phase 4 (fc901f1c, 40019059); 8 tests |
| [R] | `PreySense.Frontend/Services/TranslateConverter.cs` | 23 | preysense-i18n | 7/7 tests; direct typed lookup |
| [R] | `PreySense.Frontend/Services/TranslateExtension.cs` | 38 | preysense-i18n | 7/7 tests; direct typed lookup |
| [R] | `PreySense.Frontend/Services/TrayIconManager.cs` | 258 | preysense-app::tray_host | Audited Phase 4 (220e98bb, c8685d15); 6 tests; 2 menu items |
| [R] | `PreySense.Frontend/Services/TuningCommand.cs` | 94 | preysense-app::cli | Parsing, independent limits and conflict tests (`32318abc`). |
| [R] | `PreySense.Frontend/Services/TuningCommandExecution.cs` | 130 | preysense-app::services::cli_runner | Audited in `c8685d15`. All four execution tests and the `--tune` CLI use the simulator. |
| [R] | `PreySense.Frontend/Services/UiDebouncer.cs` | 41 | preysense-ui::motion | Audited Phase 4 (fc901f1c) |
| [T] | `PreySense.Frontend/Services/UpdateCheckService.cs` | 959 | preysense-core::updater / app::services::http_client | 4 tests in updater/mod.rs; http_client audited [R]; updater audit pending |
| [R] | `PreySense.Frontend/Services/WindowSurfaceDiagnostics.cs` | 44 | preysense-app::services::window_surface_diagnostics | Opt-in capture, redaction and nonblocking recording tests (`16fc4e83`). Host calls pending. |
| [R] | `PreySense.Frontend/Services/WindowSystemShadow.cs` | 349 | preysense-app::services::window_system_shadow | DWM helper with work-area clamping and refresh coalescing tests (`16fc4e83`). Host message integration pending. |
| [R] | `PreySense.Frontend/Services/WindowTransition.cs` | 213 | preysense-ui::motion | Audited Phase 4 (fc901f1c); WindowTransitionState |
| [T] | `PreySense.Frontend/Services/WindowVisibilitySession.cs` | 68 | preysense-app::visibility | 2 tests; audit pending |
| [R] | `PreySense.Frontend/ViewModels/GameCardItem.cs` | 186 | preysense-ui::controls::game_card | Audited Phase 4 (fc901f1c) |
| [T] | `PreySense.Frontend/ViewModels/LightingDeviceEditors.cs` | 42 | preysense-app::lighting_device_state | 1 test; audit pending |
| [R] | `PreySense.Frontend/ViewModels/LightingEditorViewModel.cs` | 760 | preysense-app::lighting_editor_state | Lazy tabs, frame duplication, undo and redo tested in the editor state (`32318abc`). |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.AdapterPowerLimit.cs` | 521 | preysense-app::{app_state, tuning_view_state} | Audit pending; UI in views_hw::mode_settings [R] |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.CpuBoostTuning.cs` | 58 | preysense-app::tuning_view_state | Audit pending |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.CpuThermalLimit.cs` | 28 | preysense-app::tuning_view_state | PROCHOT draft and save semantics tested in the editor (`32318abc`). |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.cs` | 467 | preysense-app::{app_state, dashboard_view_state} | Dirty sections, generation checks and dashboard model tests (`32318abc`). |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.Display.cs` | 580 | preysense-app::views_hw::mode_settings / core::display | Audited Phase 4 (80006cb0, fc901f1c) |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.DisplayTargets.cs` | 171 | preysense-core::display / views_hw::mode_settings | Audited Phase 4 (fc901f1c, 80006cb0) |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.DynamicBarSync.cs` | 24 | preysense-app::views_hw::keyboard | The preview can display synced frames. Live light bar synchronization is pending. |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.Fans.cs` | 1447 | preysense-app::fan_editor_state | Curve, zero RPM and stage boundary tests (`32318abc`), with views audited in `80006cb0`. |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.GameFavorites.cs` | 26 | preysense-app::game_library_view_state | Favorite ordering tests in the library state (`32318abc`). |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.Games.cs` | 664 | preysense-app::game_library_view_state | Grid and sorting helpers audited in `32318abc`. End-to-end library actions still need verification. |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.GameSessionHelpers.cs` | 52 | preysense-app::game_session_guard | Session handoff and rehook tests (`32318abc`). Live foreground hook integration pending. |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.GameTuning.cs` | 226 | preysense-app::game_config_state | 1 test; UI in views_hw::game_config [R] |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.Gpu.cs` | 1241 | preysense-app::views_hw::mode_settings / preysense-gpu | Audited Phase 4 (80006cb0, 9c089e33) |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.GpuBaseline.cs` | 57 | preysense-gpu::{nvml, power_gate} | Audited Phase 4 (9c089e33) |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.GpuModeIndex.cs` | 17 | preysense-app::views_hw::mode_settings | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.GpuPowerCap.cs` | 651 | preysense-gpu::nvpcf / views_hw::mode_settings | Audited Phase 4 (9c089e33, 80006cb0) |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.GpuProfileTarget.cs` | 10 | preysense-app::views_hw::mode_settings | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.KeyboardModeColors.cs` | 117 | preysense-app::views_hw::lighting_settings | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.LcdOverdrive.cs` | 141 | preysense-platform::wmi / views_hw::mode_settings | Audited Phase 4 (fc901f1c, 80006cb0) |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.Lighting.cs` | 1093 | preysense-app::lighting_editor_state | Editor state and keyboard controls exist. The host persists brightness and mode colors without applying them to devices. |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.LightingApply.cs` | 388 | preysense-app::lighting_editor_state | Editor action handling still needs to apply settings through `OemLightingController`. |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.LightingCover.cs` | 136 | preysense-app::views_hw::keyboard | Cover tab, preview and device sinks exist. Host apply pending. |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.LightingDevices.cs` | 870 | preysense-app::lighting_device_state | Device state exists. Controller discovery results still need to reach the host. |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.LightingDevicesApply.cs` | 385 | preysense-app::lighting_device_state | Device state and sinks exist. Host apply and recovery pending. |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.LightingDirection.cs` | 35 | preysense-app::lighting_editor_state | Audit pending |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.ModeTuning.cs` | 121 | preysense-app::tuning_view_state | Audit pending |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.PowerModes.cs` | 678 | preysense-app::app_state | Mode command coalescing and stale generation tests (`32318abc`). |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.ProcessorPolicy.cs` | 446 | preysense-app::tuning_view_state | Audit pending; core::cpu::windows_policy [R] |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.QuickTuning.cs` | 538 | preysense-app::tuning_view_state | Audit pending; UI in views_hw::quick_gaming [R] |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.RequestedTuning.cs` | 29 | preysense-app::app_state | Audit pending |
| [~] | `PreySense.Frontend/ViewModels/MainViewModel.SecondaryLighting.cs` | 752 | preysense-app::views_hw::keyboard | Secondary tabs and previews are integrated. Host apply pending. |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.Services.cs` | 116 | preysense-app::app_state | Audit pending |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.Session.cs` | 570 | preysense-app::app_state | Audit pending |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.Telemetry.cs` | 144 | preysense-app::{app_state, dashboard_view_state} | Audit pending |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.Theme.cs` | 15 | preysense-app::{app_state, theme_choices} | Audit pending |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.Tuning.cs` | 81 | preysense-app::tuning_view_state | Audit pending |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.TuningApply.cs` | 301 | preysense-app::tuning_view_state | Audit pending |
| [T] | `PreySense.Frontend/ViewModels/MainViewModel.TuningCalibration.cs` | 246 | preysense-app::tuning_view_state | Audit pending |
| [R] | `PreySense.Frontend/ViewModels/MainViewModel.UsbCharging.cs` | 44 | preysense-app::views_hw::mode_settings / core::battery | Audited Phase 4 (80006cb0, fc901f1c) |
| [R] | `PreySense.Frontend/Views/BatteryWindow.xaml.cs` | 407 | preysense-app::views::battery_window | Audited Phase 4 (220e98bb) |
| [R] | `PreySense.Frontend/Views/CustomModalDialog.xaml.cs` | 150 | preysense-app::views::custom_modal | Audited Phase 4 (220e98bb) |
| [R] | `PreySense.Frontend/Views/CustomThemeWindow.xaml.cs` | 66 | preysense-app::views::custom_theme | Audited Phase 4 (220e98bb) |
| [R] | `PreySense.Frontend/Views/DiagnosticsWindow.xaml.cs` | 781 | preysense-app::views::diagnostics_window | View audited in `220e98bb` and `c8685d15`. The host snapshot lacks transport health. |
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
| [R] | `PreySense.Frontend/Views/ModeToastWindow.xaml.cs` | 191 | preysense-app::views::mode_toast | Audited Phase 4 (220e98bb) |
| [R] | `PreySense.Frontend/Views/NativeEcStageEditorWindow.xaml.cs` | 368 | preysense-app::views_hw::native_ec_stage_editor | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/OverlaySettingsWindow.xaml.cs` | 269 | preysense-app::views_hw::overlay_settings | Audited Phase 4 (80006cb0) |
| [R] | `PreySense.Frontend/Views/PersonalizationWindow.xaml.cs` | 165 | preysense-app::views::personalization | Base view audited in `220e98bb` and `c8685d15`. Collapsed Boot and capability gating tested in `6c2b1e76`, host action pending. |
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

| Status | File | Keys |
| :---: | --- | ---: |
| [R] | `PreySense.Frontend/Localization/Strings.es-ES.resx` | 1049 |
| [R] | `PreySense.Frontend/Localization/Strings.fr-FR.resx` | 1049 |
| [R] | `PreySense.Frontend/Localization/Strings.hi-IN.resx` | 1049 |
| [R] | `PreySense.Frontend/Localization/Strings.resx` | 1049 |
| [R] | `PreySense.Frontend/Localization/Strings.tr-TR.resx` | 1049 |
| [R] | `PreySense.Frontend/Localization/Strings.zh-CN.resx` | 1049 |
| [R] | `PreySense.Frontend/Localization/Strings.zh-TW.resx` | 1049 |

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
| [ ] | Predator PT14-52T | ZPS (Quanta) / Unextracted | `blocked_protected_sfx` | Blocked protected SFX; unextracted / no deterministic profile test |
| [ ] | Predator PH315-54 | Compal GH53G / GH73G / GH57G / Unversioned (Compal 8051) | `wmi_only_legacy_compal` | Legacy WMI-only Compal; no dedicated deterministic test |
| [ ] | Predator PH315-53 | Compal FH53M / GH53M / ENE Haru | `wmi_only_legacy_ene` | Legacy WMI-only ENE; no dedicated deterministic test |
| [ ] | Predator PH315-52 | Acer Covini CFLH Non-DSx / ITE EC-V14.0 (legacy) | `wmi_only_legacy_quanta` | Legacy WMI-only Quanta; no dedicated deterministic test |
| [T] | Nitro ANV16-41 | Compal JH6FH / Unversioned string (JH6FH) | `actp_verified_wmi_fans` | Deterministic: Compal ProjectHook profile in adapter_power_limit tests; live HW not run |
| [T] | Nitro ANV15-51 | Quanta Nitro (ZYQ / ZYP) / Unextracted | `actp_verified_wmi_fans` | Deterministic: Quanta Nitro ACTP profile in adapter_power_limit tests; live HW not run |
| [ ] | Nitro ANV15-41 | Quanta Nitro / Unextracted | `actp_verified_wmi_fans` | Profile declared in SUPPORTED_ADAPTER_PROFILES; no dedicated model unit test yet |
| [ ] | Nitro ANV15-52 | Quanta Nitro / Unextracted | `actp_verified_wmi_fans` | Profile declared in SUPPORTED_ADAPTER_PROFILES; no dedicated model unit test yet |
| [ ] | Nitro ANV15-42 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Static ACTP / unverified live; no dedicated model unit test yet |
| [ ] | Nitro ANV15-A31 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Static ACTP / unverified live; no dedicated model unit test yet |
| [ ] | Nitro ANV16S-41 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Static ACTP / unverified live; no dedicated model unit test yet |
| [ ] | Nitro ANV16S-61 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Static ACTP / unverified live; no dedicated model unit test yet |
| [T] | Predator PHN16S-I51 | FPACE_PTB / 1.02 | `b002_mmio_and_erm4_verified_wmi_fans` | Deterministic: Panther Lake recognize_platform, B002 MCHBAR, ERAM byte guard tests (eram.rs, runtime_integration.rs); live HW not run |
| [ ] | Nitro ANV16-72 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Static ACTP / unverified live; no dedicated model unit test yet |
| [ ] | Nitro ANV16-61 | Compal ProjectHook / Unextracted | `actp_static_wmi_fans` | Static ACTP / unverified live; no dedicated model unit test yet |
| [ ] | Nitro ANV16-42 | Compal ProjectHook / Unextracted | `unverified_candidate` | Unverified candidate; no dedicated profile or test |
| [T] | Predator PT314-51s | Clubman_TLM / GH47H (Compal EC) / 1.08 | `firmware_qualified_direct_factory_boost` | Deterministic: ClubmanFanReference, CompalFanAdapter, supports_rom_boost in coordinator tests; live HW not run |

## Reference Test Suite (223 .cs files)

| Status | Test File | LOC | Rust Test Target |
| :---: | --- | ---: | --- |
| [~] | `PreySense.Tests/AcerEcHidBacklightTests.cs` | 108 | `devices_and_key_hook_tests.rs` covers set/get and failed reads. Payload edge cases and the live channel probe remain. |
| [R] | `PreySense.Tests/AcerEcLightingCapabilitiesTests.cs` | 36 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/AcerEcLightingProtocolTests.cs` | 141 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/AcerHidLightingCapabilitiesTests.cs` | 29 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/AcerHidLightingProtocolTests.cs` | 46 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [R] | `PreySense.Tests/AcerLightingPipeClientTests.cs` | 55 | `lighting_tests.rs` and `devices_and_key_hook_tests.rs` cover framing, truncation, oversized chunks and identity checks. |
| [R] | `PreySense.Tests/AdapterPowerLimitDiagnosticsInitTests.cs` | 384 | preysense-core::cpu::adapter_power_limit tests |
| [ ] | `PreySense.Tests/AdapterPowerLimitHardwareTests.cs` | 72 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [R] | `PreySense.Tests/AdapterPowerLimitTests.cs` | 744 | preysense-core::cpu::adapter_power_limit tests |
| [ ] | `PreySense.Tests/AdvancedOptimusGameHardwareTests.cs` | 74 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [ ] | `PreySense.Tests/AllDeviceModeLightingTests.cs` | 294 | Missing full parity test (live device I/O, UIA, or dedicated test not ported) |
| [R] | `PreySense.Tests/AppLoggerTests.cs` | 243 | preysense-config/tests/config_suite.rs + app::services::app_logger |
| [R] | `PreySense.Tests/AutomaticDriverTuningTests.cs` | 261 | preysense-driver::msr / peci unit tests |
| [R] | `PreySense.Tests/BatteryCalibrationTests.cs` | 537 | preysense-core::battery unit tests + runtime_integration.rs |
| [R] | `PreySense.Tests/BatteryControlTests.cs` | 75 | preysense-core::battery unit tests + runtime_integration.rs |
| [R] | `PreySense.Tests/BatteryPowerTelemetryTests.cs` | 298 | preysense-core::battery unit tests + runtime_integration.rs |
| [R] | `PreySense.Tests/BatteryWindowTests.cs` | 238 | preysense-app::views::battery_window + views::tests |
| [~] | `PreySense.Tests/BugFixAndOptimizationRegressionTests.cs` | 314 | Partial coverage across audited crate regression tests; no single 1:1 suite |
| [~] | `PreySense.Tests/BuiltInKeyboardWakeTests.cs` | 268 | `built_in_keyboard_watcher.rs` and `keyboard_activity.rs` cover classification, isolation and wake. Cross-hook lighting behavior remains. |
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
| [~] | `PreySense.Tests/EnekRgbSelectionTests.cs` | 170 | `lighting_tests.rs` and `devices_and_key_hook_tests.rs` cover split targets and backoff. Legacy and ambiguous collections need more cases. |
| [~] | `PreySense.Tests/EnekStaticBatchTests.cs` | 40 | `lighting_tests.rs` covers uniform and mixed masks. The device suite covers uniform failure. Mixed-batch failure handling needs a test. |
| [R] | `PreySense.Tests/EventAndSimpleFanTests.cs` | 134 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [T] | `PreySense.Tests/ExperimentalDiagnosticRoutingTests.cs` | 27 | preysense-core::diagnostics unit tests (audit pending) |
| [R] | `PreySense.Tests/ExtendedLightingEditorTests.cs` | 576 | preysense-ui::controls::* / views_hw::keyboard tests |
| [R] | `PreySense.Tests/FactoryBoostTests.cs` | 267 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FactoryFanReferenceTests.cs` | 73 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FallbackPolicyTests.cs` | 56 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanBoostEditorTests.cs` | 35 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanControlCoordinatorTests.cs` | 150 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [ ] | `PreySense.Tests/FanControlSanityHardwareTests.cs` | 276 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [R] | `PreySense.Tests/FanCurveAutonomyTests.cs` | 72 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanCurveFollowerTests.cs` | 456 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanCurveMathParityTests.cs` | 37 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanCurveRestrictionRemovalTests.cs` | 81 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanCurveStorageTests.cs` | 306 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanDefaultRequestTests.cs` | 71 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanHardwareAdaptersTests.cs` | 63 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/FanHardwareProfileRegistryTests.cs` | 93 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [ ] | `PreySense.Tests/FanHotPathLatencyTests.cs` | 552 | Missing full parity test (live device I/O, UIA, or dedicated test not ported) |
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
| [ ] | `PreySense.Tests/HardwareDiagnosticsLayoutTests.cs` | 255 | Missing full parity test (live device I/O, UIA, or dedicated test not ported) |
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
| [~] | `PreySense.Tests/LatestBackgroundWorkerTests.cs` | 383 | `latest_background_worker.rs` covers coalescing, drain, panic and cancellation. Lighting-specific merge and persistence tests remain. |
| [R] | `PreySense.Tests/LcdOverdriveSettingsTests.cs` | 102 | preysense-core::display / platform::wmi / runtime_integration.rs |
| [R] | `PreySense.Tests/LcdOverdriveTests.cs` | 82 | preysense-core::display / platform::wmi / runtime_integration.rs |
| [R] | `PreySense.Tests/LightingDevicePresentationTests.cs` | 82 | preysense-lighting/tests/lighting_tests.rs (protocol and sink coverage) |
| [~] | `PreySense.Tests/LightingDirectionAndDiscoveryTests.cs` | 103 | `devices_and_key_hook_tests.rs` covers discovery, target deduplication and fallback. Full direction and topology cases remain. |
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
| [ ] | `PreySense.Tests/LightingFailureTests.cs` | 40 | Missing full parity test (live device I/O, UIA, or dedicated test not ported) |
| [~] | `PreySense.Tests/LightingIdleEventTests.cs` | 124 | `lighting_tests.rs` covers dimming and `keyboard_activity.rs` covers wake. End-to-end sink and timeout reassertion tests remain. |
| [~] | `PreySense.Tests/LightingIntegrationTests.cs` | 219 | `devices_and_key_hook_tests.rs` covers reactive key reuse and EC sessions. Editor host and catalog integration remain. |
| [R] | `PreySense.Tests/LightingSettingsLayoutTests.cs` | 156 | preysense-app::views_hw::lighting_settings / views_hw::tests |
| [ ] | `PreySense.Tests/LightingSyncEffectTests.cs` | 105 | Missing full parity test (live device I/O, UIA, or dedicated test not ported) |
| [ ] | `PreySense.Tests/LiveFanHardwareValidationTests.cs` | 319 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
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
| [ ] | `PreySense.Tests/PantherLakeI51QualificationTests.cs` | 383 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [ ] | `PreySense.Tests/PassiveGpuPowerStateHardwareTests.cs` | 51 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [R] | `PreySense.Tests/PeciMailboxLayoutTests.cs` | 66 | preysense-driver::msr / peci unit tests |
| [ ] | `PreySense.Tests/PeciMailboxLiveCaptureHardwareTests.cs` | 73 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [R] | `PreySense.Tests/Ph1671DiscoveryTuningAndActpTests.cs` | 321 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [~] | `PreySense.Tests/Ph1672LogoLightingTests.cs` | 197 | `lighting_tests.rs` and the device suite cover Darfon reports and EC logo rollback. Full PH16-72 topology and effect mapping remain. |
| [R] | `PreySense.Tests/Phn1671IntegrationTests.cs` | 391 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/Phn1672FanReferenceTests.cs` | 93 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [ ] | `PreySense.Tests/Phn16s71HardwareValidationTests.cs` | 475 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [ ] | `PreySense.Tests/PopupGlassBackdropTests.cs` | 47 | Missing full parity test (live device I/O, UIA, or dedicated test not ported) |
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
| [~] | `PreySense.Tests/ResumeLightingRecoveryTests.cs` | 430 | The device suite covers PSEE replay and session reset. Host wake sequencing, cancellation and bounded retries remain. |
| [R] | `PreySense.Tests/RuntimeCapabilityArchitectureTests.cs` | 229 | preysense-core::{policy, cpu::*} / driver::epo / runtime_integration.rs |
| [T] | `PreySense.Tests/SelectedTelemetryTests.cs` | 271 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [~] | `PreySense.Tests/SettingSliderRowResponsivenessTests.cs` | 190 | `tuning_view_state.rs`, `slider_debounce.rs` and `motion.rs` test bounds, drag and commit timing. Draft display binding remains. |
| [ ] | `PreySense.Tests/SettingsWindowInitializationTests.cs` | 945 | Missing full parity test (live device I/O, UIA, or dedicated test not ported) |
| [ ] | `PreySense.Tests/SettingValueRowBindingTests.cs` | 75 | Missing full parity test (live device I/O, UIA, or dedicated test not ported) |
| [T] | `PreySense.Tests/SharedHardwareDefinitionsParityTests.cs` | 65 | preysense-defs unit tests (audit pending) |
| [T] | `PreySense.Tests/SharedSystemTelemetryTests.cs` | 169 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [T] | `PreySense.Tests/SharedTelemetryDemandTests.cs` | 167 | preysense-core::telemetry / app::formatting tests (audit pending) |
| [ ] | `PreySense.Tests/SharedUiRegressionTests.cs` | 538 | Missing full parity test (live device I/O, UIA, or dedicated test not ported) |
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
| [ ] | `PreySense.Tests/UI/LightingEditorUiTests.cs` | 2167 | Missing full parity test (live device I/O, UIA, or dedicated test not ported) |
| [T] | `PreySense.Tests/UpdateCheckFrequencyTests.cs` | 407 | preysense-app unit tests (state/helper audit pending) |
| [T] | `PreySense.Tests/UpdateCheckServiceTests.cs` | 839 | preysense-app unit tests (state/helper audit pending) |
| [R] | `PreySense.Tests/UsbChargingTests.cs` | 34 | preysense-core::display / platform::wmi / runtime_integration.rs |
| [ ] | `PreySense.Tests/UsbCPdLiveCaptureHardwareTests.cs` | 175 | Live HW test not run (deterministic guard subset only in core/driver where applicable) |
| [R] | `PreySense.Tests/UsbCPowerSourceUiTests.cs` | 94 | preysense-core::display / platform::wmi / runtime_integration.rs |
| [T] | `PreySense.Tests/WindowsPowerModeRelocationTests.cs` | 80 | preysense-app unit tests (state/helper audit pending) |
| [R] | `PreySense.Tests/WindowsProcessorPolicyTests.cs` | 1074 | preysense-core::{policy, cpu::*} / driver::epo / runtime_integration.rs |
| [~] | `PreySense.Tests/WindowTransitionTests.cs` | 123 | `preysense-ui::motion` covers opaque entry. Reversal and conditional hidden exit cases remain. |
| [T] | `PreySense.Tests/WindowVisibilitySessionTests.cs` | 290 | preysense-app unit tests (state/helper audit pending) |
| [ ] | `PreySense.Tests/WpfTestApplication.cs` | 55 | C#/MSTest/WPF harness only (N/A in Rust) |
| [R] | `PreySense.Tests/ZgrjSoftwareFanControllerTests.cs` | 248 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [R] | `PreySense.Tests/ZoneColorPickerTests.cs` | 38 | preysense-ui::controls::* / views_hw::keyboard tests |
| [T] | `PreySense.Tests/ZpcActpDiagnosticsTests.cs` | 494 | preysense-core::diagnostics unit tests (audit pending) |
| [R] | `PreySense.Tests/ZpcFanReferenceTests.cs` | 59 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |
| [T] | `PreySense.Tests/ZpcFanValidationTests.cs` | 820 | preysense-core::diagnostics unit tests (audit pending) |
| [R] | `PreySense.Tests/ZpcFirmwareFanControllerTests.cs` | 352 | preysense-core::fans::coordinator / quanta / runtime_integration.rs |

