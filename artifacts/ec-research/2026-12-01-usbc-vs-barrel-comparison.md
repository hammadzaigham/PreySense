# USB-C-only vs barrel live comparison (PHN16S-71)

Date: 2026-12-01 (local) / captures UTC 2026-12-02  
Policy: read-only. No PD, ACTP, PSYS, or charger writes.

## Captures

| Session | Artifact |
| --- | --- |
| Barrel (prior) | `2026-12-01-usbc-pd-live-capture-20261202-041830Z.txt` |
| USB-C PD Port 1 | `2026-12-01-usbc-pd-live-capture-usb-c-pd1-20261202-052050Z.txt` |
| PECI / MSR companion (USB-C session) | `2026-12-01-peci-mailbox-live-capture-20261202-052050Z.txt` |
| UCSI PnP | `2026-12-01-usbc-pd-ucsi-pnp-20261202-052050Z.txt` |

## Active source confirmation

| Check | Barrel | USB-C session | Result |
| --- | --- | --- | --- |
| Windows power source | AC | AC | Same (AC present) |
| `0x0B4D` | `3` (barrel) | **`2` (PD Port 1)** | USB-C is the active inlet |
| `0x0B4A` mirror | `3` | `2` | Matches |
| Barrel still preferred? | yes | **no** | Barrel was not winning arbitration |
| PD Port 0 attach `0x0B16.0` | clear | clear | Inactive |
| PD Port 1 attach `0x0B27.0` | clear | **set** (`0x89`, nibble `0x08`) | Active port = **1** |
| `0x0A0C.4` (Port 0 mirror) | clear | clear | Correct (Port 0 unused) |

**Verdict:** USB-C was the actual power source (`0x0B4D=2`), not merely attached beside barrel.

## Negotiated PD contract (verified mappings)

Port 1 (`0x0B42/43` current `10 mA` LSB, `0x0B46/47` voltage `50 mV` LSB, `0x0B49` TCP watts):

| Field | Raw | Decoded |
| --- | --- | --- |
| Current | `500` | **5.00 A** |
| Voltage | `400` | **20.00 V** |
| `V × I` | — | **100.0 W** |
| `TCP2` (`0x0B49`) | `100` | **100 W** |
| `TCP` vs `V×I` delta | — | **0 W** |

Port 0 remained idle (`TCP1=0`, I/V=0).  
`0x0B32` silicon ID candidate stayed `0x00` (still unlabeled).  
Trace code `0x0B4C=0x17` recorded for this USB-C selection (barrel prior used `0x01`).

## ACTP / charger / PSYS / CPU / GPU

| Observer | Barrel | USB-C PD1 100 W | Interpretation |
| --- | --- | --- | --- |
| `ACTP` (`0x056D`) | `0x08` (230 W label) | `0x08` (230 W label) | Barrel preset register **unchanged**; not a USB-C watt readout |
| `0x012E` barrel label | 230 W | 230 W | Boot/policy label only |
| PD min threshold `0x01CC` | (not captured) | **90 W** | Matches firmware table for `ACTP` 180/230/330 class |
| `0x05DE` InputCurrent staging | **5632** | **1728** | USB-C path restages charger current (halving path live) |
| Platform PECI `08C2/C4/C6` | 300 / 300 / 291 W (prior ACTP=0x08 live) | **90 / 90 / 80 W** | EC restaged platform limits for PD session |
| Hybrid `0x05A4` | 291 W (prior) | **80 W** | Moved with USB-C session |
| EC-requested CPU PL1/PL2 | 90 / 160 W (typical barrel) | **40 / 50 W** | Source-aware CPU policy on PD |
| Host MSR `0x610` PKG | ~85 / 140 W (prior notes) | **85 / 140 W** | Host package limits unchanged in this sample |
| Host MSR `0x65C` PLATFORM | 310 / 310 W | **310 / 310 W** | Still does **not** follow EC platform staging |
| GPU power limit (NVML) | (not in barrel USB dump) | **25 W** | Low dGPU cap while on 100 W PD (dGPU power draw N/A / asleep path) |
| Hybrid throttle `0x013C.5` | — | inactive | No hybrid step-down flag at idle |

## Battery

| Field | USB-C session |
| --- | --- |
| Win32 charge remaining | 79% |
| Win32 `BatteryStatus` | `2` (AC available) |
| EC battery current | **0 mA** (idle) |
| EC battery voltage | 15.383 V |
| EC battery temp | 25.2 °C |

Idle / near-equilibrium charge at capture time; no hybrid discharge observed under idle load.

## Auto-detection feasibility for PreySense

| Capability | Detectable now? | How | v3.3.5 guidance |
| --- | --- | --- | --- |
| Active inlet Battery / PD0 / PD1 / Barrel | **Yes** | Read `EUBC 0x0B4D` (+ mirror `0x0B4A`) | Safe **read-only diagnostics** |
| Active USB-C port | **Yes** | `0x0B4D` ∈ `{1,2}` | Same |
| Negotiated V / I / W | **Yes** (Fixed Supply) | `0x0B40..0x0B49` with verified LSB | Safe **read-only diagnostics** |
| PD attach flags | **Yes** | `0x0B16` / `0x0B27`, Port0 mirror `0x0A0C.4` | Diagnostics |
| Reflect USB-C watts into ACTP UI | **No** | `ACTP` stayed `0x08` on 100 W PD | Do **not** treat ACTP as USB-C power limit |
| Auto-set adapter limit from TCP watts | **Not yet** | Would require product policy + proof under load | Defer; read-only display only |
| Host PSYS from USB-C | **No** | MSR `0x65C` stuck at 310 W | Do not claim PSYS control |
| UCSI presence | **Yes** | `ACPI\USBC000\0` OK | Status only |

## v3.3.5 vs later

**Reliable for v3.3.5 (read-only):**
1. Active power source enum (`0x0B4D`)
2. Per-port negotiated watts + V/I (`TCP` / `0x0B40..0x0B47`)
3. Charger `0x05DE` staging alongside source (labeled non-electrical)
4. Note that barrel `ACTP` preset is not the USB-C contract

**Not for v3.3.5:**
- Writing PD / UCSI / `0x0B4D`
- Presenting ACTP slider as USB-C power control while `0x0B4D ∈ {1,2}`
- Claiming wall watts from `0x05DE` or host PSYS from EC staging

## UCSI

`ACPI\USBC000\0` remained `OK` / `UcmUcsiAcpiClient` during Direct EC `EUBC` reads (no observed UCSI fault from this capture).
