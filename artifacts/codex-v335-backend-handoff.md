# Codex handoff — Cursor backend changes for v3.3.5

Cursor owns EC/hardware. Codex owns UI refinement. Coordinate before overlapping config/UI.

**Verification (2026-12-01):** `PowerSourceModeAndGpuLimitTests` + `HardwareCapabilityDetectionTests` + `EcDiagnosticsReaderTests` + selected `HardwareDiagnosticsTests` — **19 passed** (Release, blame-hang 45s). WPF tests that call `SetModeAsync` for *available* modes must not `.GetResult()` on the dispatcher thread (deadlock with `ApplyModeSwitchAsync` marshaling).

## Already implemented in backend (this cycle)

### Performance mode availability (`ProfileManager`)
- **Battery:** Eco, Quiet, Balanced (firmware-supported only).
- **AC:** Eco, Quiet, Balanced, Performance, Turbo.
- Performance/Turbo remain battery-unavailable.
- Tests: `AcPower_AllowsEcoAndCyclesAllFiveSupportedModes`, `BatteryPower_MarksPerformanceAndTurboTemporarilyUnavailable_NotUnsupported`, plus ProfileManager unit coverage.

**UI follow-up for Codex:** ensure Dashboard tiles, tray, shortcuts, and settings dropdowns show disabled (not hidden) unavailable modes; tooltips explain AC/battery restriction. Verify remembered AC/battery selections still restore correctly with Quiet now valid on battery and Eco valid on AC.

### Direct EC telemetry
- `EcDiagnosticsReader.TryReadThermalTelemetryEram` — coherent CTMP/GTMP/RPM/stage.
- `ProductionHardwareService` prefers EC CTMP + EC RPM per telemetry cycle; WMI RPM fallback; MSR package temp fallback.
- GPU display temperature remains NVIDIA-primary.

### ACTP diagnostics
- Hardware Diagnostics reports charger `InputCurrent` register `0x05DE` as **firmware table units**, not proven electrical amps.
- Do not surface naive watt conversions in UI.

## Still for Codex (UI) + shared migration later
- Remove Slider; global Software/Firmware Custom Control Method; global Software hysteresis/delay/interpolation; per-mode curves retained.
- Fan editor visual refinements (taller graph, segmented controls, etc.).
- Artwork section simplification.
- Config migration for global fan method — **coordinate schema before implementing**.

## Do not
- Expose PSYS/platform PECI writes.
- Claim ACTP register mA × 19.5 V as wall power.
- Ship release without owner authorization.
