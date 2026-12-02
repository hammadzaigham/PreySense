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

## PCS-index investigation (2026-12-01 follow-up)

### Confirmed

| Fact | Evidence |
| --- | --- |
| Packers `B2:E8B5/E8D0/E8EB/E915/E939/E94D` only stage **values** into `0x0220..` (RAPL-style enable on high byte for PL-like paths). They do **not** write `0x0763`. | Disassembly |
| WrPkgConfig (`cmd 0xA5`) mailbox build at `B2:E760` copies `XRAM[0x0763]` → `0x3409`, `0x0764` → `0x340A`, `0x0765` → `0x340B` | Disassembly |
| Staging block `XRAM[0x0756..0x075B]` is copied into mailbox `0x0762..` (short and long fill paths at `B2:EA40..`) | Disassembly |
| Immediate writers into `XRAM[0x075B]` use PECI **client addresses** `0xA0`/`0xA1`/`0xA2`/`0xB0`/`0xB1`/`0xB2` (`B3:DB87`, `B3:D863..`, `B3:DB96`) | Disassembly |
| Short mailbox path copies `0x075B` → `0x0763` (`B2:EA50..EA57`). On that path **`0x0763` is the PECI client address**, not an OpenBMC PCS service index. | Disassembly + `PeciMailboxLayout` |
| Long mailbox path copies `0x0757` → `0x0763` (and `0x0758..0x075B` → `0x0764..0x0767`) | Disassembly — **`0x0757` is the remaining index-candidate slot** |
| Dispatch trampoline `C:6CB0..6CCE` bank-switches to the value packers | `C:6428` + DPTR load |
| Host MSR `0x65C` unchanged across live ACTP `0x08↔0x07` | Prior live probe |

Production helper: `PreySense.Core.Hardware.PeciMailboxLayout` (unit-tested client-address classification only).

### Falsified / rejected

| Claim | Result |
| --- | --- |
| ROM table at file/`DPTR` `0x9741 + index*3` holds PCS indices | **Falsified** — bytes are ordinary code (`MOV DPTR` / ALU), not `{26,27,58,59}` service IDs. Likely confused code-space vs XRAM. |
| Consecutive `3A 3B` at file `0x2583` are PSYS indices 58/59 | **Rejected** — neighborhood is thermal/constant tables (°C-like values), not PECI PCS |
| `XRAM[0x0763]` is always the OpenBMC PCS index | **Rejected** — short path proves client-address semantics; long path uses `0x0757` instead |

### Still open (hypothesis only)

1. What semantic `XRAM[0x0757]` holds on the long WrPkgConfig path (PCS index vs parameter vs vendor ID). MOVC loaders at `B0:CE*` / `B0:D0*` fill `0x0756`/`0x0757` from banked descriptor tables; those tables reference EC regs such as `0x0516` and are **not** yet decoded as OpenBMC `{57..60}`.
2. Whether platform packers (`0x08C2` family) ever run through the long path with OpenBMC-style indices, or only stage RAPL-shaped values for a different transport.
3. Why MSR `0x65C` stays 310 W (lock, BIOS ownership, PECI ignored, or different domain).
4. Dynamic Boost / `nvpcf` interaction.
5. Live read-only capture of `0x0757`, `0x075B`, `0x0763..0x0765`, and `0x0220..` during ACTP changes (no PSYS writes).

**Do not document OpenBMC 58/59 as confirmed for this EC image.**

## Production follow-ups (safe)

- Diagnostics already surface charger `0x05DE` and now staging raws (read-only).
- Prefer Direct EC CTMP/RPM over WMI; keep WMI fallback.
- Do not ship PSYS knobs.
