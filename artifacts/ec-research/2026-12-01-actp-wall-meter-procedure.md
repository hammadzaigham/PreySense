# ACTP / charger InputCurrent — wall-meter validation procedure

Date: 2026-12-01  
Status: **procedure ready**; physical measurements only when a suitable meter is available.  
Do not treat naive `raw_mA × 19.5 V` as proven wall watts.

## Already verified (register path)

| ACTP | Nominal label | `XRAM[0x05DE]` LE | `B1:8178` expectation |
| --- | --- | --- | --- |
| `0x08` | 230 W | 5632 | 5632 |
| `0x07` | 180 W | 4480 | 4480 |

Path: `ACTP` → `B1:F69A` → `B1:8178[2*ACTP]` → `XRAM[0x05DE..05DF]` LE → SMBus slave `0x12` reg `0x3F` (`InputCurrent()`).

## TI BQ24800 semantics (datasheet)

Source: TI `BQ24800` datasheet (`bq24800.pdf`).

- `InputCurrent()` = **REG0x3F**, default sense resistor **RAC = 10 mΩ**.
- LSB **64 mA** on 10 mΩ; valid codes up to **8128 mA**.
- Physical current scales as `I_physical ≈ I_code × (10 mΩ / RAC)`.
  - If RAC were **20 mΩ**, code 5632 ⇒ ~**2816 mA** physical (even further from 230 W @ 19.5 V).
- Hybrid boost / peak-power mode can **supplement from battery** when adapter current hits ILIM1/ILIM2 — wall draw alone may under-read total platform power under GPU+CPU load.
- Sense pins: **ACP/ACN** (input), **SRP/SRN** (charge). Board RAC value is **not** proven from firmware alone.

### Hypothesis (unproven)

`5632 × 19.5 V ≈ 109.8 W` vs 230 W label suggests one or more of:

1. RAC ≠ 10 mΩ or additional scaling in the EC/SMBus bridge;
2. Register is a **policy / headroom** limit, not the adapter nameplate;
3. Sustained wall power is shared with battery supplement / Dynamic Boost;
4. Sensing point voltage ≠ 19.5 V.

## Equipment

- True-RMS AC wall meter (or in-line DC ammeter on adapter output if instrumented).
- PreySense with driver loaded; Hardware Diagnostics / ACTP preset control.
- Optional: second logger for battery current (`MCUR` / Windows battery) to detect supplement.

## Repeatable procedure

1. **Baseline**
   - Idle desktop, dGPU asleep if possible, battery ≥ 50%, CoolBoost off.
   - Note wall watts `W0`, ACTP, `0x05DE`, battery current.
2. **Preset A — ACTP 0x08 (230 W)**
   - Apply via PreySense AC Adapter Power Limit (production path only).
   - Confirm `0x05DE == 5632` and ACTP readback `0x08`.
   - Record idle wall watts `W_idle_08` for 60 s average.
3. **Preset B — ACTP 0x07 (180 W)**
   - Apply; confirm `0x05DE == 4480`.
   - Record idle `W_idle_07` for 60 s.
4. **Load — synthetic**
   - Run sustained CPU+GPU load (e.g. Cinebench + FurMark or equivalent) for ≥ 3 minutes per preset.
   - Log: wall watts peak/average, battery current (sign), GPU/CPU power if available, `0x05DE`, MSR `0x610` / `0x65C` (read-only).
5. **Restore**
   - Return ACTP to the user’s configured / factory preset; confirm `0x05DE` restore.
6. **Optional experimental**
   - Only with owner approval and known electrical limits: brief `0x09` probe. Abort if wall/thermal limits exceeded.

## Pass criteria (interpretation)

| Result | Interpretation |
| --- | --- |
| Wall watts track ~proportional to 5632 vs 4480 under identical load | InputCurrent limit is electrically meaningful; still solve RAC/voltage scaling |
| Wall watts flat across presets while battery discharge increases at lower ACTP | Charger DPM + hybrid supplement — wall meter alone understates platform power |
| Neither wall nor battery changes | Limit not enforced on this path / different RAC domain — do not claim electrical control |

## PreySense product implication

Until this procedure produces measured evidence, UI/docs must keep: **EC preset readback ≠ proven wall watts**. Diagnostics may show `0x05DE` as firmware table units only.
