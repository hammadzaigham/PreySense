# Adding Support for a New Laptop Model

PreySense never enables firmware writes or model-specific controls from a brand name or EC chip ID alone. Every new model or EC firmware family must be qualified from firmware/ACPI evidence and registered centrally.

---

## 1. Gather Hardware & Firmware Evidence

1. Collect a full report using [PreySense Probe](../../tools/hardware-research/USER-GUIDE.md) (extract the ZIP and double-click **Create Report**).
2. Extract and inspect the official BIOS/EC update using `tools/hardware-research/extract_sfx_firmware.py`, `analyze_ec_batch.py`, and `tools/extract_factory_fans.py`.
3. Check [compatibility-inventory.json](../hardware/compatibility-inventory.json), [compatibility-matrix.md](../hardware/compatibility-matrix.md), and [equivalence-evidence.md](../hardware/equivalence-evidence.md) to see if the EC matches an existing family (`ZBJ-KQ`, `Macan_ARX`, `ZGRJ`, `ZGRB-E`, `ZPC`, `ZPD`, or `Compal-8051`).

Required evidence for native fan-table support:
- Exact SMBIOS identity (`Model`, `BoardProduct`, `BiosVersion`, `EcVersion`) and EC chip ID.
- Table base address, record count, record size, byte offsets, endianness, and CPU/GPU stage coupling.
- `FANM` / WMI mode-to-slot mapping, cooling group selector (e.g., `XRAM[0x054E]`), and loaded slot register (`0x016F`).
- Safe write ordering, coherent double-read verification, rollback, and exact factory restoration.

---

## 2. Register Shared Constants & Profiles

1. **Shared Definitions (`PreySense.Core/Resources/HardwareDefinitions.json`):**
   - Add any new EC family, platform ID, PCI host bridge ID, or register offsets.
   - Copy to `tools/hardware-research/probe-definitions.json` and regenerate `PreySense.Core/Hardware/GeneratedHardwareDefinitions.g.cs` via `tools/Generate-HardwareDefinitions.ps1`.
2. **Fan Reference & Profile (`PreySense.Core/Mode/`):**
   - Reuse `QuantaFanSlotMapping`, `NativeFanTableBinaryCodec`, and `QuantaEcSnapshotReader` from `QuantaFanLayoutSupport.cs`.
   - Define the `NativeFanTableLayout` (keeping unverified write or restoration capabilities explicitly gated via `NativeWriteCapability` / `NativeRestorationCapability`) and `FanHardwareCapabilities`.
   - Register the model in `FanHardwareProfileRegistry` (`FanHardwareProfileRegistry.AllProfiles` or `GatedProfiles` for ROM-only Compal/ENE models).
   - If a new transport/write sequence is required, implement `IFanHardwareAdapter` and wire it through `FanControlCoordinator` without scattering model checks across ViewModels or UI.
3. **Adapter Power Limits (`PreySense.Core/Hardware/AdapterPowerLimitService.cs`):**
   - Add verified writable ACTP/ProjectHook profiles to `SupportedProfiles` or `IdentityGatedProfiles`, or add read-only diagnostic descriptors to `ReadOnlyDiagnosticProfiles`.
4. **Compatibility Inventory (`docs/hardware/`):**
   - Update `compatibility-inventory.json`, `compatibility-matrix.md`, and `equivalence-evidence.md` with the cross-family qualification result and any remaining blockers.

---

## 3. Add Regression & Parity Coverage

- Add identity matching, table decode/encode round-trip, gate preservation, and restoration tests in `PreySense.Tests/` (see `FanHardwareProfileRegistryTests`, `DiscoveryFanReferenceTests`, `ClubmanFanReferenceTests`).
- Update `test_shared_definitions_parity.py` / `SharedHardwareDefinitionsParityTests` if definitions changed.
- Run the full Release and Python test suites before submitting a PR.
