# PSYS / platform PECI mapping — Cursor research notes

Date: 2026-12-01 (updated same day)  
Firmware: `ZBJ-KQ EC 1.08` (`artifacts/ec-research/ZBJ-KQ_EC_1.08.bin`, 0x28000)  
Policy: **read-only** analysis + prior live ACTP probe. No direct writes to `0x08C2`/`0x08C4`/`0x08C6`/`0x05A4`.

## Verdict (current)

EC **stages** platform-style power limits when ACTP changes. Packing matches RAPL enable-bit encoding for `0x08C2`/`0x08C4` (and CPU PL1). Host MSR `0x65C` **did not** follow live ACTP toggles. Not production-controllable.

Long-path `XRAM[0x0757]` is a **descriptor routing/service byte**, not a confirmed OpenBMC PSYS PCS index on this image. Route code `0x01` selects an IAMSR-style path that embeds MSR `0x65C`.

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

## PCS / mailbox investigation

### Confirmed

| Fact | Evidence |
| --- | --- |
| Packers `B2:E8B5/E8D0/E8EB/E915/E939/E94D` only stage **values** into `0x0220..` (RAPL-style enable on high byte for PL-like paths). They do **not** write `0x0763`. | Disassembly |
| WrPkgConfig (`cmd 0xA5`) mailbox build at `B2:E760` copies `XRAM[0x0763]` → `0x3409`, `0x0764` → `0x340A`, `0x0765` → `0x340B` | Disassembly |
| Staging block `XRAM[0x0756..0x075B]` is copied into mailbox `0x0762..` (short and long fill paths at `B2:EA40..`) | Disassembly |
| Immediate writers into `XRAM[0x075B]` use PECI **client addresses** `0xA0`/`0xA1`/`0xA2`/`0xB0`/`0xB1`/`0xB2` | Disassembly |
| Short mailbox path copies `0x075B` → `0x0763`. On that path **`0x0763` is the PECI client address**, not an OpenBMC PCS service index. | Disassembly + `PeciMailboxLayout` |
| Command switch at `B2:EA11` treats `XRAM[0x0754] == 0xA5` as the WrPkgConfig long fill | Disassembly (DEC/ADD ladder → long path at `B2:EA5E`) |
| Long mailbox path copies `0x0757` → `0x0763` (and `0x0758..0x075B` → `0x0764..0x0767`) | Disassembly |
| MOVC loaders (`B0:CE*`, `B0:D0*`) fill `0x0756`/`0x0757` from code table base `0x8300`, stride `15`, field offset `+0x14` | Disassembly |
| Descriptor field value `0x01` takes an IAMSR-style path that writes MSR number **`0x005C`** into scratch (`0x0050` / `0x0052`) | Disassembly + table bytes `01 ff 00 5c` |
| Descriptor field value `0x9E` is a redirect sentinel → replace with `XRAM[0x08B2]` | Disassembly |
| Primary `0x8300+0x14` field histogram is dominated by `0x16`/`0x12`; **no** entries store OpenBMC PSYS indices `57..60` | Offline table dump |
| Host MSR `0x65C` unchanged across live ACTP `0x08↔0x07` | Prior live probe |
| Diagnostics may **read** host MSR `0x65C` for correlation (`CpuPowerLimitController.ReadMsrPlatformPowerLimits`) | Production read-only helper |

Production helper: `PreySense.Core.Hardware.PeciMailboxLayout` (unit-tested). Live capture: `PeciMailboxLiveCaptureHardwareTests`.

### Falsified / rejected

| Claim | Result |
| --- | --- |
| ROM table at file/`DPTR` `0x9741 + index*3` holds PCS indices | **Falsified** — bytes are ordinary code (`MOV DPTR` / ALU), not `{26,27,58,59}` service IDs |
| Consecutive `3A 3B` at file `0x2583` are PSYS indices 58/59 | **Rejected** — neighborhood is thermal/constant tables |
| `XRAM[0x0763]` is always the OpenBMC PCS index | **Rejected** — short path proves client-address semantics |
| `XRAM[0x0757]` is the OpenBMC PSYS PCS index on this EC | **Rejected** for the primary descriptor table — field is a routing/service byte; PSYS 57–60 absent |

### Still open (hypothesis only)

1. Exact PCS/service meaning of dominant long-path values `0x16` / `0x12` (not OpenBMC 58/59).
2. Whether platform packers (`0x08C2` family) ever run through the long WrPkgConfig path with those routing bytes, or only stage RAPL-shaped values for a different transport / short path.
3. Why host MSR `0x65C` stays ~310 W across ACTP (lock, BIOS ownership, PECI ignored, or different domain) even though firmware knows how to address `0x65C` via route `0x01`.
4. Dynamic Boost / `nvpcf` interaction.
5. Live capture of `0x0754`/`0x0757`/`0x0763` while platform packers run (read-only; no PSYS writes).

**Do not document OpenBMC 58/59 as confirmed for this EC image.**

## Production follow-ups (safe)

- Diagnostics surface charger `0x05DE`, EC PECI staging raws, and host MSR `0x65C` (read-only correlation).
- Prefer Direct EC CTMP/RPM over WMI; keep WMI fan fallback only.
- Do not ship PSYS knobs.
