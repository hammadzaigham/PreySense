# PreySense Rust Rewrite — Feature-Parity Ledger

**Baseline:** PreySense `v3.4.8.5` at `f6ddc88be338c9af3998cd7cb30c0b65926d4cbd`
**Branch:** `rewrite/rust`
**Status legend:** `[ ]` Not started · `[~]` In progress · `[T]` Implemented + unit tested · `[R]` Reviewed · `[H]` Hardware qualified

## PreySense.Core (177 .cs files -> `preysense-core / driver / gpu / config / defs`)

| Status | Source File | LOC | Target Crate/Module | Notes |
| :---: | --- | ---: | --- | --- |
| [ ] | `PreySense.Core/Battery/BatteryCalibration.cs` | 685 | | |
| [ ] | `PreySense.Core/Battery/BatteryControl.cs` | 83 | | |
| [ ] | `PreySense.Core/Battery/BatteryDetails.cs` | 56 | | |
| [ ] | `PreySense.Core/Battery/BatteryPowerTelemetry.cs` | 577 | | |
| [ ] | `PreySense.Core/Configuration/AtomicJsonDocumentStore.cs` | 68 | | |
| [ ] | `PreySense.Core/Configuration/ConfigurationChange.cs` | 39 | | |
| [ ] | `PreySense.Core/Configuration/ConfigurationService.cs` | 895 | | |
| [ ] | `PreySense.Core/Configuration/CpuThermalLimitSettings.cs` | 7 | | |
| [ ] | `PreySense.Core/Configuration/DpapiStringProtector.cs` | 21 | | |
| [ ] | `PreySense.Core/Configuration/FanConfig.cs` | 147 | | |
| [ ] | `PreySense.Core/Configuration/HotkeyConfig.cs` | 80 | | |
| [ ] | `PreySense.Core/Configuration/KeyboardShortcut.cs` | 80 | | |
| [ ] | `PreySense.Core/Configuration/LightingConfig.cs` | 105 | | |
| [ ] | `PreySense.Core/Configuration/OverlayConfig.cs` | 164 | | |
| [ ] | `PreySense.Core/Configuration/OverlayMetricCoupling.cs` | 145 | | |
| [ ] | `PreySense.Core/Configuration/PredatorShortcutKeys.cs` | 57 | | |
| [ ] | `PreySense.Core/Configuration/PreySenseConfig.cs` | 180 | | |
| [ ] | `PreySense.Core/Configuration/ThemePalettes.cs` | 92 | | |
| [ ] | `PreySense.Core/Configuration/TuningConfig.cs` | 254 | | |
| [ ] | `PreySense.Core/Diagnostics/CompassFanValidation.cs` | 337 | | |
| [ ] | `PreySense.Core/Diagnostics/DiagnosticReportSanitizer.cs` | 94 | | |
| [ ] | `PreySense.Core/Diagnostics/HardwareDiagnosticsModels.cs` | 251 | | |
| [ ] | `PreySense.Core/Diagnostics/HardwareDiagnosticsService.cs` | 1351 | | |
| [ ] | `PreySense.Core/Diagnostics/ZpcFanValidation.cs` | 959 | | |
| [ ] | `PreySense.Core/Display/DisplayManager.cs` | 276 | | |
| [ ] | `PreySense.Core/Display/DisplayTargets.cs` | 94 | | |
| [ ] | `PreySense.Core/Display/InternalDisplay.cs` | 247 | | |
| [ ] | `PreySense.Core/Display/RgbProfile.cs` | 17 | | |
| [ ] | `PreySense.Core/Driver/CpuPowerLimitConfiguration.cs` | 115 | | |
| [ ] | `PreySense.Core/Driver/GpuPowerBaseline.cs` | 24 | | |
| [ ] | `PreySense.Core/Driver/GpuPowerLimitConfiguration.cs` | 6 | | |
| [ ] | `PreySense.Core/Games/GameArtworkService.cs` | 1107 | | |
| [ ] | `PreySense.Core/Games/GameDirectoryScanner.cs` | 399 | | |
| [ ] | `PreySense.Core/Games/GameLauncher.cs` | 545 | | |
| [ ] | `PreySense.Core/Games/GameMetadataHelper.cs` | 474 | | |
| [ ] | `PreySense.Core/Games/GameProfileMatcher.cs` | 86 | | |
| [ ] | `PreySense.Core/Games/GameSessionCoordinator.cs` | 250 | | |
| [ ] | `PreySense.Core/Games/GameStoreDiscovery.cs` | 98 | | |
| [ ] | `PreySense.Core/Games/LocalStoreImporters.cs` | 988 | | |
| [ ] | `PreySense.Core/Games/SteamLibraryImporter.cs` | 451 | | |
| [ ] | `PreySense.Core/Gpu/GpuClockReading.cs` | 7 | | |
| [ ] | `PreySense.Core/Gpu/GpuModeCapabilities.cs` | 287 | | |
| [ ] | `PreySense.Core/Gpu/GpuPowerCap.cs` | 302 | | |
| [ ] | `PreySense.Core/Gpu/GpuSensorSupply.cs` | 23 | | |
| [ ] | `PreySense.Core/Gpu/NvapiThermal.cs` | 105 | | |
| [ ] | `PreySense.Core/Gpu/NvidiaDdsService.cs` | 403 | | |
| [ ] | `PreySense.Core/Gpu/NvidiaGpuControl.cs` | 433 | | |
| [ ] | `PreySense.Core/Gpu/NvmlHelper.cs` | 236 | | |
| [ ] | `PreySense.Core/Hardware/AcerEcHidBacklight.cs` | 213 | | |
| [ ] | `PreySense.Core/Hardware/AcerEramRegion.cs` | 254 | | |
| [ ] | `PreySense.Core/Hardware/AcerErm4Table.cs` | 140 | | |
| [ ] | `PreySense.Core/Hardware/AcerModel.cs` | 60 | | |
| [ ] | `PreySense.Core/Hardware/AcerOperatingModeTiming.cs` | 11 | | |
| [ ] | `PreySense.Core/Hardware/AcerWmi.cs` | 61 | | |
| [ ] | `PreySense.Core/Hardware/AdapterPowerLimitService.cs` | 915 | | |
| [ ] | `PreySense.Core/Hardware/CpuAdvancedTuning.cs` | 168 | | |
| [ ] | `PreySense.Core/Hardware/CpuDriverRuntime.cs` | 136 | | |
| [ ] | `PreySense.Core/Hardware/CpuPowerLimitController.cs` | 638 | | |
| [ ] | `PreySense.Core/Hardware/CpuProchotReadback.cs` | 58 | | |
| [ ] | `PreySense.Core/Hardware/CpuTelemetryReader.cs` | 531 | | |
| [ ] | `PreySense.Core/Hardware/CpuThermalLimitController.cs` | 179 | | |
| [ ] | `PreySense.Core/Hardware/CpuTurboFrequencyLimits.cs` | 136 | | |
| [ ] | `PreySense.Core/Hardware/DeviceHelper.cs` | 269 | | |
| [ ] | `PreySense.Core/Hardware/DisplayPowerStateCache.cs` | 26 | | |
| [ ] | `PreySense.Core/Hardware/DriverFactoryCalibration.cs` | 160 | | |
| [ ] | `PreySense.Core/Hardware/EcDiagnosticsReader.cs` | 624 | | |
| [ ] | `PreySense.Core/Hardware/EcPowerInletTelemetry.cs` | 192 | | |
| [ ] | `PreySense.Core/Hardware/EcThermalTelemetrySelection.cs` | 98 | | |
| [ ] | `PreySense.Core/Hardware/EnekRgbClient.cs` | 647 | | |
| [ ] | `PreySense.Core/Hardware/GeneratedHardwareDefinitions.g.cs` | 105 | | |
| [ ] | `PreySense.Core/Hardware/HidArrivalHub.cs` | 44 | | |
| [ ] | `PreySense.Core/Hardware/HidModeKeyWatcher.cs` | 785 | | |
| [ ] | `PreySense.Core/Hardware/HotkeyCodeTable.cs` | 69 | | |
| [ ] | `PreySense.Core/Hardware/HotkeyCoordinator.cs` | 79 | | |
| [ ] | `PreySense.Core/Hardware/ICpuDriverBackend.cs` | 45 | | |
| [ ] | `PreySense.Core/Hardware/IntelMchbarLayouts.cs` | 151 | | |
| [ ] | `PreySense.Core/Hardware/IntelTccTempMasks.cs` | 94 | | |
| [ ] | `PreySense.Core/Hardware/IPhysicalMemoryByteAccess.cs` | 15 | | |
| [ ] | `PreySense.Core/Hardware/LcdOverdriveControl.cs` | 27 | | |
| [ ] | `PreySense.Core/Hardware/PeciMailboxLayout.cs` | 85 | | |
| [ ] | `PreySense.Core/Hardware/PreySenseDriverBackend.cs` | 689 | | |
| [ ] | `PreySense.Core/Hardware/PreySenseDriverExtractor.cs` | 101 | | |
| [ ] | `PreySense.Core/Hardware/PreySenseDriverService.cs` | 233 | | |
| [ ] | `PreySense.Core/Hardware/ThreadAffinityScope.cs` | 126 | | |
| [ ] | `PreySense.Core/Hardware/TurboKeyWatcher.cs` | 286 | | |
| [ ] | `PreySense.Core/Hardware/Win32PreySenseDriverDeviceOperations.cs` | 509 | | |
| [ ] | `PreySense.Core/Hardware/WindowsPowerModeService.cs` | 60 | | |
| [ ] | `PreySense.Core/Hardware/WmiController.cs` | 1037 | | |
| [ ] | `PreySense.Core/Hardware/WmiController.Fans.cs` | 339 | | |
| [ ] | `PreySense.Core/Hardware/WmiController.PowerSource.cs` | 25 | | |
| [ ] | `PreySense.Core/Input/KeyboardActivity.cs` | 136 | | |
| [ ] | `PreySense.Core/Logging/AppLogger.cs` | 579 | | |
| [ ] | `PreySense.Core/Mode/ClubmanFanReference.cs` | 89 | | |
| [ ] | `PreySense.Core/Mode/CompalFanBoost.cs` | 117 | | |
| [ ] | `PreySense.Core/Mode/CompalFanCurve.cs` | 155 | | |
| [ ] | `PreySense.Core/Mode/CompassFanController.cs` | 393 | | |
| [ ] | `PreySense.Core/Mode/CompassFanProbeTransaction.cs` | 148 | | |
| [ ] | `PreySense.Core/Mode/CompassFanReference.cs` | 151 | | |
| [ ] | `PreySense.Core/Mode/CompassFanRpmWindow.cs` | 19 | | |
| [ ] | `PreySense.Core/Mode/CompassFanTableCompiler.cs` | 309 | | |
| [ ] | `PreySense.Core/Mode/CompassFanTransition.cs` | 67 | | |
| [ ] | `PreySense.Core/Mode/CpuEfficiencyTopology.cs` | 177 | | |
| [ ] | `PreySense.Core/Mode/DirectEcFanBoostController.cs` | 276 | | |
| [ ] | `PreySense.Core/Mode/DiscoveryFanReference.cs` | 147 | | |
| [ ] | `PreySense.Core/Mode/DiscoveryFirmwareFanController.cs` | 170 | | |
| [ ] | `PreySense.Core/Mode/EcFanPolicy.cs` | 30 | | |
| [ ] | `PreySense.Core/Mode/EtronFanAdapter.cs` | 125 | | |
| [ ] | `PreySense.Core/Mode/EtronFanReference.cs` | 42 | | |
| [ ] | `PreySense.Core/Mode/FactoryFanReference.cs` | 309 | | |
| [ ] | `PreySense.Core/Mode/FanControlAuthority.cs` | 69 | | |
| [ ] | `PreySense.Core/Mode/FanControlCoordinator.cs` | 167 | | |
| [ ] | `PreySense.Core/Mode/FanControlDiagnostics.cs` | 65 | | |
| [ ] | `PreySense.Core/Mode/FanCurveFollower.cs` | 727 | | |
| [ ] | `PreySense.Core/Mode/FanCurveProfile.cs` | 635 | | |
| [ ] | `PreySense.Core/Mode/FanHardwareAdapters.cs` | 288 | | |
| [ ] | `PreySense.Core/Mode/FanHardwareCapabilities.cs` | 156 | | |
| [ ] | `PreySense.Core/Mode/FanHardwareProfile.cs` | 184 | | |
| [ ] | `PreySense.Core/Mode/FanReferenceResolver.cs` | 469 | | |
| [ ] | `PreySense.Core/Mode/FanStage.cs` | 109 | | |
| [ ] | `PreySense.Core/Mode/GameModeSession.cs` | 19 | | |
| [ ] | `PreySense.Core/Mode/GameProfile.cs` | 82 | | |
| [ ] | `PreySense.Core/Mode/IFanHardwareAdapter.cs` | 19 | | |
| [ ] | `PreySense.Core/Mode/IntelCpuTemperature.cs` | 52 | | |
| [ ] | `PreySense.Core/Mode/IntelCpuVoltage.cs` | 27 | | |
| [ ] | `PreySense.Core/Mode/IntelDttConfigCodec.cs` | 535 | | |
| [ ] | `PreySense.Core/Mode/IntelEpoOverrideService.cs` | 623 | | |
| [ ] | `PreySense.Core/Mode/LzmaAloneCodec.cs` | 430 | | |
| [ ] | `PreySense.Core/Mode/MacanFanReference.cs` | 127 | | |
| [ ] | `PreySense.Core/Mode/NativeEcFanTableController.cs` | 1142 | | |
| [ ] | `PreySense.Core/Mode/NativeEcFanTableController.Macan.cs` | 150 | | |
| [ ] | `PreySense.Core/Mode/NativeEcSimulator.cs` | 104 | | |
| [ ] | `PreySense.Core/Mode/NativeFanTableLayout.cs` | 417 | | |
| [ ] | `PreySense.Core/Mode/Phn1672FanReference.cs` | 187 | | |
| [ ] | `PreySense.Core/Mode/PowerLimitController.cs` | 97 | | |
| [ ] | `PreySense.Core/Mode/ProfileManager.cs` | 195 | | |
| [ ] | `PreySense.Core/Mode/QuantaFanLayoutSupport.cs` | 254 | | |
| [ ] | `PreySense.Core/Mode/SoftwareGpuThermalPolicy.cs` | 55 | | |
| [ ] | `PreySense.Core/Mode/WindowsCpuBoostPolicy.cs` | 77 | | |
| [ ] | `PreySense.Core/Mode/WindowsPowerPolicy.cs` | 64 | | |
| [ ] | `PreySense.Core/Mode/WindowsProcessorPolicy.cs` | 742 | | |
| [ ] | `PreySense.Core/Mode/ZgrjSoftwareFanController.cs` | 225 | | |
| [ ] | `PreySense.Core/Mode/ZpcFanProbeTransaction.cs` | 1049 | | |
| [ ] | `PreySense.Core/Mode/ZpcFanReference.cs` | 132 | | |
| [ ] | `PreySense.Core/Mode/ZpcFanTableCompiler.cs` | 510 | | |
| [ ] | `PreySense.Core/Mode/ZpcFirmwareFanController.cs` | 330 | | |
| [ ] | `PreySense.Core/Mode/ZpdFanReference.cs` | 30 | | |
| [ ] | `PreySense.Core/ReleaseVersion.cs` | 11 | | |
| [ ] | `PreySense.Core/Rgb/AcerEcLightingCapabilities.cs` | 39 | | |
| [ ] | `PreySense.Core/Rgb/AcerEcLightingDevice.cs` | 767 | | |
| [ ] | `PreySense.Core/Rgb/AcerEcLightingProtocol.cs` | 171 | | |
| [ ] | `PreySense.Core/Rgb/AcerHidLightingCapabilities.cs` | 65 | | |
| [ ] | `PreySense.Core/Rgb/AcerHidLightingDevice.cs` | 199 | | |
| [ ] | `PreySense.Core/Rgb/AcerHidLightingProtocol.cs` | 94 | | |
| [ ] | `PreySense.Core/Rgb/AcerLightingPipeClient.cs` | 188 | | |
| [ ] | `PreySense.Core/Rgb/AcerLightingTransportGate.cs` | 7 | | |
| [ ] | `PreySense.Core/Rgb/DarfonCoverLogoDevice.cs` | 260 | | |
| [ ] | `PreySense.Core/Rgb/LightingDeviceInfo.cs` | 220 | | |
| [ ] | `PreySense.Core/Rgb/LightingTransportSinks.cs` | 450 | | |
| [ ] | `PreySense.Core/Rgb/ModeKeyLighting.cs` | 109 | | |
| [ ] | `PreySense.Core/Rgb/OemLightingController.cs` | 635 | | |
| [ ] | `PreySense.Core/Rgb/OemUsbLightingDevice.cs` | 322 | | |
| [ ] | `PreySense.Core/Rgb/OemUsbLightingModes.cs` | 199 | | |
| [ ] | `PreySense.Core/Rgb/OemUsbLightingProtocol.cs` | 185 | | |
| [ ] | `PreySense.Core/Rgb/PreySenseKeyPressSource.cs` | 49 | | |
| [ ] | `PreySense.Core/Services/AsyncChangeSignal.cs` | 26 | | |
| [ ] | `PreySense.Core/Services/CpuUsageMonitor.cs` | 487 | | |
| [ ] | `PreySense.Core/Services/ForegroundWindowEvents.cs` | 41 | | |
| [ ] | `PreySense.Core/Services/GpuDisplayPolicyGate.cs` | 24 | | |
| [ ] | `PreySense.Core/Services/HardwareOperationGate.cs` | 28 | | |
| [ ] | `PreySense.Core/Services/IHardwareService.cs` | 189 | | |
| [ ] | `PreySense.Core/Services/MockHardwareService.cs` | 150 | | |
| [ ] | `PreySense.Core/Services/RuntimeCapabilityState.cs` | 106 | | |
| [ ] | `PreySense.Core/Services/SystemMemoryMonitor.cs` | 95 | | |
| [ ] | `PreySense.Core/Services/TelemetryCollector.cs` | 97 | | |
| [ ] | `PreySense.Core/Services/TelemetryCoordinator.cs` | 567 | | |
| [ ] | `PreySense.Core/Services/TelemetryMetrics.cs` | 72 | | |
| [ ] | `PreySense.Core/Services/TemperatureDisplay.cs` | 49 | | |

## PreySense.GpuPower (16 .cs files -> `preysense-gpu`)

| Status | Source File | LOC | Target Crate/Module | Notes |
| :---: | --- | ---: | --- | --- |
| [T] | `PreySense.GpuPower/Core/Policy.cs` | 21 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Runtime.Windows/BootSession.cs` | 19 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Runtime.Windows/WindowsRawRmSession.cs` | 562 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Runtime/RawRmAbi.cs` | 59 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Runtime/RawRmChannel.cs` | 22 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Runtime/RawRmPacket.cs` | 40 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Runtime/RecoveryAcknowledgement.cs` | 4 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Runtime/RecoveryTransitions.cs` | 20 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Runtime/RuntimeClient.cs` | 25 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Runtime/RuntimeControl.cs` | 303 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Runtime/RuntimeCoordinator.cs` | 181 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Runtime/RuntimeRecovery.cs` | 104 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Windows/NativeGpuMetrics.cs` | 154 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Windows/NativeRuntimeTransport.cs` | 391 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Windows/ReadOnlyReader.cs` | 7 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |
| [T] | `PreySense.GpuPower/Windows/WindowsAdapters.cs` | 27 | `preysense-gpu` | Merged; 21/21 tests pass; D2 auditing |

## PreySense.Lighting (53 .cs files -> `preysense-lighting`)

| Status | Source File | LOC | Target Crate/Module | Notes |
| :---: | --- | ---: | --- | --- |
| [T] | `PreySense.Lighting/Engine/HardwarePreviewEffects.cs` | 183 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Engine/ILightingTransportSink.cs` | 113 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Engine/PerKeyEffects.cs` | 39 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Engine/PreciseTimer.cs` | 36 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Engine/ScreenGrid.cs` | 73 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Engine/UnifiedLightingEngine.cs` | 1603 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Engine/WindowsScreenCapture.cs` | 149 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Layout/OemKeyBridge.cs` | 152 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Layout/ThreeZoneLayout.cs` | 84 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Layout/ZoneLayout.cs` | 108 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/ScreenMirrorEffects.cs` | 37 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/SpatialEffects.cs` | 95 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Audio/BeatDetector.cs` | 42 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Audio/DemoAudio.cs` | 47 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Audio/IAudioSpectrum.cs` | 24 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Audio/LoopbackSpectrum.cs` | 92 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Audio/OutputMeter.cs` | 46 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Audio/SpectrumAnalyzer.cs` | 147 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Input/IKeyPressSource.cs` | 10 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Input/SpecialKeys.cs` | 48 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Input/WindowsKeyHook.cs` | 84 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Layout/KeyMap.cs` | 58 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Layout/LaptopLayouts.cs` | 149 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Layout/PhysicalLayout.cs` | 91 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Layout/ScanCodes.cs` | 57 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/AnimatedEffects.cs` | 396 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/AnimationStarters.cs` | 74 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Collections/AmbientEffects.cs` | 197 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Collections/CelebrationEffects.cs` | 190 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Collections/HandyEffects.cs` | 146 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Collections/MusicCollection.cs` | 309 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Collections/NatureCollection.cs` | 314 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Collections/PatternEffects.cs` | 259 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Collections/RetroEffects.cs` | 375 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Collections/SciFiEffects.cs` | 278 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Collections/SpaceEffects.cs` | 265 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Collections/TypingCollection.cs` | 272 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/EffectKit.cs` | 130 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/EffectMath.cs` | 65 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Effects.cs` | 343 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Frame.cs` | 22 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/IEffect.cs` | 87 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/KeyAnimation.cs` | 339 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/LedCurve.cs` | 28 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/MoreZoneEffects.cs` | 209 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/NitroEffects.cs` | 463 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/Rgb.cs` | 63 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/StartupShow.cs` | 98 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Lighting/TypingEffects.cs` | 273 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Profiles/AnimationStore.cs` | 102 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Profiles/Profile.cs` | 97 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Profiles/ProfileStore.cs` | 92 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |
| [T] | `PreySense.Lighting/Upstream/Profiles/SharedAnimations.cs` | 112 | `preysense-lighting` | Merged (16/16); 60 FPS, IAudioMeterInformation, doc_bridge |

## PreySense.Overlay (18 .cs files -> `preysense-overlay`)

| Status | Source File | LOC | Target Crate/Module | Notes |
| :---: | --- | ---: | --- | --- |
| [T] | `PreySense.Overlay/AppConfig.cs` | 52 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/CpuThrottleReasonText.cs` | 40 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/EtwFpsMonitor.cs` | 482 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/GpuThrottleReasonText.cs` | 46 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/GraphicsExtensions.cs` | 28 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/HardwareControl.cs` | 90 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/HardwareOverlay.cs` | 408 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/HardwareOverlay.Foreground.cs` | 77 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/HardwareOverlay.Graphs.cs` | 191 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/HardwareOverlay.Layout.cs` | 354 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/HardwareOverlay.Lifecycle.cs` | 180 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/HardwareOverlay.PositionAndStyle.cs` | 226 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/HardwareOverlay.Rendering.cs` | 346 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/HardwareOverlayManager.cs` | 76 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/NativeMethods.cs` | 86 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/OsdNativeForm.cs` | 252 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/TelemetryGraphValue.cs` | 23 | `preysense-overlay` | Merged; 23/23 tests pass |
| [T] | `PreySense.Overlay/TelemetryText.cs` | 15 | `preysense-overlay` | Merged; 23/23 tests pass |

## PreySense.Frontend (150 .cs files -> `preysense-ui / preysense-app / preysense-i18n`)

| Status | Source File | LOC | Target Crate/Module | Notes |
| :---: | --- | ---: | --- | --- |
| [ ] | `PreySense.Frontend/App.xaml.cs` | 426 | | |
| [ ] | `PreySense.Frontend/AssemblyInfo.cs` | 9 | | |
| [ ] | `PreySense.Frontend/Controls/ColorSwatchPicker.xaml.cs` | 77 | | |
| [ ] | `PreySense.Frontend/Controls/ColorWheelControl.cs` | 297 | | |
| [ ] | `PreySense.Frontend/Controls/CpuPowerLimitSliderRow.cs` | 75 | | |
| [ ] | `PreySense.Frontend/Controls/GameArtworkFrame.cs` | 50 | | |
| [ ] | `PreySense.Frontend/Controls/GameRowScrollViewer.cs` | 84 | | |
| [ ] | `PreySense.Frontend/Controls/LabeledTabSwitcher.cs` | 106 | | |
| [ ] | `PreySense.Frontend/Controls/Lighting/AnimationEditorPanel.xaml.cs` | 1376 | | |
| [ ] | `PreySense.Frontend/Controls/Lighting/ColorEditorPanel.xaml.cs` | 425 | | |
| [ ] | `PreySense.Frontend/Controls/Lighting/ContinuousHeliosLightBarArtwork.cs` | 178 | | |
| [ ] | `PreySense.Frontend/Controls/Lighting/EffectGalleryPanel.xaml.cs` | 555 | | |
| [ ] | `PreySense.Frontend/Controls/Lighting/EffectThumbnailControl.cs` | 187 | | |
| [ ] | `PreySense.Frontend/Controls/Lighting/LightingStudioModels.cs` | 495 | | |
| [ ] | `PreySense.Frontend/Controls/Lighting/LocalLightingEditorHost.cs` | 795 | | |
| [ ] | `PreySense.Frontend/Controls/Lighting/SecondaryDevicePreview.cs` | 1078 | | |
| [ ] | `PreySense.Frontend/Controls/NativeFanStageGraph.cs` | 460 | | |
| [ ] | `PreySense.Frontend/Controls/PortraitGameCard.xaml.cs` | 137 | | |
| [ ] | `PreySense.Frontend/Controls/RectangularSwitch.cs` | 47 | | |
| [ ] | `PreySense.Frontend/Controls/RgbKeyboardLayout.cs` | 1342 | | |
| [ ] | `PreySense.Frontend/Controls/SettingActionRow.xaml.cs` | 70 | | |
| [ ] | `PreySense.Frontend/Controls/SettingDropdownRow.xaml.cs` | 133 | | |
| [ ] | `PreySense.Frontend/Controls/SettingProgressIndicator.xaml.cs` | 58 | | |
| [ ] | `PreySense.Frontend/Controls/SettingSliderRow.xaml.cs` | 397 | | |
| [ ] | `PreySense.Frontend/Controls/SettingSwitchRow.xaml.cs` | 143 | | |
| [ ] | `PreySense.Frontend/Controls/SettingValueRow.xaml.cs` | 305 | | |
| [ ] | `PreySense.Frontend/Controls/ThemeChoices.cs` | 103 | | |
| [ ] | `PreySense.Frontend/Controls/ThemedIcon.cs` | 109 | | |
| [ ] | `PreySense.Frontend/Controls/WindowTitleBar.xaml.cs` | 101 | | |
| [ ] | `PreySense.Frontend/Controls/WpfFanCurveControl.cs` | 814 | | |
| [ ] | `PreySense.Frontend/Localization/Strings.Designer.cs` | 1067 | | |
| [ ] | `PreySense.Frontend/MainWindow.QuickGaming.cs` | 135 | | |
| [ ] | `PreySense.Frontend/MainWindow.Visibility.cs` | 471 | | |
| [ ] | `PreySense.Frontend/MainWindow.xaml.cs` | 422 | | |
| [ ] | `PreySense.Frontend/ModeIconData.cs` | 32 | | |
| [ ] | `PreySense.Frontend/Services/AdapterPowerLimitSliderHelper.cs` | 22 | | |
| [ ] | `PreySense.Frontend/Services/ApplicationHotkeys.cs` | 138 | | |
| [ ] | `PreySense.Frontend/Services/AutoHideScope.cs` | 32 | | |
| [ ] | `PreySense.Frontend/Services/BuiltInKeyboardWatcher.cs` | 465 | | |
| [ ] | `PreySense.Frontend/Services/DashboardNavigationFocus.cs` | 146 | | |
| [ ] | `PreySense.Frontend/Services/ExperimentalBuild.cs` | 14 | | |
| [ ] | `PreySense.Frontend/Services/FanWindowTelemetry.cs` | 36 | | |
| [ ] | `PreySense.Frontend/Services/FnBrightnessEventFilter.cs` | 19 | | |
| [ ] | `PreySense.Frontend/Services/GameArtworkBitmapCache.cs` | 244 | | |
| [ ] | `PreySense.Frontend/Services/GameCardArtworkLoader.cs` | 119 | | |
| [ ] | `PreySense.Frontend/Services/GameLaunchWatcher.cs` | 799 | | |
| [ ] | `PreySense.Frontend/Services/GameStoreLabels.cs` | 18 | | |
| [ ] | `PreySense.Frontend/Services/HidDeviceArrivalWatcher.cs` | 76 | | |
| [ ] | `PreySense.Frontend/Services/KeyboardHook.cs` | 323 | | |
| [ ] | `PreySense.Frontend/Services/LatestBackgroundWorker.cs` | 53 | | |
| [ ] | `PreySense.Frontend/Services/LocalizationService.cs` | 96 | | |
| [ ] | `PreySense.Frontend/Services/ManualModeScheduler.cs` | 114 | | |
| [ ] | `PreySense.Frontend/Services/MarkdownNotesRenderer.cs` | 262 | | |
| [ ] | `PreySense.Frontend/Services/Motion.cs` | 465 | | |
| [ ] | `PreySense.Frontend/Services/NativeWindowBackdrop.cs` | 68 | | |
| [ ] | `PreySense.Frontend/Services/OverlayBridge.cs` | 16 | | |
| [ ] | `PreySense.Frontend/Services/OverlayHotkeyRegistration.cs` | 142 | | |
| [ ] | `PreySense.Frontend/Services/OverlayMetricDisplayConverter.cs` | 25 | | |
| [ ] | `PreySense.Frontend/Services/PopupGlassBackdrop.cs` | 111 | | |
| [ ] | `PreySense.Frontend/Services/PredatorShortcutState.cs` | 114 | | |
| [ ] | `PreySense.Frontend/Services/ProcessorPolicyDisplayHelper.cs` | 162 | | |
| [ ] | `PreySense.Frontend/Services/ProductionHardwareService.cs` | 903 | | |
| [ ] | `PreySense.Frontend/Services/SearchBoxBehavior.cs` | 33 | | |
| [ ] | `PreySense.Frontend/Services/SessionPowerWatcher.cs` | 66 | | |
| [ ] | `PreySense.Frontend/Services/SliderDebounce.cs` | 149 | | |
| [ ] | `PreySense.Frontend/Services/StartupDiagnostics.cs` | 14 | | |
| [ ] | `PreySense.Frontend/Services/StartupTaskService.cs` | 309 | | |
| [ ] | `PreySense.Frontend/Services/ThemeManager.cs` | 272 | | |
| [ ] | `PreySense.Frontend/Services/TranslateConverter.cs` | 23 | | |
| [ ] | `PreySense.Frontend/Services/TranslateExtension.cs` | 38 | | |
| [ ] | `PreySense.Frontend/Services/TrayIconManager.cs` | 258 | | |
| [ ] | `PreySense.Frontend/Services/TuningCommand.cs` | 94 | | |
| [ ] | `PreySense.Frontend/Services/TuningCommandExecution.cs` | 130 | | |
| [ ] | `PreySense.Frontend/Services/UiDebouncer.cs` | 41 | | |
| [ ] | `PreySense.Frontend/Services/UpdateCheckService.cs` | 959 | | |
| [ ] | `PreySense.Frontend/Services/WindowSurfaceDiagnostics.cs` | 44 | | |
| [ ] | `PreySense.Frontend/Services/WindowSystemShadow.cs` | 349 | | |
| [ ] | `PreySense.Frontend/Services/WindowTransition.cs` | 213 | | |
| [ ] | `PreySense.Frontend/Services/WindowVisibilitySession.cs` | 68 | | |
| [ ] | `PreySense.Frontend/ViewModels/GameCardItem.cs` | 186 | | |
| [ ] | `PreySense.Frontend/ViewModels/LightingDeviceEditors.cs` | 42 | | |
| [ ] | `PreySense.Frontend/ViewModels/LightingEditorViewModel.cs` | 760 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.AdapterPowerLimit.cs` | 521 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.CpuBoostTuning.cs` | 58 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.CpuThermalLimit.cs` | 28 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.cs` | 467 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.Display.cs` | 580 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.DisplayTargets.cs` | 171 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.DynamicBarSync.cs` | 24 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.Fans.cs` | 1447 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.GameFavorites.cs` | 26 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.Games.cs` | 664 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.GameSessionHelpers.cs` | 52 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.GameTuning.cs` | 226 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.Gpu.cs` | 1241 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.GpuBaseline.cs` | 57 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.GpuModeIndex.cs` | 17 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.GpuPowerCap.cs` | 651 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.GpuProfileTarget.cs` | 10 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.KeyboardModeColors.cs` | 117 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.LcdOverdrive.cs` | 141 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.Lighting.cs` | 1093 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.LightingApply.cs` | 388 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.LightingCover.cs` | 136 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.LightingDevices.cs` | 870 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.LightingDevicesApply.cs` | 385 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.LightingDirection.cs` | 35 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.ModeTuning.cs` | 121 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.PowerModes.cs` | 678 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.ProcessorPolicy.cs` | 446 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.QuickTuning.cs` | 538 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.RequestedTuning.cs` | 29 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.SecondaryLighting.cs` | 752 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.Services.cs` | 116 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.Session.cs` | 570 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.Telemetry.cs` | 144 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.Theme.cs` | 15 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.Tuning.cs` | 81 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.TuningApply.cs` | 301 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.TuningCalibration.cs` | 246 | | |
| [ ] | `PreySense.Frontend/ViewModels/MainViewModel.UsbCharging.cs` | 44 | | |
| [ ] | `PreySense.Frontend/Views/BatteryWindow.xaml.cs` | 407 | | |
| [ ] | `PreySense.Frontend/Views/CustomModalDialog.xaml.cs` | 150 | | |
| [ ] | `PreySense.Frontend/Views/CustomThemeWindow.xaml.cs` | 66 | | |
| [ ] | `PreySense.Frontend/Views/DiagnosticsWindow.xaml.cs` | 781 | | |
| [ ] | `PreySense.Frontend/Views/FanCurveWindow.Firmware.cs` | 309 | | |
| [ ] | `PreySense.Frontend/Views/FanCurveWindow.xaml.cs` | 876 | | |
| [ ] | `PreySense.Frontend/Views/FanSettingsWindow.xaml.cs` | 20 | | |
| [ ] | `PreySense.Frontend/Views/GameConfigWindow.xaml.cs` | 854 | | |
| [ ] | `PreySense.Frontend/Views/GameDiscoveryDialog.Presentation.cs` | 16 | | |
| [ ] | `PreySense.Frontend/Views/GameDiscoveryDialog.xaml.cs` | 288 | | |
| [ ] | `PreySense.Frontend/Views/GamesLibraryViewport.cs` | 27 | | |
| [ ] | `PreySense.Frontend/Views/GamesWindow.xaml.cs` | 559 | | |
| [ ] | `PreySense.Frontend/Views/HotkeysWindow.xaml.cs` | 214 | | |
| [ ] | `PreySense.Frontend/Views/KeyboardWindow.xaml.cs` | 1035 | | |
| [ ] | `PreySense.Frontend/Views/LauncherRowViewport.cs` | 25 | | |
| [ ] | `PreySense.Frontend/Views/LightingSettingsWindow.xaml.cs` | 35 | | |
| [ ] | `PreySense.Frontend/Views/MetricsWindow.Power.cs` | 126 | | |
| [ ] | `PreySense.Frontend/Views/MetricsWindow.xaml.cs` | 482 | | |
| [ ] | `PreySense.Frontend/Views/ModeSettingsWindow.CpuThermalLimit.cs` | 160 | | |
| [ ] | `PreySense.Frontend/Views/ModeSettingsWindow.xaml.cs` | 946 | | |
| [ ] | `PreySense.Frontend/Views/ModeToastWindow.xaml.cs` | 191 | | |
| [ ] | `PreySense.Frontend/Views/NativeEcStageEditorWindow.xaml.cs` | 368 | | |
| [ ] | `PreySense.Frontend/Views/OverlaySettingsWindow.xaml.cs` | 269 | | |
| [ ] | `PreySense.Frontend/Views/PersonalizationWindow.xaml.cs` | 165 | | |
| [ ] | `PreySense.Frontend/Views/QuickGamingWindow.Controller.cs` | 160 | | |
| [ ] | `PreySense.Frontend/Views/QuickGamingWindow.xaml.cs` | 933 | | |
| [ ] | `PreySense.Frontend/Views/SettingsWindow.xaml.cs` | 190 | | |
| [ ] | `PreySense.Frontend/Views/TuningSettingsWindow.xaml.cs` | 20 | | |
| [ ] | `PreySense.Frontend/Views/UpdateWindow.xaml.cs` | 241 | | |

## Window XAML Surfaces (23 windows/dialogs)

| Status | XAML Surface | LOC | Target View Module | Automation / Accessibility | Notes |
| :---: | --- | ---: | --- | --- | --- |
| [T] | `PreySense.Frontend/MainWindow.xaml` | 507 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/BatteryWindow.xaml` | 98 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/CustomModalDialog.xaml` | 107 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/CustomThemeWindow.xaml` | 85 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/DiagnosticsWindow.xaml` | 373 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/FanCurveWindow.xaml` | 186 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/FanSettingsWindow.xaml` | 32 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/GameConfigWindow.xaml` | 389 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/GameDiscoveryDialog.xaml` | 153 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/GamesWindow.xaml` | 254 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/HotkeysWindow.xaml` | 95 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/KeyboardWindow.xaml` | 890 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/LightingSettingsWindow.xaml` | 99 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/MetricsWindow.xaml` | 222 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/ModeSettingsWindow.xaml` | 390 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/ModeToastWindow.xaml` | 44 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/NativeEcStageEditorWindow.xaml` | 206 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/OverlaySettingsWindow.xaml` | 132 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/PersonalizationWindow.xaml` | 124 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/QuickGamingWindow.xaml` | 329 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/SettingsWindow.xaml` | 127 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/TuningSettingsWindow.xaml` | 97 | `preysense-app` | UIA pending | |
| [T] | `PreySense.Frontend/Views/UpdateWindow.xaml` | 126 | `preysense-app` | UIA pending | |

## Shared Control / Style / Theme / App XAML (25 files)

| Status | XAML File | LOC | Target | Notes |
| :---: | --- | ---: | --- | --- |
| [ ] | `PreySense.Frontend/App.xaml` | 28 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/ColorSwatchPicker.xaml` | 69 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/Lighting/AnimationEditorPanel.xaml` | 615 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/Lighting/ColorEditorPanel.xaml` | 302 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/Lighting/EffectGalleryPanel.xaml` | 191 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/PortraitGameCard.xaml` | 200 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/SettingActionRow.xaml` | 36 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/SettingDropdownRow.xaml` | 79 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/SettingProgressIndicator.xaml` | 31 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/SettingSliderRow.xaml` | 114 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/SettingSwitchRow.xaml` | 61 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/SettingValueRow.xaml` | 55 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Controls/WindowTitleBar.xaml` | 39 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Styles/Colors.xaml` | 106 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Styles/Controls.xaml` | 1840 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Styles/LucideIcons.xaml` | 78 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Styles/Spacing.xaml` | 11 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Styles/Typography.xaml` | 69 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Themes/Ember.xaml` | 16 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Themes/Forest.xaml` | 16 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Themes/Graphite.xaml` | 16 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Themes/Midnight.xaml` | 16 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Themes/Obsidian.xaml` | 16 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Themes/OledBlack.xaml` | 16 | `preysense-ui` | |
| [ ] | `PreySense.Frontend/Themes/Paper.xaml` | 16 | `preysense-ui` | |

## Localization RESX (7 locales -> `preysense-i18n`)

| Status | File | Keys |
| :---: | --- | ---: |
| [T] | `PreySense.Frontend/Localization/Strings.es-ES.resx` | 1049 |
| [T] | `PreySense.Frontend/Localization/Strings.fr-FR.resx` | 1049 |
| [T] | `PreySense.Frontend/Localization/Strings.hi-IN.resx` | 1049 |
| [T] | `PreySense.Frontend/Localization/Strings.resx` | 1049 |
| [T] | `PreySense.Frontend/Localization/Strings.tr-TR.resx` | 1049 |
| [T] | `PreySense.Frontend/Localization/Strings.zh-CN.resx` | 1049 |
| [T] | `PreySense.Frontend/Localization/Strings.zh-TW.resx` | 1049 |

## Embedded & Canonical Assets

| Status | Asset | Bytes | Target | Rule |
| :---: | --- | ---: | --- | --- |
| [T] | `PreySense.Core/Resources/HardwareDefinitions.json` | 5075 | build-time embed/codegen | Byte-for-byte / canonical source |
| [T] | `PreySense.Core/Resources/PreySenseDriver.sys` | 50216 | build-time embed/codegen | Byte-for-byte / canonical source |
| [T] | `PreySense.Core/Resources/Rgb/OemUsbKeyboardLayouts.json.gz` | 5782 | build-time embed/codegen | Byte-for-byte / canonical source |
| [T] | `PreySense.Frontend/appicon.ico` | 79740 | build-time embed/codegen | Byte-for-byte / canonical source |
| [T] | `PreySense.Frontend/Assets/predator_neo_logo.svg` | 382 | build-time embed/codegen | Byte-for-byte / canonical source |
| [T] | `PreySense.Frontend/Styles/LucideIcons.xaml` | 20139 | build-time embed/codegen | Byte-for-byte / canonical source |
| [ ] | `preysense.schema.json` | 38647 | build-time embed/codegen | Byte-for-byte / canonical source |

## Hardware Compatibility Inventory (25 systems)

| Status | Model | Board / EC | Current Status | Notes |
| :---: | --- | --- | --- | --- |
| [ ] | Predator PHN16S-71 | FTYPE_ARX / ZBJ-KQ / 1.08 | `production_verified` | Do not claim validated until live-verified |
| [ ] | Predator PHN16-73 | Macan_ARX / ZBJ-ACD / 1.08 | `newly_production_qualifiable` | Do not claim validated until live-verified |
| [ ] | Predator PH16-73 | Emira_ARX / ZPC / 1.05 | `physical_turbo_ac_fans_and_barrel_actp_230_330` | Do not claim validated until live-verified |
| [ ] | Predator PH18-73 | Vantage_ARX / ZPD / 1.09 | `firmware_qualified_with_physical_baseline` | Do not claim validated until live-verified |
| [ ] | Predator PHN16-71 | Compass_RTX / ZGRJ / 1.05 | `production_verified_native_tables` | Do not claim validated until live-verified |
| [ ] | Predator PHN16-72 | EQE_RTX (SMBIOS) / Compal JH63T / JH83T (EC) / 1.15 (EnE-NMND---- / KaFAN_HEADJH63T; XRAM 0xF750 selects JH63T/JH83T) | `firmware_qualified_direct_factory_boost` | Do not claim validated until live-verified |
| [ ] | Predator PH16-72 | eTron_RTX / ZGWB-E / 1.05 | `firmware_qualified_direct_factory_boost` | Do not claim validated until live-verified |
| [ ] | Predator PH16-71 | Discovery_RTX / 1.06 (ZGRB-E) | `firmware_qualified_native_fans_and_actp` | Do not claim validated until live-verified |
| [ ] | Predator PT14-52T | ZPS (Quanta) / Unextracted | `blocked_protected_sfx` | Do not claim validated until live-verified |
| [ ] | Predator PH315-54 | Compal GH53G / GH73G / GH57G / Unversioned (Compal 8051) | `wmi_only_legacy_compal` | Do not claim validated until live-verified |
| [ ] | Predator PH315-53 | Compal FH53M / GH53M / ENE Haru | `wmi_only_legacy_ene` | Do not claim validated until live-verified |
| [ ] | Predator PH315-52 | Acer Covini CFLH Non-DSx / ITE EC-V14.0 (legacy) | `wmi_only_legacy_quanta` | Do not claim validated until live-verified |
| [ ] | Nitro ANV16-41 | Compal JH6FH / Unversioned string (JH6FH) | `actp_verified_wmi_fans` | Do not claim validated until live-verified |
| [ ] | Nitro ANV15-51 | Quanta Nitro (ZYQ / ZYP) / Unextracted | `actp_verified_wmi_fans` | Do not claim validated until live-verified |
| [ ] | Nitro ANV15-41 | Quanta Nitro / Unextracted | `actp_verified_wmi_fans` | Do not claim validated until live-verified |
| [ ] | Nitro ANV15-52 | Quanta Nitro / Unextracted | `actp_verified_wmi_fans` | Do not claim validated until live-verified |
| [ ] | Nitro ANV15-42 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Do not claim validated until live-verified |
| [ ] | Nitro ANV15-A31 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Do not claim validated until live-verified |
| [ ] | Nitro ANV16S-41 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Do not claim validated until live-verified |
| [ ] | Nitro ANV16S-61 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Do not claim validated until live-verified |
| [ ] | Predator PHN16S-I51 | FPACE_PTB / 1.02 | `b002_mmio_and_erm4_verified_wmi_fans` | Do not claim validated until live-verified |
| [ ] | Nitro ANV16-72 | Quanta Nitro / Unextracted | `actp_static_wmi_fans` | Do not claim validated until live-verified |
| [ ] | Nitro ANV16-61 | Compal ProjectHook / Unextracted | `actp_static_wmi_fans` | Do not claim validated until live-verified |
| [ ] | Nitro ANV16-42 | Compal ProjectHook / Unextracted | `unverified_candidate` | Do not claim validated until live-verified |
| [ ] | Predator PT314-51s | Clubman_TLM / GH47H (Compal EC) / 1.08 | `firmware_qualified_direct_factory_boost` | Do not claim validated until live-verified |

## Reference Test Suite (223 .cs files)

| Status | Test File | LOC | Rust Test Target |
| :---: | --- | ---: | --- |
| [ ] | `PreySense.Tests/AcerEcHidBacklightTests.cs` | 108 | |
| [ ] | `PreySense.Tests/AcerEcLightingCapabilitiesTests.cs` | 36 | |
| [ ] | `PreySense.Tests/AcerEcLightingProtocolTests.cs` | 141 | |
| [ ] | `PreySense.Tests/AcerHidLightingCapabilitiesTests.cs` | 29 | |
| [ ] | `PreySense.Tests/AcerHidLightingProtocolTests.cs` | 46 | |
| [ ] | `PreySense.Tests/AcerLightingPipeClientTests.cs` | 55 | |
| [ ] | `PreySense.Tests/AdapterPowerLimitDiagnosticsInitTests.cs` | 384 | |
| [ ] | `PreySense.Tests/AdapterPowerLimitHardwareTests.cs` | 72 | |
| [ ] | `PreySense.Tests/AdapterPowerLimitTests.cs` | 744 | |
| [ ] | `PreySense.Tests/AdvancedOptimusGameHardwareTests.cs` | 74 | |
| [ ] | `PreySense.Tests/AllDeviceModeLightingTests.cs` | 294 | |
| [ ] | `PreySense.Tests/AppLoggerTests.cs` | 243 | |
| [ ] | `PreySense.Tests/AutomaticDriverTuningTests.cs` | 261 | |
| [ ] | `PreySense.Tests/BatteryCalibrationTests.cs` | 537 | |
| [ ] | `PreySense.Tests/BatteryControlTests.cs` | 75 | |
| [ ] | `PreySense.Tests/BatteryPowerTelemetryTests.cs` | 298 | |
| [ ] | `PreySense.Tests/BatteryWindowTests.cs` | 238 | |
| [ ] | `PreySense.Tests/BugFixAndOptimizationRegressionTests.cs` | 314 | |
| [ ] | `PreySense.Tests/BuiltInKeyboardWakeTests.cs` | 268 | |
| [ ] | `PreySense.Tests/ChiconySpecialKeyTests.cs` | 55 | |
| [ ] | `PreySense.Tests/ClubmanFanReferenceTests.cs` | 65 | |
| [ ] | `PreySense.Tests/ClubmanPlatformCapabilitiesTests.cs` | 142 | |
| [ ] | `PreySense.Tests/ClubmanRgbProtocolTests.cs` | 498 | |
| [ ] | `PreySense.Tests/ColorSwatchPickerTests.cs` | 234 | |
| [ ] | `PreySense.Tests/CompassFanCaptureTests.cs` | 152 | |
| [ ] | `PreySense.Tests/CompassFanControllerTests.cs` | 177 | |
| [ ] | `PreySense.Tests/CompassFanReferenceTests.cs` | 171 | |
| [ ] | `PreySense.Tests/CompressedLightingResourceTests.cs` | 24 | |
| [ ] | `PreySense.Tests/ConfigurationJsonUsabilityTests.cs` | 275 | |
| [ ] | `PreySense.Tests/ConfigurationPersistenceHardeningTests.cs` | 335 | |
| [ ] | `PreySense.Tests/ConfigurationServiceTests.cs` | 336 | |
| [ ] | `PreySense.Tests/CpuAdvancedTuningTests.cs` | 63 | |
| [ ] | `PreySense.Tests/CpuBoostTuningSwitchTests.cs` | 86 | |
| [ ] | `PreySense.Tests/CpuPowerLimitControllerTests.cs` | 510 | |
| [ ] | `PreySense.Tests/CpuProchotReadbackTests.cs` | 130 | |
| [ ] | `PreySense.Tests/CpuTelemetryReaderTests.cs` | 386 | |
| [ ] | `PreySense.Tests/CpuThermalLimitControllerTests.cs` | 173 | |
| [ ] | `PreySense.Tests/CpuUsageMonitorTests.cs` | 311 | |
| [ ] | `PreySense.Tests/DashboardNavigationFocusTests.cs` | 120 | |
| [ ] | `PreySense.Tests/DdsAndGpuModeTests.cs` | 311 | |
| [ ] | `PreySense.Tests/DiscoveryFanReferenceTests.cs` | 191 | |
| [ ] | `PreySense.Tests/DisplayTargetingBaselineTests.cs` | 170 | |
| [ ] | `PreySense.Tests/DriverFactoryCalibrationTests.cs` | 298 | |
| [ ] | `PreySense.Tests/EcDiagnosticsReaderTests.cs` | 315 | |
| [ ] | `PreySense.Tests/EcPowerInletTelemetrySelectionTests.cs` | 250 | |
| [ ] | `PreySense.Tests/EcTemperatureComparisonHardwareTests.cs` | 55 | |
| [ ] | `PreySense.Tests/EcThermalTelemetrySelectionTests.cs` | 146 | |
| [ ] | `PreySense.Tests/EnekRgbSelectionTests.cs` | 170 | |
| [ ] | `PreySense.Tests/EnekStaticBatchTests.cs` | 40 | |
| [ ] | `PreySense.Tests/EventAndSimpleFanTests.cs` | 134 | |
| [ ] | `PreySense.Tests/ExperimentalDiagnosticRoutingTests.cs` | 27 | |
| [ ] | `PreySense.Tests/ExtendedLightingEditorTests.cs` | 576 | |
| [ ] | `PreySense.Tests/FactoryBoostTests.cs` | 267 | |
| [ ] | `PreySense.Tests/FactoryFanReferenceTests.cs` | 73 | |
| [ ] | `PreySense.Tests/FallbackPolicyTests.cs` | 56 | |
| [ ] | `PreySense.Tests/FanBoostEditorTests.cs` | 35 | |
| [ ] | `PreySense.Tests/FanControlCoordinatorTests.cs` | 150 | |
| [ ] | `PreySense.Tests/FanControlSanityHardwareTests.cs` | 276 | |
| [ ] | `PreySense.Tests/FanCurveAutonomyTests.cs` | 72 | |
| [ ] | `PreySense.Tests/FanCurveFollowerTests.cs` | 456 | |
| [ ] | `PreySense.Tests/FanCurveMathParityTests.cs` | 37 | |
| [ ] | `PreySense.Tests/FanCurveRestrictionRemovalTests.cs` | 81 | |
| [ ] | `PreySense.Tests/FanCurveStorageTests.cs` | 306 | |
| [ ] | `PreySense.Tests/FanDefaultRequestTests.cs` | 71 | |
| [ ] | `PreySense.Tests/FanHardwareAdaptersTests.cs` | 63 | |
| [ ] | `PreySense.Tests/FanHardwareProfileRegistryTests.cs` | 93 | |
| [ ] | `PreySense.Tests/FanHotPathLatencyTests.cs` | 552 | |
| [ ] | `PreySense.Tests/FanMaxRpmTests.cs` | 79 | |
| [ ] | `PreySense.Tests/FanModeRuntimeTests.cs` | 1130 | |
| [ ] | `PreySense.Tests/FanReferenceResolverTests.cs` | 313 | |
| [ ] | `PreySense.Tests/FanWindowTelemetryTests.cs` | 64 | |
| [ ] | `PreySense.Tests/FanZeroRpmAnchorTests.cs` | 622 | |
| [ ] | `PreySense.Tests/FirmwareStageEditorTests.cs` | 936 | |
| [ ] | `PreySense.Tests/FnBrightnessStepTests.cs` | 75 | |
| [ ] | `PreySense.Tests/ForegroundShortcutTests.cs` | 159 | |
| [ ] | `PreySense.Tests/GameFanInheritanceTests.cs` | 597 | |
| [ ] | `PreySense.Tests/GameModeTests.cs` | 58 | |
| [ ] | `PreySense.Tests/GameProcessorPolicyTests.cs` | 1596 | |
| [ ] | `PreySense.Tests/Games/ExclusiveGameSessionTests.cs` | 474 | |
| [ ] | `PreySense.Tests/Games/GameArtworkServiceTests.cs` | 905 | |
| [ ] | `PreySense.Tests/Games/GameConfigWindowTests.cs` | 308 | |
| [ ] | `PreySense.Tests/Games/GameDirectoryScannerTests.cs` | 91 | |
| [ ] | `PreySense.Tests/Games/GameDiscoveryDialogTests.cs` | 121 | |
| [ ] | `PreySense.Tests/Games/GameFavoriteOrderingTests.cs` | 20 | |
| [ ] | `PreySense.Tests/Games/GameLauncherAndMatcherTests.cs` | 111 | |
| [ ] | `PreySense.Tests/Games/GameProfileSerializationTests.cs` | 193 | |
| [ ] | `PreySense.Tests/Games/GameStoreDiscoveryTests.cs` | 191 | |
| [ ] | `PreySense.Tests/Games/QuickGamingCardSyncTests.cs` | 1025 | |
| [ ] | `PreySense.Tests/Games/SteamLibraryImporterTests.cs` | 111 | |
| [ ] | `PreySense.Tests/GameTuningTests.cs` | 598 | |
| [ ] | `PreySense.Tests/GpuBaselineAndSummaryTests.cs` | 38 | |
| [ ] | `PreySense.Tests/GpuCapabilityDetectionTests.cs` | 363 | |
| [ ] | `PreySense.Tests/GpuClockTelemetryTests.cs` | 63 | |
| [ ] | `PreySense.Tests/GpuDisplayStateTests.cs` | 838 | |
| [ ] | `PreySense.Tests/GpuPowerCapTests.cs` | 958 | |
| [ ] | `PreySense.Tests/GpuProcessWarningTests.cs` | 178 | |
| [ ] | `PreySense.Tests/HardwareCapabilityDetectionTests.cs` | 179 | |
| [ ] | `PreySense.Tests/HardwareDiagnosticsLayoutTests.cs` | 255 | |
| [ ] | `PreySense.Tests/HardwareDiagnosticsTests.cs` | 588 | |
| [ ] | `PreySense.Tests/HidModeKeyWatcherTests.cs` | 350 | |
| [ ] | `PreySense.Tests/HotkeyModeFilterTests.cs` | 195 | |
| [ ] | `PreySense.Tests/IntegratedFanConfigurationTests.cs` | 62 | |
| [ ] | `PreySense.Tests/IntelEpoOverrideTests.cs` | 600 | |
| [ ] | `PreySense.Tests/KeyboardBrightnessTests.cs` | 209 | |
| [ ] | `PreySense.Tests/KeyboardHookTests.cs` | 298 | |
| [ ] | `PreySense.Tests/KeyboardLayoutTests.cs` | 189 | |
| [ ] | `PreySense.Tests/KeyboardModeColorEditorTests.cs` | 95 | |
| [ ] | `PreySense.Tests/KeyboardShortcutTests.cs` | 148 | |
| [ ] | `PreySense.Tests/LatestBackgroundWorkerTests.cs` | 383 | |
| [ ] | `PreySense.Tests/LcdOverdriveSettingsTests.cs` | 102 | |
| [ ] | `PreySense.Tests/LcdOverdriveTests.cs` | 82 | |
| [ ] | `PreySense.Tests/LightingDevicePresentationTests.cs` | 82 | |
| [ ] | `PreySense.Tests/LightingDirectionAndDiscoveryTests.cs` | 103 | |
| [ ] | `PreySense.Tests/LightingEngine/AnimationSharingTests.cs` | 176 | |
| [ ] | `PreySense.Tests/LightingEngine/AnimationTests.cs` | 212 | |
| [ ] | `PreySense.Tests/LightingEngine/CollectionTests.cs` | 189 | |
| [ ] | `PreySense.Tests/LightingEngine/EffectCustomizationTests.cs` | 307 | |
| [ ] | `PreySense.Tests/LightingEngine/EffectTests.cs` | 125 | |
| [ ] | `PreySense.Tests/LightingEngine/LaptopLayoutTests.cs` | 168 | |
| [ ] | `PreySense.Tests/LightingEngine/LedCurveTests.cs` | 33 | |
| [ ] | `PreySense.Tests/LightingEngine/MusicAnimationTests.cs` | 335 | |
| [ ] | `PreySense.Tests/LightingEngine/NitroEffectTests.cs` | 434 | |
| [ ] | `PreySense.Tests/LightingEngine/ScreenMirrorTests.cs` | 73 | |
| [ ] | `PreySense.Tests/LightingEngine/SharedAnimationTests.cs` | 121 | |
| [ ] | `PreySense.Tests/LightingEngine/UnifiedLightingEngineTests.cs` | 807 | |
| [ ] | `PreySense.Tests/LightingFailureTests.cs` | 40 | |
| [ ] | `PreySense.Tests/LightingIdleEventTests.cs` | 124 | |
| [ ] | `PreySense.Tests/LightingIntegrationTests.cs` | 219 | |
| [ ] | `PreySense.Tests/LightingSettingsLayoutTests.cs` | 156 | |
| [ ] | `PreySense.Tests/LightingSyncEffectTests.cs` | 105 | |
| [ ] | `PreySense.Tests/LiveFanHardwareValidationTests.cs` | 319 | |
| [ ] | `PreySense.Tests/LocalizationTests.cs` | 319 | |
| [ ] | `PreySense.Tests/MacanFanReferenceTests.cs` | 487 | |
| [ ] | `PreySense.Tests/MainWindowTelemetryTests.cs` | 120 | |
| [ ] | `PreySense.Tests/ManualModeSchedulerTests.cs` | 139 | |
| [ ] | `PreySense.Tests/MetricsPowerTests.cs` | 191 | |
| [ ] | `PreySense.Tests/ModeKeyLightingTests.cs` | 122 | |
| [ ] | `PreySense.Tests/ModeSwitchShutdownTests.cs` | 26 | |
| [ ] | `PreySense.Tests/ModeToastThemeTests.cs` | 53 | |
| [ ] | `PreySense.Tests/ModeToastWindowTests.cs` | 36 | |
| [ ] | `PreySense.Tests/MSTestSettings.cs` | 1 | |
| [ ] | `PreySense.Tests/NativeEcFanCapabilityResearchTests.cs` | 510 | |
| [ ] | `PreySense.Tests/NativeEcFanTableTests.cs` | 512 | |
| [ ] | `PreySense.Tests/NativeFanArchitectureAndZpcTests.cs` | 501 | |
| [ ] | `PreySense.Tests/NativeLeadInAndStagePermissionsTests.cs` | 724 | |
| [ ] | `PreySense.Tests/NativeWindowBackdropTests.cs` | 116 | |
| [ ] | `PreySense.Tests/OemUsbLightingModeTests.cs` | 178 | |
| [ ] | `PreySense.Tests/OemUsbLightingProtocolTests.cs` | 203 | |
| [ ] | `PreySense.Tests/OverlayAppearanceTests.cs` | 733 | |
| [ ] | `PreySense.Tests/OverlayEfficiencyTests.cs` | 237 | |
| [ ] | `PreySense.Tests/OverlayThemeTests.cs` | 109 | |
| [ ] | `PreySense.Tests/PantherLakeI51QualificationTests.cs` | 383 | |
| [ ] | `PreySense.Tests/PassiveGpuPowerStateHardwareTests.cs` | 51 | |
| [ ] | `PreySense.Tests/PeciMailboxLayoutTests.cs` | 66 | |
| [ ] | `PreySense.Tests/PeciMailboxLiveCaptureHardwareTests.cs` | 73 | |
| [ ] | `PreySense.Tests/Ph1671DiscoveryTuningAndActpTests.cs` | 321 | |
| [ ] | `PreySense.Tests/Ph1672LogoLightingTests.cs` | 197 | |
| [ ] | `PreySense.Tests/Phn1671IntegrationTests.cs` | 391 | |
| [ ] | `PreySense.Tests/Phn1672FanReferenceTests.cs` | 93 | |
| [ ] | `PreySense.Tests/Phn16s71HardwareValidationTests.cs` | 475 | |
| [ ] | `PreySense.Tests/PopupGlassBackdropTests.cs` | 47 | |
| [ ] | `PreySense.Tests/PowerCommandFailureTests.cs` | 45 | |
| [ ] | `PreySense.Tests/PowerLimitRestrictionRemovalTests.cs` | 120 | |
| [ ] | `PreySense.Tests/PowerModeEventEfficiencyTests.cs` | 101 | |
| [ ] | `PreySense.Tests/PowerPolicyAndFanTests.cs` | 279 | |
| [ ] | `PreySense.Tests/PowerSourceModeAndGpuLimitTests.cs` | 244 | |
| [ ] | `PreySense.Tests/PreySenseDriverBackendTests.cs` | 737 | |
| [ ] | `PreySense.Tests/PreySenseDriverLifecycleTests.cs` | 349 | |
| [ ] | `PreySense.Tests/ProcessorPolicyPowerSourceTests.cs` | 564 | |
| [ ] | `PreySense.Tests/RefreshRateReadbackTests.cs` | 249 | |
| [ ] | `PreySense.Tests/RequiredCalibrationTests.cs` | 45 | |
| [ ] | `PreySense.Tests/ResourceDrivenThemeTests.cs` | 139 | |
| [ ] | `PreySense.Tests/ResumeLightingRecoveryTests.cs` | 430 | |
| [ ] | `PreySense.Tests/RuntimeCapabilityArchitectureTests.cs` | 229 | |
| [ ] | `PreySense.Tests/SelectedTelemetryTests.cs` | 271 | |
| [ ] | `PreySense.Tests/SettingSliderRowResponsivenessTests.cs` | 190 | |
| [ ] | `PreySense.Tests/SettingsWindowInitializationTests.cs` | 945 | |
| [ ] | `PreySense.Tests/SettingValueRowBindingTests.cs` | 75 | |
| [ ] | `PreySense.Tests/SharedHardwareDefinitionsParityTests.cs` | 65 | |
| [ ] | `PreySense.Tests/SharedSystemTelemetryTests.cs` | 169 | |
| [ ] | `PreySense.Tests/SharedTelemetryDemandTests.cs` | 167 | |
| [ ] | `PreySense.Tests/SharedUiRegressionTests.cs` | 538 | |
| [ ] | `PreySense.Tests/SliderDebounceTests.cs` | 173 | |
| [ ] | `PreySense.Tests/SoftwareClosedLoopThermalHardwareTests.cs` | 187 | |
| [ ] | `PreySense.Tests/SoftwareCpuTempFilterTests.cs` | 283 | |
| [ ] | `PreySense.Tests/SoftwareCpuThermalDemandResearchTests.cs` | 341 | |
| [ ] | `PreySense.Tests/SoftwareOwnedAbHardwareTests.cs` | 297 | |
| [ ] | `PreySense.Tests/StartupDiagnosticsTests.cs` | 49 | |
| [ ] | `PreySense.Tests/StartupPreferenceRefreshTests.cs` | 38 | |
| [ ] | `PreySense.Tests/StartupSourceModeTests.cs` | 36 | |
| [ ] | `PreySense.Tests/StartupTaskRegistrationTests.cs` | 306 | |
| [ ] | `PreySense.Tests/SubsystemSimplificationTests.cs` | 126 | |
| [ ] | `PreySense.Tests/TelemetryAndBoostRegressionTests.cs` | 145 | |
| [ ] | `PreySense.Tests/TelemetryCoordinatorTests.cs` | 365 | |
| [ ] | `PreySense.Tests/TelemetryCoordinatorTests.FreshnessAndDemand.cs` | 399 | |
| [ ] | `PreySense.Tests/TelemetryCoordinatorTests.RateLimitingAndTimers.cs` | 326 | |
| [ ] | `PreySense.Tests/TemperatureAndMissingReadingTests.cs` | 46 | |
| [ ] | `PreySense.Tests/TemperatureDisplayTests.cs` | 91 | |
| [ ] | `PreySense.Tests/TestHelpers.cs` | 37 | |
| [ ] | `PreySense.Tests/TestSettingsDirectory.cs` | 62 | |
| [ ] | `PreySense.Tests/ThemeConfigurationTests.cs` | 160 | |
| [ ] | `PreySense.Tests/TrayAndStartupTests.cs` | 228 | |
| [ ] | `PreySense.Tests/TuningCalibrationTests.cs` | 282 | |
| [ ] | `PreySense.Tests/TuningCommandTests.cs` | 62 | |
| [ ] | `PreySense.Tests/TuningLayoutTests.cs` | 105 | |
| [ ] | `PreySense.Tests/TuningNavigationTests.cs` | 41 | |
| [ ] | `PreySense.Tests/UI/LightingEditorUiTests.cs` | 2167 | |
| [ ] | `PreySense.Tests/UpdateCheckFrequencyTests.cs` | 407 | |
| [ ] | `PreySense.Tests/UpdateCheckServiceTests.cs` | 839 | |
| [ ] | `PreySense.Tests/UsbChargingTests.cs` | 34 | |
| [ ] | `PreySense.Tests/UsbCPdLiveCaptureHardwareTests.cs` | 175 | |
| [ ] | `PreySense.Tests/UsbCPowerSourceUiTests.cs` | 94 | |
| [ ] | `PreySense.Tests/WindowsPowerModeRelocationTests.cs` | 80 | |
| [ ] | `PreySense.Tests/WindowsProcessorPolicyTests.cs` | 1074 | |
| [ ] | `PreySense.Tests/WindowTransitionTests.cs` | 123 | |
| [ ] | `PreySense.Tests/WindowVisibilitySessionTests.cs` | 290 | |
| [ ] | `PreySense.Tests/WpfTestApplication.cs` | 55 | |
| [ ] | `PreySense.Tests/ZgrjSoftwareFanControllerTests.cs` | 248 | |
| [ ] | `PreySense.Tests/ZoneColorPickerTests.cs` | 38 | |
| [ ] | `PreySense.Tests/ZpcActpDiagnosticsTests.cs` | 494 | |
| [ ] | `PreySense.Tests/ZpcFanReferenceTests.cs` | 59 | |
| [ ] | `PreySense.Tests/ZpcFanValidationTests.cs` | 820 | |
| [ ] | `PreySense.Tests/ZpcFirmwareFanControllerTests.cs` | 352 | |
