# USB-C PD live capture (read-only)

Date: 2026-12-01 (local) / capture UTC stamps in companion `.txt` files  
Machine: `Predator PHN16S-71`  
Policy: **read-only** EUBC/ERAM/XRAM + PnP enumeration. No PD controller or charger writes.

## OS / ACPI

| Item | Result |
| --- | --- |
| `ACPI\USBC000\0` | `UCM-UCSI ACPI Device`, Status **OK**, service `UcmUcsiAcpiClient` |
| Power source (WMI) | **AC** (battery charging) |
| EUBC MMIO | `0xFE800B00` (from verified ERAM `0xFE800500`) |

## Live EUBC / arbitration (barrel session)

Captured by `UsbCPdLiveCaptureHardwareTests` with `PREYSENSE_RUN_HARDWARE_TESTS=1`:

| Field | Value | Interpretation |
| --- | --- | --- |
| `0x0B16` (PD0) | `0x00` | Port 0 not attached |
| `0x0B27` (PD1) | `0x00` | Port 1 not attached |
| `0x0B4D` | `3` | Active source = **barrel DC** (matches firmware enum) |
| `0x0B4A` | `3` | Mirror of active source |
| `0x0B4C` | `0x01` | Decision-trace code (barrel path) |
| `0x0B48`/`0x0B49` | `0`/`0` | No negotiated PD watts |
| Port 0/1 I/V | `0` | No PD contract |
| `0x0A0C` | `0x0A`, bit4 clear | PD0 attach mirror clear (consistent with `0x0B16`) |
| `ACTP` | `0x08` | 230 W barrel preset label |
| `0x012E` | `230` | Barrel wattage label |
| `0x05DE` | `5632` | Charger `InputCurrent` staging (BQ units; wall watts unproven) |
| `0x0130` | `0x10` | Adapter/source ID byte (enum labels still open) |

## Correlation

On this barrel-powered session, EC arbitration (`0x0B4D=3`) matches Windows AC presence and zero PD port contracts. Firmware map in `docs/usbc-pd-v340-architecture.md` §2–3 is consistent with the live snapshot.

## Still needed (no writes)

1. Repeat capture while powered **only** from USB-C (expect `0x0B4D` ∈ `{1,2}`, non-zero `0x0B48`/`0x0B49`, attach bits on `0x0B16`/`0x0B27`, and `0x0A0C.4` when Port 0 attaches).
2. Capture during barrel↔USB-C hotplug to watch `0x0B4C` trace codes and `0x05DE` restage.
3. Read PD controller silicon ID (`0x0B32` / UCSI hardware IDs) when a Type-C source is attached.

Raw dumps: `artifacts/ec-research/2026-12-01-usbc-pd-live-capture-*.txt`.
