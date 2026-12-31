# Acer Predator & Nitro Hardware Compatibility

This list shows what works on each Predator and Nitro laptop we've checked, based on Acer firmware images and real laptop reports. For the raw structured data and detailed proof notes, see [compatibility-inventory.json](compatibility-inventory.json), [equivalence-evidence.md](equivalence-evidence.md), and [decoded-tables/ec-batch-dedup-summary.json](decoded-tables/ec-batch-dedup-summary.json).

**Quick guide to statuses:**
- **Production Verified / Physical:** Tested on a real laptop and working.
- **Firmware Qualified:** Verified from the laptop's official firmware, waiting for real-laptop confirmation on some or all writes.
- **Above-factory Software RPM:** Software custom curves work above the laptop's default curve, without editing its built-in fan table.
- **WMI Fallback Only:** Only standard Auto/Max/power modes are available; custom fan tables aren't supported.
- **Blocked:** Acer's firmware installer is encrypted or unavailable, so we can't inspect it yet.

## Summary Counts

| Metric | Count |
| --- | ---: |
| Retail models investigated | 24 |
| Unique EC images acquired (SHA-256 deduplicated) | 13 |
| Protected SFX packages blocked from offline EC extraction | 3 |
| Decoded EC architectures (`Quanta-ITE-IT5570`, `Compal-8051`, `ENE-Haru-8051`) | 3 |
| Decoded Quanta native fan-table layouts (`12x11`, `11x11`, `11x10`, `12x10`) | 4 |
| Equivalent handler groups identified | 5 |
| Newly production-qualifiable models (`PHN16-73` Macan_ARX EC 1.08) | 1 |
| ZPC models with physically verified Turbo fan control and ACTP restoration | 1 |

## Model Matrix

| Model | Board / EC | EC SHA-256 (prefix) | Native Fan Table | Direct EC Boost | ACTP / Power | Qualification Status | Primary Blocker |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Predator PHN16S-71** | `ZBJ-KQ` 1.08 (Quanta ITE) | `8152e02d...` | `12x11` coupled (`0x0800..0x0883`) | Verified (`0x0549/4A`, `0x0564`, `0x0AF0`) | Verified (`0xFE80056D`, EUBC `0x0B4D`) | **Production Verified** | — |
| **Predator PHN16-73** | `Macan_ARX` 1.08 (Quanta ITE) | `e6532bf2...` | `12x11` coupled (4 groups `0x054E`) | Physically verified (`0x0549/4A`, `0x0AF0`) | Physically verified (`0xFE80056D`, 230/330 W) | **Newly Production-Qualifiable** | 180 W ACTP; sleep GTMP/VGAF check |
| **Predator PH16-73** | `Emira_ARX` / `ZPC` 1.05, BIOS V1.53 | `f87fdb1f...` | `11x11` independent. Turbo Firmware Custom, Software Custom, zero RPM, restart and Auto restoration physically verified | Firmware-qualified cached EFN | Barrel 330/230 W & `0x05DE` staging physically verified (`180 W` / `IsLiveTested = false`) | **Physical (Qualified Operations)** | Non-Turbo factory mappings and remaining lighting effects and zones |
| **Predator PH18-73** | `Vantage_ARX` / `ZPD` 1.09, BIOS V1.54 | `05606e13...` | `11x11` independent. Firmware and Software Custom on AC, 5000/5000 RPM, exact live factory match per mode | Firmware-qualified cached EFN | Qualified barrel 180/230/400 W, with staged current readback | **Firmware Qualified / Physical Baseline** | 330 W input-current calibration. Physical write transitions unmeasured. |
| **Predator PHN16-71** | `ZGRJ` 1.05 (Quanta ITE) | `266dca86...` | `11x10` indep. (`0x0800..0x086D`) | **Incompatible** (`0x7D/0xCD` ODM) | Statically matched (`0xFE70856D`, 230 W / exp. 330 W, barrel-gated; `IsLiveTested = false`) | **Production (Native Tables)** | No `0x0549/4A`; live ACTP/zero-RPM unverified |
| **Predator PHN16-72** | `EQE_RTX` / `JH63T` / `JH83T` EC 1.15, V1.20 | `b2c80681...` | FAN_HEAD and ROM duty maps | PECM | Unverified | Above-factory Software RPM | No writable RPM table |
| **Predator PHN16S-I51** | `FPACE_PTB` EC 1.02 (PTL `B002`) | *Not extracted* | Unavailable (unsupported ITE EC2I, WMI `status=1`) | **Unverified** (Gated) | ACTP raw read only (`0x08`). `B002` MMIO readback and `ERM4` verified | **Recognized Platform / WMI Fans** | EC payload and native fan transport unidentified. ERAM `30-02-80-02` invariant across modes. |
| **Predator PH16-72** | `eTron_RTX` / ZGWB-E EC 1.05, V1.11 | `bb34114f...` | `12x10` live EC XRAM `0x0800..0x0877` (ROM `0x1013C`, loader `0x10AE5`, `20/20` slots verified; max `5810/5950` RPM) | EFN (`0x0549/4A`) | **Firmware Qualified** (`0xFE70856D`, 180/230/330 W via `0x10128`, live `0x09` / `0x05DE=8064` matched on #202) | **Firmware Qualified (Native Fans & ACTP)** | Physical fan & ACTP write/restore test pending on live PH16-72 (#202) |
| **Predator PH16-71** | `Discovery_RTX` / `ZGRB-E` 1.06, BIOS V1.16 | `44307d9d...` | `12x10` coupled stages (`0x0555`) + indep. RPMs (`4` groups `0x054E & 0x03`); ROM reload & XRAM restore verified | **Incompatible** (`0x0549/4A`; Max uses `0x0563.4`) | **Firmware Qualified** (`0xFE70856D`, 180/230/330 W via `0x8168`, `0x05DE` staging; `IsLiveTested = false`) | **Firmware Qualified (Native Fans & ACTP)** | Direct boost & indep. CPU/GPU stage thresholds (hardware/firmware) |
| **Predator PH18-71** | `EQS_RTX` / `ZGRB-E` 1.06, BIOS V1.18 | `44307d9d...` (identical to PH16-71) | Same `12x10` coupled stages, independent RPMs; live Performance group 2 slot 12 exact match | Incompatible (shared Discovery firmware) | Firmware qualified (`0xFE70856D`, 180/230/330 W, observed `0x09`, staging 8064); physical apply/restore pending | **Firmware qualified / live readback matched** | Physical fan & ACTP write/restoration not yet validated (#134) |
| **Predator PT14-52T** | `ZPS` V1.31 | *Blocked* | Unverified | Unverified | Unverified | Blocked (Protected SFX) | Encrypted `ZPS_V1_31.exe` wrapper |
| **Predator PT314-51s** | `Clubman_TLM` / GH47H EC 1.08, V1.10/V1.11 | `f52ee0d4...` | ROM descriptors at `0x5D5C` | PECM | Unverified | Above-factory Software RPM, 3-zone RGB | FTBL unwired, MUX 255 unknown |
| **Predator PH315-54** | `GH5XG` (Compal 8051) | `ff919130...` (+2) | Compal `0x72F5` | **Incompatible** (Compal 8051) | Unverified | WMI Fallback Only | Legacy 2021 Compal 8051 EC |
| **Predator PH315-53** | `FH53M/GH53M` (ENE Haru) | `708f866e...` (+1) | Legacy ENE Haru | **Incompatible** (ENE 8051) | Unverified | WMI Fallback Only | Legacy 2020 ENE Haru EC |
| **Predator PH315-52** | `Covini` (Quanta ITE) | `9bdfbf83...` | Legacy `0x0800` | **Incompatible** (no `0x0549/4A`) | Unverified | WMI Fallback Only | Legacy 2019 CFLH firmware |
| **Nitro ANV16-41** | `JH6FH` (Compal 8051) | `717924ff...` | Compal `0x5D39` / `FAN_HEAD` | **Incompatible** (Compal 8051) | Verified (`0xFC7E0804` ProjectHook) | ACTP Verified / WMI Fans | Non-Quanta Compal 8051 EC |
| **Nitro ANV15-51** | Quanta Nitro V1.53 | *Blocked* | Unverified | Unverified | Verified (`0xFE70856D` ACTP) | ACTP Verified / WMI Fans | Protected `ZYQ_ZYP_V1_53.exe` wrapper |
| **Nitro ANV15-41, ANV15-52** | Quanta Nitro | *No capsule* | Unverified | Unverified | Verified (`0xFE70856D` ACTP) | ACTP Verified / WMI Fans | No offline EC capsule acquired |
| **Nitro ANV15-42, ANV15-A31, ANV16S-41, ANV16S-61, ANV16-72** | Quanta Nitro | *No capsule* | Unverified | Unverified | Static (`0xFE70856D` ACTP) | ACTP Static / WMI Fans | No offline EC capsule; live ACTP pending |
| **Nitro ANV16-61, ANV16-42** | Compal ProjectHook | *No capsule* | Unverified | **Incompatible** (Compal 8051) | Static (`0xFC7E0804` / candidate) | ACTP Static / Candidate | No offline EC capsule; `ANV16-42` read timeout |

The PH315-55 and PHN16-72 share a [legacy lightbar state interface](equivalence-evidence.md#legacy-wmi-lightbar-state-ph315-55-and-phn16-72). Lightbar writes are gated on both. The PH315-55 driver start failure remains unresolved.


### PT314-51s evidence (issue #167)

The [community reports](https://github.com/hammadzaigham/PreySense/issues/167) identify the PT314-51s-70AY (`Clubman_TLM`) with i7-11370H, RTX 3060, BIOS V1.11, and EC 1.08. Offline extraction of official Acer BIOS V1.10 (`1-abobios.bin` @ `0x213fe90`) and Microsoft Update Catalog BIOS V1.11 (`BIOS_1.11.FD` @ `0x213fe50`, ESRT `{47d9d47f-4747-a7b7-4774-4736d77e147f}`) establishes a bit-identical **131,072-byte Compal-8051** EC image (`GH47H`, ver `1.08`, SHA-256 `f52ee0d4805046df1c9cb2499f00b3f2280460d9569fe16214074341c400e09c`). The second report (driver running) confirms Super I/O `0x2E/0x2F` and `0x4E/0x4F` both return `0xFFFF` (non-ITE), WMI mode mask `0x33` (Quiet `0x00`, Balanced `0x01`, Performance `0x04`, Turbo `0x05`), CoolBoost `0xE1` unsupported, and `GetGamingFanTable(0x1) = 0x0`. The first report measured OEM Max at **5900/5660 RPM** with clean Auto restoration.

ACPICA decompilation of the full 22-table dump (`DSDT_0` SHA-256 `1ca02ee7...`, `SSDT_14` `WMBH`, `SSDT_17` `NPCF`) and 8051/SMM correlation establish:
- **Fan control** uses the [Compal ROM reference](equivalence-evidence.md#factory-boost-and-fan-speed-units) and separate PECM requests. Auto and Max retain OEM control. The unused `FTBL` mailbox cannot upload a Firmware curve.
- **Legacy 3-zone EC RGB & `PSEE`:** SMBIOS Type 172 declares 3 RGB zones and no lightbar/HID. `SetGamingLED` (`0x02`, `UInt64->UInt32`) enters SMM (`0x8FFC`) and sets `EC 0xF403 |= 0x10` (`PSEE`), which is required by EC (`0x1939F` and `0x1564E`) for both RGB rendering (`KB1R..KB4B` via `SetGamingRgbKb` `0x06` `UInt32->UInt64` and `SetGamingKBBacklight` `0x14` `UInt8Array->UInt32`) and `OPMS` fan curve selection. PreySense qualifies 3-zone EC RGB with `PSEE` (`0xFE0B0803.4`) ownership/readback/restore and legacy WMI schema support.
- **Platform capabilities:** 4-mode calibration (`0x33` without Eco `0x06`) without `ERM4`, Turbo/PredatorSense `_Q58` (`category=0x07, subEventId=0x04`) hotkey handling, Tiger Lake CPU MCHBAR (`0x9A14` / `Bits39To17`) + TCC (`0x8C`), RTX 3060 NVPCF, `BatteryControl`, and display refresh switching are supported. MUX raw `255` remains unknown/unverified. Live physical validation of RGB rendering, `_Q58` hotkey events, and driver-backed CPU tuning on PT314-51s hardware remains pending owner confirmation.

## Standard Capability Qualification Criteria (Quanta, Compal, ENE)

Before promoting any future fan-control actuator or firmware family to production support, all five criteria must be established by firmware evidence and/or physical validation:

1. **Applied Readback Verification:** Verify applied hardware values (e.g., `0x0549`/`0x054A` or native table readback) before reporting actuation success or caching targets.
2. **Cached-Request Staging:** Stage cached BIOS/EC request registers (e.g., `0x0AF1`/`0x0AF2` on Quanta `0xFE800AF0`) before Custom entry and updates wherever firmware semantics are established.
3. **Ownership & Takeover Detection:** Verify Custom ownership flags and mode mirrors (e.g., `0x0564` mask `0x30` + `0x0AF0 == 0x0F` to catch both OEM Auto and OEM Max takeover) without assuming register equivalence from chip ID or address alone.
4. **Low-Latency Suppression:** Suppress redundant writes for unchanged targets and avoid recurring WMI `SetFanSpeed` calls during normal operation.
5. **Partial-Write Recovery & Exact Restoration:** Enforce positive ownership tracking, recoverable partial-mutation state preservation, and exact factory restoration without overwriting unknown third-party tables.

## Intel DTT `APAT` & Cross-Model Factory Calibration

PreySense's Intel DTT `APAT` overlay (`crates/preysense-app/src/services/dtt_apat.rs`, `factory_limits.rs`) is strictly **read-only, optional, and additive** — it enhances `ERM4` calibration when unambiguously verified and never replaces existing fallbacks.

### Fallback Chain
1. **`ERM4 + DTT APAT`** — requires `ERM4` source, both `ipfsvc` and `dptftcs` running, non-symlink `%SystemRoot%\System32\drivers\DriverData\Intel\DTT\Backup\apat.backup` (`<= 1 MiB`), ESIF DataVault revision `1` or `2`, and a single unambiguous board prefix matching SMBIOS `BaseBoard Product`. Duplicate/conflicting mode aliases, conflicting `profile_id`s, and prefix collisions are refused rather than guessed. Generic `Default` is never substituted for modes lacking a dedicated profile (e.g., `Eco`).
2. **Raw `ERM4`** — used verbatim whenever DTT is absent, stopped, unsupported (older DPTF, AMD platforms), malformed, stale/unmatched, or ambiguous.
3. **`MMIO` / persisted provenance-gated baseline** — retained on non-`ERM4` platforms when model, board, BIOS, and EC provenance match.
4. **Unavailable (`—`)** — reported honestly whenever no authoritative policy exists.

Across the inventory, startup can save missing factory defaults before restoring tuning when the driver confirms the Predator `ERM4` signature, stable records for all five modes, and valid static MSR limits. It never cycles modes. The saved table retains raw CPU limits and Tau. Tuning overlays verified DTT policy and uses nominal GPU watts once a verified baseline is available. Systems without a qualified table retain their existing fallback, including four-mode MMIO calibrations without Eco.

### Compatibility Matrix

| Scope | Status | Notes |
| --- | --- | --- |
| **Predator PHN16S-71** (`FTYPE_ARX`, BIOS `V1.28`, EC `1.08`, Core Ultra 9 275HX, RTX 5070 Ti) | **Live Hardware Verified** | `ERM4 + DTT APAT` (`Eco` raw `ERM4` 45/50 W, `PROCHOT` `—`; `Quiet` 55/140 W `97 °C`; `Balanced` 65/140 W `97 °C`; `Performance` 75/140 W `105 °C`; `Turbo` 85/140 W `105 °C`). |
| Alternate board IDs, naming aliases (`QUI`/`BAL`/`PRF`/`TRB`/`QUIET`/`BALANCED`/`PERFORMANCE`/`TURBO`), reversed ordering, partial/extra/duplicate modes, prefix collisions, `profile_id` conflicts, unsupported DataVault revisions, `Default`-only tables, non-`ERM4` `MMIO`, varying `Tj-Max` | **Synthetic Regression Fixtures** | Covered by unit tests in `dtt_apat.rs` and `factory_limits.rs`. Does **not** substitute for real hardware verification. |
| `PHN16-73`, `PH16-73`, `PH18-73`, `PHN16-72`, `PH16-72`, `PH16-71`, `PH18-71`, `PHN16S-I51`, `PT314-51s`, AMD Nitro/Predator models, legacy DPTF | **Fallback Safe / Live APAT Pending** | Real `apat.backup` dumps or physical testing are still required before claiming DTT `APAT` qualification on these models. Non-Intel platforms return immediately from `settle_after_power_mode_switch_cancellable` when Intel `MCHBAR`/`MSR 0x1A2` are absent. |

> **Known unsupported structures:** DataVault revisions outside `{1, 2}`, symlinked/reparse backup files, files exceeding `1 MiB`, non-`TCPU` participant actions, and multi-revision `apat.backup` bundles where two prefixes share `BaseBoard Product`.