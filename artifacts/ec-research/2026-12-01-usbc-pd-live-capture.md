# USB-C PD live capture (read-only)

Date: 2026-12-01 (local) / capture UTC stamps in companion `.txt` files  
Machine: `Predator PHN16S-71`  
Policy: **read-only** EUBC/ERAM/XRAM + PnP enumeration. No PD controller or charger writes.

## OS / ACPI

| Item | Result |
| --- | --- |
| `ACPI\USBC000\0` | `UCM-UCSI ACPI Device`, Status **OK**, service `UcmUcsiAcpiClient` |
| Power source (WMI) | **AC** (both barrel and USB-C sessions) |
| EUBC MMIO | `0xFE800B00` (from verified ERAM `0xFE800500`) |

## Live EUBC / arbitration (barrel session)

Captured by `UsbCPdLiveCaptureHardwareTests` with `PREYSENSE_RUN_HARDWARE_TESTS=1`:

| Field | Value | Interpretation |
| --- | --- | --- |
| `0x0B16` (PD0) | `0x00` | Port 0 not attached |
| `0x0B27` (PD1) | `0x00` | Port 1 not attached |
| `0x0B4D` | `3` | Active source = **barrel DC** |
| `0x0B4A` | `3` | Mirror of active source |
| `0x0B4C` | `0x01` | Decision-trace code (barrel path) |
| `0x0B48`/`0x0B49` | `0`/`0` | No negotiated PD watts |
| Port 0/1 I/V | `0` | No PD contract |
| `0x0A0C` | `0x0A`, bit4 clear | PD0 attach mirror clear |
| `ACTP` | `0x08` | 230 W barrel preset label |
| `0x012E` | `230` | Barrel wattage label |
| `0x05DE` | `5632` | Charger `InputCurrent` staging |
| `0x0130` | `0x10` | Adapter/source ID byte |

## Live EUBC / arbitration (USB-C-only session)

Artifact: `2026-12-01-usbc-pd-live-capture-usb-c-pd1-20261202-052050Z.txt`  
Comparison: `2026-12-01-usbc-vs-barrel-comparison.md`

| Field | Value | Interpretation |
| --- | --- | --- |
| `0x0B16` (PD0) | `0x00` | Port 0 not attached |
| `0x0B27` (PD1) | `0x89` | Port 1 attached (`bit0`, nibble `0x08`) |
| `0x0B4D` | **`2`** | Active source = **USB-C PD Port 1** |
| `0x0B4A` | `2` | Mirror matches |
| `0x0B4C` | `0x17` | USB-C selection trace |
| `0x0B48`/`0x0B49` | `0`/`100` | Port1 negotiated **100 W** |
| Port1 I/V | `500` / `400` | **5.00 A / 20.00 V** (`V×I` = 100 W) |
| `0x0A0C.4` | clear | Correct (Port 0 unused) |
| `ACTP` | `0x08` | Still barrel preset **label** (not PD watts) |
| `0x05DE` | **1728** | Restaged for USB-C path (vs barrel 5632) |
| `0x01CC` PD min | `90` W | Threshold for this `ACTP` class |
| EC CPU PL1/PL2 | `40` / `50` W | Source-aware vs barrel-class 90/160 |
| Platform PECI staging | `90` / `90` / `80` W | Moved with USB-C session |
| Host MSR `0x65C` | `310` / `310` W | Still does not follow EC staging |
| Battery current | `0` mA | Idle / not hybrid-discharging at capture |

## Correlation

- Barrel session: `0x0B4D=3` with zero PD contracts.
- USB-C session: `0x0B4D=2` with Port1 Fixed-Supply **20 V / 5 A / 100 W**; `TCP2` matched `V×I` exactly.
- Firmware map in `docs/usbc-pd-v340-architecture.md` §2–3 and §11 is consistent with both live snapshots.

## Still needed (no writes)

1. USB-C PD **Port 0** only capture.
2. Barrel↔USB-C hotplug to watch `0x0B4C` / `0x05DE` transitions.
3. Load + hybrid-discharge capture (`MCUR` negative, `0x013C.5`).
4. Wall / inline meter proof for `0x05DE` vs true input watts.
5. Non-zero `0x0B32` silicon ID when available.

Raw dumps: `artifacts/ec-research/2026-12-01-usbc-pd-live-capture-*.txt`.
