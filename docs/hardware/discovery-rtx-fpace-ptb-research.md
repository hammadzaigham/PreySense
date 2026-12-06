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
