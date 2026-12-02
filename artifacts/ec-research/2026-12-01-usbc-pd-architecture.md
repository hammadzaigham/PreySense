# USB-C / PD architecture — firmware investigation (draft)

Date: 2026-12-01  
Firmware: `ZBJ-KQ EC 1.08`  
Policy: read-only disassembly. No PD controller writes from PreySense.

**Canonical write-up:** [`docs/usbc-pd-v340-architecture.md`](../../docs/usbc-pd-v340-architecture.md) (full dual-port / UCSI / SMBus audit). This file keeps a short observed-vs-hypothesis checklist used during Cursor’s parallel PECI pass.

## Scope

Continue beyond ACTP barrel-adapter presets. Identify PD path, contracts, and how USB-C relates to ACTP / battery supplement.

## Observed (code / prior live notes)

| Item | Evidence | Status |
| --- | --- | --- |
| `XRAM[0x0A0C]` is **not** a `VGAF`/`UMAS` mirror | Cleared at `B0:AB91`; bit3 cleared sleep path `B0:BEA6`; bit4 set/cleared at `B1:DC55` / `B1:DCC7` from `0x0B16` | **Observed** (prior + re-confirmed) |
| `B1:DC55` sets `0x0A0C |= 0x10` then samples `0x0B16` | `& 0x1C` then branch; may set `ERAM 0x0562 |= 0x80` | **Observed** |
| `B1:DCC7` clears `0x0A0C &= ~0x10` and related PD flags | Also clears bits in `0x0565`, `0x0B3D`, `0x0B2F`; writes `0x0B09=0xFF` | **Observed** (disconnect / teardown style) |
| `0x0B16` polled as USB-C/PD status nibble | Multiple DPTR loads; used as presence/role qualifier | **Observed** as status byte; bitfield meaning partially decoded (`& 0x1C`) |
| Parallel block around `0x0B27` / `B1:DD06` | Similar structure to `0x0B16` path; sets `0x0562 |= 0x20` | **Observed** — second Type-C port |
| `B1:DF8B` classifies `XRAM[0x0130]` values `0x44` / `0x55` into `0x0ED7` | Looks like adapter/source ID enum → internal code | **Observed** mapping; semantic labels unknown |
| Live barrel session: `0x0B4D=3`, PD ports `0`, `0x0A0C.4=0`, ACTP `0x08` | `UsbCPdLiveCaptureHardwareTests` + `2026-12-01-usbc-pd-live-capture.md` | **Live verified** |
| Live USB-C-only Port1: `0x0B4D=2`, `20 V/5 A/100 W`, `TCP2=100`, `0x05DE=1728` | `...usb-c-pd1-20261202-052050Z.txt` + comparison report | **Live verified** |
| `ACTP` unchanged (`0x08`) while USB-C is active inlet | Same USB-C capture | **Live verified** |
| `ACPI\USBC000\0` UCSI client OK | PnP + `UcmUcsiAcpiClient` | **Live verified** (both sessions) |

## Hypotheses (unproven)

| Claim | Why unproven |
| --- | --- |
| PD controller is a discrete TCPC on EC SMBUS/I2C | Need bus address + register map xref; not yet isolated |
| Negotiated PDO voltage/current live in `0x0B40..0x0B48` block | `B1:DC55` zeroes `0x0B40..` / `0x0B44` / `0x0B48` on a path — looks like contract clear, not proven fields |
| EPR / >100 W USB-C contracts are supported | No EPR string/constants confirmed; ACTP table has high watt labels that may be barrel-only |
| USB-C input-current enforcement shares `0x05DE` / BQ `InputCurrent()` | Plausible via ACTP remapping when source is Type-C; not demonstrated live on USB-C-only power |
| Source vs sink role is `0x0B16` bit0 or bit3 | Bit tests exist; role names not labeled in EC |

## Relationship to ACTP / barrel / battery

| Domain | Working model |
| --- | --- |
| Barrel + ACTP | Verified charger `InputCurrent` staging (`0x05DE`) |
| USB-C | Separate status machine (`0x0B16`, `0x0A0C.4`, `0x0Bxx` scratch) |
| Battery supplement | BQ hybrid boost (datasheet) + EC hybrid throttle `0x013C` / PECI `0x05A4` — shared under high load regardless of inlet |

**Do not** treat existing ACTP UI as complete USB-C Power Delivery support.

## Next firmware steps

1. Trace writers of `0x0B16` (TCPC IRQ / poll).
2. Identify SMBus/I2C slave used before `0x0Bxx` updates.
3. Live read-only capture: boot on USB-C vs barrel — dump `0x0A0C`, `0x0B16`, `0x0B27`, `0x0B40..0x0B48`, ACTP, `0x05DE`, `0x0130`.
4. Map `0x0130` / `0x0ED7` enums against Acer adapter IDs.
5. Check DSDT for UCSI / UCMX nodes vs EC-only PD.

## Production stance

No USB-C controls. Optional future diagnostics: read-only `0x0A0C` / `0x0B16` alongside ACTP once bit meanings are verified on hardware.
