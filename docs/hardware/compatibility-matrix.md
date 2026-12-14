# Acer Predator & Nitro Hardware Compatibility Matrix

Generated from offline capsule extraction, SHA-256 EC deduplication, 8051 XRAM register-signature analysis, and physical hardware validation. See [compatibility-inventory.json](compatibility-inventory.json), [equivalence-evidence.md](equivalence-evidence.md), and [decoded-tables/ec-batch-dedup-summary.json](decoded-tables/ec-batch-dedup-summary.json).

## Summary Counts

| Metric | Count |
| --- | ---: |
| Retail models investigated | 24 |
| Unique EC images acquired (SHA-256 deduplicated) | 11 |
| Protected SFX packages blocked from offline EC extraction | 4 |
| Decoded EC architectures (`Quanta-ITE-IT5570`, `Compal-8051`, `ENE-Haru-8051`) | 3 |
| Decoded Quanta native fan-table layouts (`12x11`, `11x11`, `11x10`) | 3 |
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
| **Predator PHN16-72** | `EQE_RTX` / `JH63T` 1.15 (Compal/ENE 8051) | `b2c80681...` | ROM-only (`0x5E94..0x606B`, `FTBL` `0xF45C` unwired) | **Incompatible** (Compal 8051) | Unverified | **Auto / Max WMI Only** | No writable XRAM RPM table (`MOVC` ROM curves only) |
| **Predator PHN16S-I51** | `FPACE_PTB` EC 1.02 (PTL `B002`) | *Not extracted* | Unavailable (unsupported ITE EC2I, WMI `status=1`) | **Unverified** (Gated) | ACTP raw read only (`0x08`). `B002` MMIO readback and `ERM4` verified | **Recognized Platform / WMI Fans** | EC payload and native fan transport unidentified. ERAM `30-02-80-02` invariant across modes. |
| **Predator PH16-72** | `ZGWB` V1.11 | *Blocked* | Unverified | Unverified | Unverified | Blocked (Protected SFX) | Encrypted `ZGWB_V1_11.exe` wrapper |
| **Predator PH16-71** | `Discovery_RTX` / `ZGRB-E` 1.06, BIOS V1.16 | `44307d9d...` | `12x10` coupled stages (`0x0555`) + indep. RPMs (`4` groups `0x054E & 0x03`); ROM reload & XRAM restore verified | **Incompatible** (`0x0549/4A`; Max uses `0x0563.4`) | **Firmware Qualified** (`0xFE70856D`, 180/230/330 W via `0x8168`, `0x05DE` staging; `IsLiveTested = false`) | **Firmware Qualified (Native Fans & ACTP)** | Direct boost & indep. CPU/GPU stage thresholds (hardware/firmware) |
| **Predator PH18-71** | `EQS_RTX` / `ZGRB-E` 1.06, BIOS V1.18 | `44307d9d...` (identical to PH16-71) | Same `12x10` coupled stages, independent RPMs; live Performance group 2 slot 12 exact match | Incompatible (shared Discovery firmware) | Firmware qualified (`0xFE70856D`, 180/230/330 W, observed `0x09`, staging 8064); physical apply/restore pending | **Firmware qualified / live readback matched** | Physical fan & ACTP write/restoration not yet validated (#134) |
| **Predator PT14-52T** | `ZPS` V1.31 | *Blocked* | Unverified | Unverified | Unverified | Blocked (Protected SFX) | Encrypted `ZPS_V1_31.exe` wrapper |
| **Predator PT314-51s** | `Clubman_TLM` BIOS V1.11 / EC 1.08 | *Not extracted* | Unverified (driver stopped; no live XRAM capture) | Unverified | CPU/GPU tuning unverified | **WMI Auto / Max physically measured** | Native fan transport and firmware layout unknown; legacy RGB signature mismatch (#167) |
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

The [community report](https://github.com/hammadzaigham/PreySense/issues/167) identifies the PT314-51s-70AY with i7-11370H and RTX 3060. The supplied report's `fans.json` records stabilized CPU/GPU Max fan speeds of **5900/5660 RPM** after 11.5 seconds and successful Auto/operating-mode restoration. The WMI mode mask is 0x33 (Quiet, Balanced, Performance, Turbo); CoolBoost is unsupported. These readings are observations, not native curve ceilings or permission to use a different family's writer. The stopped-but-installed driver prevented live XRAM inspection; the zero WMI fan-table response establishes neither a writable table nor transport compatibility. No firmware image was supplied. The DSDT includes EC/WMI identifiers but does not establish register/layout equivalence with the Quanta, Compal or ENE families already qualified.

The SMBIOS declaration identifies three RGB zones and no lightbar. No HID lighting interface was detected. The legacy WMI `SetGamingRgbKb` signature is UInt32 input / UInt64 output, unlike the existing adapter; `SetGamingLED` and `GetGamingLED` signatures differ too. [Linux facer documentation](https://github.com/JafarAkhondali/acer-predator-turbo-and-rgb-keyboard-linux-module#known-problems) reports PT314-51s RGB support with a firmware enable flag; this is a lead, not qualification for a Windows writer. MUX raw 255 is unknown, not a confirmed mode; GPU power-limit readback is not write validation. Battery limiting and refresh switching were reported working.

Next evidence: obtain the exact official BIOS/EC package (offline extraction only), identify the native EC transport and fan-table ownership/readback/restoration semantics, inspect the legacy RGB WMI/ACPI protocol and any required initialization, and capture the driver's runtime diagnostic after it starts. Keep native fan/power/lighting writes gated until operation-specific evidence establishes them. Do not reuse the newer EC 1.08 layout on the basis of its version number.

## Standard Capability Qualification Criteria (Quanta, Compal, ENE)

Before promoting any future fan-control actuator or firmware family to production support, all five criteria must be established by firmware evidence and/or physical validation:

1. **Applied Readback Verification:** Verify applied hardware values (e.g., `0x0549`/`0x054A` or native table readback) before reporting actuation success or caching targets.
2. **Cached-Request Staging:** Stage cached BIOS/EC request registers (e.g., `0x0AF1`/`0x0AF2` on Quanta `0xFE800AF0`) before Custom entry and updates wherever firmware semantics are established.
3. **Ownership & Takeover Detection:** Verify Custom ownership flags and mode mirrors (e.g., `0x0564` mask `0x30` + `0x0AF0 == 0x0F` to catch both OEM Auto and OEM Max takeover) without assuming register equivalence from chip ID or address alone.
4. **Low-Latency Suppression:** Suppress redundant writes for unchanged targets and avoid recurring WMI `SetFanSpeed` calls during normal operation.
5. **Partial-Write Recovery & Exact Restoration:** Enforce positive ownership tracking, recoverable partial-mutation state preservation, and exact factory restoration without overwriting unknown third-party tables.
