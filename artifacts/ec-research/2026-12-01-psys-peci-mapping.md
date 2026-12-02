# PSYS / platform PECI mapping — Cursor research notes

Date: 2026-12-01  
Firmware: `ZBJ-KQ EC 1.08` (`artifacts/ec-research/ZBJ-KQ_EC_1.08.bin`, 0x28000)  
Policy: **read-only** analysis + prior live ACTP probe. No direct writes to `0x08C2`/`0x08C4`/`0x08C6`/`0x05A4`.

## Verdict (current)

EC **stages** platform-style power limits when ACTP changes. Packing matches RAPL enable-bit encoding for `0x08C2`/`0x08C4` (and CPU PL1). Host MSR `0x65C` **did not** follow live ACTP toggles. Not production-controllable.

## Register map

| Addr | Role (working) | Units | Readers | Writers |
| --- | --- | --- | --- | --- |
| `0x08C2` | Platform limit A (Tau 0x21) | 0.125 W BE | PECI packer `B2:E8B5` | `B3` ACTP policy |
| `0x08C4` | Platform limit B (Tau 0x01) | 0.125 W BE | `B2:E8D0` | `B3` ACTP policy |
| `0x08C6` | Platform limit C + ext | 0.125 W BE | `B2:E8EB` (+`0x08C8/C9`) | `B3` ACTP policy |
| `0x05A4` | Hybrid/ACTP staging | 0.125 W BE | `B2:E915` (different pack) | ACTP + hybrid `B1:9C2A` |
| `0x0514/0516` | CPU PL1/PL2 | 0.125 W BE | `B2:E939/E94D` | Mode/power paths |

## ACTP immediate table (firmware)

| Path helper | `08C2`/`08C4` | `08C6`/`05A4` | Notes |
| --- | --- | --- | --- |
| `B3:E00F` | `0x0960` (300 W) | `0x0918` (291 W) | Matches live `ACTP=0x08` |
| `B3:E0BF` | `0x0A78` (335 W) | (via callers) | Matches live `ACTP=0x07` |

## Open items

1. Decode descriptor table at `0x9741 + index*3` → WrPkgConfig PCS index/param.
2. Confirm whether packers map to OpenBMC indices 58/59/57/60.
3. Explain why MSR `0x65C` stays 310 W (lock bit, BIOS ownership, PECI ignored, different domain).
4. Correlate NVIDIA Dynamic Boost / `nvpcf` with EC staging.
5. Controlled read-only stress: ACTP change + RAPL energy counters (still no EC PSYS writes).

## Production follow-ups (safe)

- Diagnostics already surface charger `0x05DE` and now staging raws (read-only).
- Prefer Direct EC CTMP/RPM over WMI; keep WMI fallback.
- Do not ship PSYS knobs.
