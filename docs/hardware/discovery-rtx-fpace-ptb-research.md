# PH16-71 (Discovery_RTX) and PHN16S-I51 (FPACE_PTB) preliminary qualification

Evidence: user-supplied Probe 1.3.0 reports dated 2026-12-06 (issues #106 and #104). This is offline evidence, not live write validation.

## MCHBAR

- PH16-71: BIOS V1.16, EC 1.06, i9-13900HX, host bridge 8086:A702 rev 01 (already allowlisted).
- PHN16S-I51: BIOS V1.04, EC 1.02, Core Ultra 7 356H, host bridge 8086:B002 rev 0F.
- Intel document 872351 specifies PCI config 0x48/0x4C, enable bit 0, base bits 41:17 and package RAPL at MCHBAR+0x59A0 (64 bits). Qualify only the observed B002 ID here, using the existing 41:17 mask. Do not infer support for other B-series IDs.
- [MCHBAR](https://edc.intel.com/content/www/us/en/design/publications/core-ultra-series-3-processors-cfg-and-mem-registers/001/mchbar-base-address-register-mchbar-0-0-0-pci-offset-48/) and [package RAPL](https://edc.intel.com/content/www/us/en/design/publications/core-ultra-series-3-processors-cfg-and-mem-registers/001/-package-rapl-limit-0-0-0-mchbar-pcu-offset-59a0/).
- Physical readback and tuning apply/restore still need validation.

## ACPI

Both DSDTs declare 0x100-byte SystemMemory ERAM and ERM4 regions. Discovery_RTX: ERAM 0xFE708500, ERM4 0xFE708400; FPACE_PTB: ERAM 0xFE800500, ERM4 0xFE800400.
Both declare PL1H/L +0x14/15, PL2H/L +0x16/17, VGAF +0x4E bit 4, UMAS +0x4E bit 6, FANT +0x54 low nibble, CTMP +0x58, GTMP +0x59, CPUF +0x5C (16 bits), GPUF +0x6A (16 bits), ACTP +0x6D. These are static field names and offsets, not write authorization or confirmed runtime semantics.

The I51's reported 1536.2/4096.2 W implies BE words 0x3002/0x8002 at the existing 0.125 W scale. Byte reversal yields candidate 70/80 W, but the AML field names retain H/L order.

Follow-up Probe 1.3.1 evidence (`PreySense-HardwareReport-20261206-204911-922.zip`, collected with `PreySenseDriver` `Running`) confirms:
- `eramPl1Pl2Hex`: `"30-02-80-02"` (coherent across both reads). No independent paired mode-change power-limit observations are present yet, so ERAM endianness remains unchanged (pending paired mode-change capture).
- `erm4Hex` / `erm4SecondHex` were coherent (`erm4Coherent: true`) but masked as `<REDACTED_MAC>...FF-FF-BB-BB` by a collector MAC-redaction regex bug in `Collect-HardwareReport.ps1` (6-byte runs inside dash-separated hex dumps matched `\b(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}\b`). Fixed in `Collect-HardwareReport.ps1` with negative lookaround assertions (`(?<![0-9A-Fa-f][:-])` / `(?![:-][0-9A-Fa-f])`) so future Probe captures preserve `erm4Hex`.
- Super I/O & XRAM: `0x2E/0x2F=0x1367` (not an ITE `0x5570`/`0x8987` chip ID) and `0x4E/0x4F=0xFFFF`; `LiveEcXramFanTable` is `unavailable` and `NativeFanTable` stays `unsupported` (WMI `GetGamingFanTable(0x1)` returned `statusByte: 1`).
- Firmware capsule: `C:\Windows\Firmware\BIOS_V1.04.fd` (`23,527,760` bytes, SHA-256 `7e73d2a0d1121e70d3955c8b081a4f74e73f8f8fde63b033fbe2713505b2ae50`) yielded `ec_architecture: "Unknown"` and `extracted_ec_payloads: []`.
- MCHBAR (`8086:B002` rev `0F`) remains `unverified` in the Probe summary because the collector reports Intel/driver presence without executing a physical MCHBAR readback.

## Discovery_RTX ZGRB-E EC 1.06

Both BIOS 1.15 and 1.16 extracted EC payloads are 159744 bytes, identical SHA-256 44307d9ddeb65198487c3bb931a6986d9107d3589f4518b277d55d961df03961. Embedded version string: ZGRB-E  $1.06 $2023/03/27$01$. The offline image contains 20 consecutive candidate fan tables from 0x1017C through 0x10ADB (stride 120 bytes). Each has 12 ten-byte rows with exact stage indices 0..11. Candidate BE fan words at row +6..7 and +8..9 are consistent with RPM; maximum 5900/6100 in slots 3,8,13,18. Four groups of five are structurally apparent, but group selectors and WMI mapping are not yet established. Loader immediate 0x817C occurs at payload offset 0x10B3D, and DPTR references to 0x0554 and 0x054E occur in neighboring code. These are static leads, not proven runtime table destinations or control commands. The reporter reports 6039/6023 RPM, consistent in magnitude. Do not reuse ZGRJ's 11-row layout: this firmware has 12 rows. Further loader decoding at 0x10B20 confirms the selected ROM slot is stored at 0x016F and twelve ten-byte rows are copied from 0x817C + slot * 120 in the code bank into XRAM 0x0800..0x0877. The new native controller uses the model/board/EC identity and coherent live factory matching, preserves the 12 trailing snapshot bytes, and performs owned-table readback and rollback. WMI mode-to-FANM associations remain subject to live confirmation; no WMI percentage software curve is added.

Probe collected with driver stopped, so no live XRAM evidence. Native WMI fan table probe returned status 1; existing WMI Auto/Max/Custom and five performance modes are discoverable. Need live mode/variant/table capture, loader and ACTP writer analysis before enabling direct writes. A Discovery native profile and native Firmware/Software editing paths are implemented on this branch. ACTP writes remain unchanged; FPACE_PTB does not yet have a decoded native table.

## Validation

Source and mock tests for B002, Discovery native writes/restoration, and the universal zero-RPM request policy are proposed on this branch. All native absolute-RPM backends accept a zero target without model-specific opt-in. Physical stop/restart observations remain distinct from target eligibility. No physical results or successful test execution are claimed. Existing GPU sleep, lighting and fan-control policies are unchanged.

## PHN16S-I51 Probe v1.3.3 follow-up (issue #104)

Source: `PreySense-HardwareReport-20261206-231334-314.zip`, collector 1.3.3, UTC 2026-12-06 22:13:34, reported AC/Balanced/Auto. [Reporter attachment](https://github.com/hammadzaigham/PreySense/issues/104#issuecomment-7465961242). Reviewed the actual archive, including its DSDT binary and CPU/fan JSON. No hardware commands were executed in this analysis.

- Both 256-byte ERM4 reads match exactly, preserve the Predator signature and model string, and retain all five records. The prior redaction problem is resolved in this bundle.
- DSDT OpRegions: ERAM 0xFE800500, ERM4 0xFE800400 (each 0x100 bytes). AML Field parsing independently confirms PL1H/L at +14/+15 and PL2H/L at +16/+17. ERM4 M1–M5 fields start at A0/A8/B0/B8/C0; names N1, M1, T1, P2, DB, CT, CP, respectively. The field at ERAM +49 is named ERCT, not a verified fan boost register.
- Stable WMI mode 0x01. ERAM bytes `30 02 80 02` are identical across reads. At a hypothetical 1/8 W scale, BE gives 1536.25/4096.25 W; LE gives 70/80 W. These are candidate interpretations, not calibrated measurements. The Balanced ERM4 PM/P2 candidate is 50/80 W, not 70/80 W. Do not infer little-endian semantics from plausibility alone.

| Candidate mode (existing ERM4 mapping) | Offset | Raw seven-byte record | Existing decoder PM/P2 candidate (W) |
| --- | --- | --- | --- |
| Quiet | A0 | 19 28 1C 50 00 00 19 | 40/80 |
| Balanced | A8 | 23 32 1C 50 0F 00 23 | 50/80 |
| Performance | B0 | 23 3C 1C 50 0F 0F 23 | 60/80 |
| Turbo | B8 | 23 46 1C 50 0F 1E 23 | 70/80 |
| Eco | C0 | 19 37 1C 50 00 00 19 | 55/80 |

- The live fans snapshot reports CPU 51°C, GPU 39°C, and 0/0 RPM via WMI. The existing ITE direct path still fails: 1367/FFFF raw IDs, no table, WMI GetGamingFanTable status 1. Do not treat 1367 as a verified EC identity or reuse ITE register writes. A firmware image was found but no EC payload is present in the ZIP.
- Host bridge 8086:B002 rev 0F was unverified in Probe alone (Probe checks PCI/driver presence without executing an MMIO readback).
- Next evidence (collected below): compare Quiet (`0x00`) and Turbo (`0x05`) with factory settings, AC connected and Auto fans.

## PHN16S-I51 Quiet vs Turbo comparison (issue #104)

Source: `PHN16S-I51-Quiet-vs-Turbo.zip` (`PreySense v3.3.7.0 (ee5ff310)` + `Probe v1.3.3`, AC, Auto fans, 2026-12-07 15:13–15:17 UTC), cross-checked against `DSDT_0.bin` and `hardware.json` from the Probe v1.3.3 bundle.

- **B002 MCHBAR discovery & RAPL readback verified live in v3.3.7.0:**
  - **Quiet (`stableWmiMode: 0x00`):** `MMIO MCHBAR +0x59A0/+0x59A4` read **`40 W / 80 W / 0.03 s`** (`On/On / Unlocked`); `MSR 0x610` read `70 W / 80 W / 28 s` (`On/On / Unlocked`); `Factory GPU Limit` was `70 W` (`Enforced 75 W`, vBIOS `70 W`).
  - **Turbo (`stableWmiMode: 0x05`):** `MMIO MCHBAR +0x59A0/+0x59A4` read **`70 W / 80 W / 0.03 s`** (`On/On / Unlocked`); `MSR 0x610` stayed `70 W / 80 W / 28 s` (`On/On / Unlocked`); `Factory GPU Limit` was `115 W` (`Enforced 115 W`, vBIOS `70 W`).
  - Both MMIO CPU limits (`40/80 W` Quiet, `70/80 W` Turbo) and GPU limits (`70 W` Quiet, `115 W` Turbo) match the `ERM4` records (`M1` and `M4`) captured by `DriverFactoryCalibration`.
- **DSDT AML (`_Q30` + `CPWR`) confirms firmware mode-switching path:**
  - `_Q30` reads the active mode's `ERM4` record (`M1..M5`) and writes `PPL1` / `PPL2` directly to `CPWR` (`GMHB() + 0x5000 + 0x9A0/+0x9A4` = `MCHBAR +0x59A0/+0x59A4` in `0.125 W` units) alongside `FANT` (`ERAM +0x54` low nibble: `0` Turbo, `1` Perf, `2` Bal, `3` Quiet, `4` Eco).
- **ERAM `+0x14..+0x17` (`30 02 80 02`) and `+0xA4` (`0x7807`) remain guarded:**
  - `ERAM +0x14..+0x17` (`PL1H/L`, `PL2H/L`) stayed byte-identical (`30-02-80-02`) across Quiet (`0x00`), Balanced (`0x01`), and Turbo (`0x05`), and DSDT disassembly confirms `PL1H/L` and `PL2H/L` have **0 AML references** in `DSDT` or `SSDT`s. Even at `0.125 W` little-endian (`0x0230 = 70 W`, `0x0280 = 80 W`), it does not track Quiet (`40/80 W`) or Balanced (`50/80 W`).
  - `ERAM +0xA4..+0xA5` (`0x7807`) lies in an undeclared gap between `B1MA` (`+0x96`) and `TARU` (`+0xBB`) in `FPACE_PTB`'s `ERAM` field list. Keeping both guarded as `OutOfRange` in `EcDiagnosticsReader` is confirmed correct.
- **EC 1.02 controller clues & remaining gates (distinct from D3cold wake-stutter):**
  - `DSDT` declares `ECIO` (`SystemIO 0x60..0x6F`: `EDAT 0x62`, `CMDS 0x66`, `EDT8 0x68`, `EDTA 0x6A`, `ECMC 0x6C`, `ECME 0x6E`) alongside `ACPI\PNP0C09`, `HID\VEN_1025&DEV_174B`, and `HID\VEN_ENEK&DEV_5130` (`VID_0CF2&PID_5130`).
  - Native EC fan tables (`0x2E/0x2F = 0x1367`, `0x4E/0x4F = 0xFFFF`, `WMI GetGamingFanTable(0x1)` status `1`, no uncompressed EC payload in `BIOS_V1.04.fd`) and `ACTP` (`0xFE80056D = 0x08` read-only) remain gated. D3cold wakeup behavior remains tracked separately from EC 1.02 qualification.

## PH16-71 Probe v1.3.3 live + ZGRB-E EC 1.06 disassembly follow-up (issue #106)

Source: `PreySense-HardwareReport-20261207-191908-089.zip` (Probe v1.3.3 with `PreySenseDriver` `Running`, read-only capture; BIOS V1.16, EC 1.06, `Discovery_RTX`, `i9-13900HX`, RTX 4080).

### 1. Live `0x0800` factory match, cooling-group selector, and WMI mode mapping

- Live EC2I probe (`fans.json` -> `liveEcXram`) reported `chipId="0x5570"`, `xram054E="0x31"`, `xram0554Fanm=0`, `slot=5`, `wmiModeBefore=wmiModeAfter=stableWmiMode="0x01"` (Balanced), `tableCoherent=true`, `ACTP=0x09`, `0x05DE=8064`, `EUBC=0x00`, and `raw0800Hex` (132 bytes).
- Live `raw0800Hex` bytes `0..119` match `BIOS_1.16_ec_0.bin` ROM slot `5` (`0x1017C + 5 * 120 = 0x103D4`, `DiscoveryFanReference.RomTables[4]`) byte-for-byte, followed by 12 trailing zero bytes (`120..131`).
- Offline verification confirms all 20 ROM slots (`0..19` at `0x1017C..0x10ADB`, 16 unique tables) in `DiscoveryFanReference.cs` match `BIOS_1.16_ec_0.bin` with 0 mismatches, and are identical in `BIOS_1.15_ec_0.bin`.
- EC 8051 disassembly (`0x10ADD` / `0x11030`, `0x21896` / `0x21CE3`):
  - Group selector: `group = XRAM[0x054E] & 0x03` (`0..3`); `fanm = XRAM[0x0554] & 0x0F` (clamped `>= 10` to `4`); `slot = group * 5 + fanm` (clamped `>= 20` to `0`), stored at `XRAM[0x016F]`, copying 120 bytes from Bank 2 `0x817C + slot * 120` into `XRAM[0x0800..0x0877]`.
  - Mode mapping: `0x0554` values `0..4` map to `0x074F` OEM mode values `3 (Balanced)`, `2 (Quiet)`, `4 (Performance)`, `5 (Turbo)`, `1 (Eco)`, confirming WMI-to-`FANM` mapping `0x01->0, 0x00->1, 0x04->2, 0x05->3, 0x06->4` (`DiscoveryFanReference.SlotForMode`).
  - `DiscoveryFanReference` and `DiscoveryFirmwareFanController` now enforce `XRAM[0x054E] & 0x03 == slot / 5` on snapshot readback and before each XRAM table write.

### 2. Coupled stage progression, independent RPM targets, OEM Max, and incompatible mechanisms

- Stage state machine (`0x10C35..0x10E58`, Bank 4 `0x20C10`): CPU and GPU hysteresis traverse a **single shared thermal stage** `XRAM[0x0555]` (`0..11`, clamped at `0x0B`), copied to `XRAM[0x054F]`, while each stage row specifies **independent big-endian CPU/GPU RPM targets** at `+6..7` and `+8..9`. Stage 11 is reachable on modes whose lower stages leave `CpuRise`/`GpuRise < 127` (e.g. Performance slots `2, 7, 12, 17`).
- OEM Max (`0x10FAD`, `0x20D8B`): checks `XRAM[0x0563] & 0x10` and drives PWM registers `0x1808`/`0x1807 = 0xFF` directly rather than reading Stage 11 RPM targets.
- ROM table reload on mode change/init: `0x121FC` (`LCALL 0x8B24`), `0x12243` (`LCALL 0x8B24`), `0x0AF16` (`LCALL 0x6C92`) restore ROM factory bytes when switching WMI modes.
- Direct EC Boost (`0x0549`/`0x054A`/`0x0AF0`): 0 references to `0x054A` or `0x0AF0`, and only 1 unrelated reference to `0x0549` (`0x0AA2E -> 0x0220`). Direct EC Boost remains incompatible.
- Native write/restoration gate: Probe v1.3.3 was read-only; live fan table write, zero-RPM physical response, and restoration have **not** been executed on hardware, so `NativeFanTableLayout.Discovery` preserves `NativeRestorationCapability.Unverified`.

### 3. Discovery ACTP and EUBC firmware analysis

- `DSDT_0.bin` maps `ERAM` at `0xFE708500` (`0x100` bytes; `ACTP` at `+0x6D` = `0xFE70856D`), `ERM4` at `0xFE708400`, and `EUBC` at `0xFE708B00` (`ERAM + 0x600`).
- `BIOS_1.16_ec_0.bin`:
  - Boot init `0x09DB5` seeds `ACTP (0x056D) = 0x09` and shadow `0x0361 = 0x09`.
  - Watcher `0x20077` polls `XRAM[0x056D] != XRAM[0x0361]` and invokes `0x6AB2` (`0x0EEF4`).
  - Charger staging (`0x16E67..0x16ECF`, `0x15C71`): when `XRAM[0x1604].0 == 1 && XRAM[0x0540].0 == 1`, indexes Bank 2 BE `u16` table `0x8168` (file `0x10168`, 10 entries `[1408, 2048, 3072, 896, 1024, 6848, 640, 4480, 5632, 8064]` for `ACTP 0x00..0x09` immediately preceding the fan tables at `0x1017C`) and writes LE `u16` to `XRAM[0x05DE..0x05DF]`: `0x07 -> 4480` (180 W), `0x08 -> 5632` (230 W), `0x09 -> 8064` (330 W), matching live capture `ACTP=0x09, 0x05DE=8064`.
  - Boot policy `0x16ED7` and platform PECI writers (`0x22206`/`0x22249`) branch on `ACTP == 0x09` (`0x014A = 330 W` vs `0x00E6 = 230 W` at `XRAM[0x012E..0x012F]`).
- Because live ACTP switching/restoration on `Discovery_RTX` has not been physically tested (and `0x8168` only defines indices `0..9`), ACTP writes remain disabled on `Predator PH16-71`.

### 4. PL1/PL2 tuning, ERM4 factory calibration, and automatic application (`i9-13900HX`)

- Host bridge `PCI\VEN_8086&DEV_A702&SUBSYS_166C1025&REV_01` is already allowlisted in `IntelMchbarLayouts` (`Bits42To17`), matching `PreySenseDriverBackend.TryReadMchbar`.
- Live `ERM4` (`0xFE708400`, `erm4Coherent=true`) carries the `"Predator"` signature and all 5 valid mode records (`Tau = 56 s`): Quiet `55/157 W`, Balanced `85/157 W`, Performance `95/157 W`, Turbo `140/157 W`, Eco `20/25 W`, with static baseline `140/157 W` (`8C 38 9D` at `+0x99..+0x9B`). Live idle `ERAM +0x14/+0x16` (`eramPl1Pl2Hex="07-D0-07-D0"`) reads `0x07D0` (`250.0 W` BE).
- `DriverFactoryCalibration` captures all 5 profiles directly from `ERM4` without switching modes. `MainViewModel.ApplySavedDriverTuning` and `CpuPowerLimitController.ExecuteCombinedTransaction` switch Acer WMI mode first, confirm mode readback, and then write + verify both MSR `0x610` (honoring static floor) and MCHBAR `0x59A0`/`0x59A4` with coordinated rollback. Physical MSR/MMIO apply/restore on user hardware has not yet been run in this issue.

