# Live ACTP / platform-power probe notes — 2026-12-01

Hardware: Predator PHN16S-71, EC 1.08, PreySenseDriver RUNNING.  
Policy: verified ACTP production writes only (`0x08`↔`0x07`) with restore; no direct `0x08C2` writes.

## Baseline → 180 W → restore

| Field | ACTP 0x08 | ACTP 0x07 | Restored 0x08 |
| --- | ---: | ---: | ---: |
| 0x05DE mA (LE) | 5632 | 4480 | 5632 |
| ≈ W @ 19.5 V | 109.8 | 87.4 | 109.8 |
| B1:8178 expected mA | 5632 | 4480 | 5632 |
| 0x012E label W | 230 | 230 | 230 |
| 0x08C2 (BE, 0.125 W) | 0x0960 (300 W) | 0x0A78 (335 W) | 0x0960 (300 W) |
| 0x08C4 | 0x0960 | 0x0A78 | 0x0960 |
| 0x08C6 | 0x0918 (291 W) | 0x0A78 | 0x0918 |
| 0x05A4 | 0x0918 | 0x0A78 | 0x0918 |
| CPU PL1/PL2 ERAM | 90/160 W | 90/160 W | 90/160 W |
| MSR 0x65C PLATFORM | 310/310 W | 310/310 W (unchanged) | 310/310 W |

## Takeaways

1. Effective ACTP enforcement = charger InputCurrent via `0x05DE`, exact table match.
2. EC platform staging registers move with ACTP but host MSR PSYS did not; do not ship PSYS UI control yet.
3. Extracted EC image: `artifacts/ec-research/ZBJ-KQ_EC_1.08.bin` (160 KB).

Authoritative narrative: `docs/ec-native-igpu-and-power-research.md` §5.
