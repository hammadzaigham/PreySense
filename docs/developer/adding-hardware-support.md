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

1. **Shared Definitions (`resources/HardwareDefinitions.json`):**
   - Add any new EC family, platform ID, PCI host bridge ID, or register offsets.
   - Copy to `tools/hardware-research/probe-definitions.json`; `crates/preysense-defs/build.rs` regenerates Rust constants automatically at compile time.
2. **Fan Reference & Profile (`crates/preysense-core/src/fans/`):**
   - Reuse shared slot mappings, packed table codecs, and coherent snapshot verification helpers.
   - Define the table layout (keeping unverified write or restoration capabilities explicitly gated) and `FanHardwareCapabilities` (using `for_factory_table` when `has_terminal_custom_ceiling` applies).
   - Register the model centrally in the fan profile registry and wire distinct protocols behind thin adapters coordinated by `FanControlCoordinator`—never scatter model checks across UI views.
3. **Adapter Power Limits (`crates/preysense-core/src/cpu/adapter_power_limit.rs`):**
   - Add verified writable ACTP/ProjectHook profiles to the supported/identity-gated lists, or add read-only diagnostic descriptors where writes aren't qualified.
4. **Compatibility Inventory (`docs/hardware/`):**
   - Update `compatibility-inventory.json`, `compatibility-matrix.md`, and `equivalence-evidence.md` with the cross-family qualification result and any remaining blockers.

---

## 3. Add Regression & Parity Coverage

- Add identity matching, table decode/encode round-trip, gate preservation, and restoration tests in `crates/preysense-core/` (unit tests and `tests/runtime_integration.rs`) and `crates/preysense-app/` where UI/editor gating applies.
- Update `tools/hardware-research/test_*.py` parity tests if shared definitions changed.
- Run `cargo clippy --workspace --locked --all-targets -- -D warnings`, `cargo test --workspace --locked`, and `python -m unittest discover -s tools/hardware-research -p "test_*.py"` before submitting a PR.
