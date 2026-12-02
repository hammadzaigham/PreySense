# USB-C-only live capture procedure (read-only)

Date: 2026-12-01  
Machine: `Predator PHN16S-71`  
Policy: **read-only** EUBC/ERAM/XRAM. No PD controller, charger, ACTP, or PSYS writes.

## Goal

Capture a USB-C-only power session and compare it with the existing barrel-power artifacts under `artifacts/ec-research/2026-12-01-usbc-pd-live-capture-*.txt`.

## Preconditions

1. PreySense driver loaded (same elevated environment used for other hardware tests).
2. Barrel DC disconnected.
3. One USB-C PD source attached (prefer a known negotiated contract ≥ 45 W).
4. Windows reports AC power and battery charging or charged.
5. Optional: note wall-adapter / dock model for the capture log (do not invent electrical watts).

## Capture

```powershell
$env:PREYSENSE_RUN_HARDWARE_TESTS = '1'
dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --filter FullyQualifiedName~UsbCPdLiveCaptureHardwareTests
```

The test writes:

`artifacts/ec-research/2026-12-01-usbc-pd-live-capture-<session>-<utc>Z.txt`

`session` is `usb-c-pd0`, `usb-c-pd1`, `barrel`, or `battery` from `0x0B4D`.

## Compare against barrel

| Field | Barrel reference (prior) | USB-C-only expectation |
| --- | --- | --- |
| `0x0B4D` | `3` | `1` or `2` |
| `0x0B16` / `0x0B27` attach | clear | matching port bit set |
| `0x0B48` / `0x0B49` | `0` / `0` | often non-zero negotiated watts |
| Port I/V | `0` | non-zero when contract active |
| `0x0A0C.4` | clear | set when Port 0 attached |
| `ACTP` / `0x05DE` | barrel preset staging | may differ; record only |
| `0x0130` | prior enum byte | record; labels still open |

## Status

- **USB-C PD Port 1 @ 100 W captured** (`0x0B4D=2`, `20 V/5 A`, `TCP2=100`, `0x05DE=1728`). See `2026-12-01-usbc-vs-barrel-comparison.md`.

## Still deferred

- USB-C PD Port 0-only capture
- Barrel↔USB-C hotplug trace of `0x0B4C`
- Confirmed PD controller silicon ID decode (`0x0B32` was `0x00` this session)
- Wall-meter validation of USB-C input power
- Load / hybrid-discharge capture

## Production stance

No USB-C writes. v3.3.5 may expose **read-only** active source + negotiated Fixed-Supply V/I/W in diagnostics; do not map USB-C contracts onto the barrel `ACTP` control.
