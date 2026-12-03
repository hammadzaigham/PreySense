# PH16-73 (Emira_ARX) Diagnostic Test Build

This guide is for issue #94 on the **Predator PH16-73** (`Emira_ARX`, BIOS `V1.53`, ZPC EC `1.05`, ITE `0x5570`). It covers:

1. Read-only HID RGB descriptor diagnostics and `EnekRgbClient` fix verification.
2. An opt-in, bounded, self-restoring single-byte native EC fan-table write validation for Turbo mode (`FANM = 0`).

Extract the experimental test build into a **separate writable folder** from your stable PreySense installation. Exit stable PreySense from the tray before testing.

---

## Part 1: Read-Only HID RGB Diagnostic & `EnekRgbClient` Verification

### 1. Capture HID Lighting Descriptors (Read-Only)

Run the read-only PowerShell diagnostic from the test folder (works on stock Windows PowerShell 5.1 or PowerShell 7+; sends no HID writes):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\LightingDiagnostics\Inspect-HidLightingDescriptors.ps1 -OutputJson .\ph16-73-hid-lighting.json
```

What to check in the console output / JSON:
- Look for `ENEK5130` (or vendor `1025` / Acer lighting) collections with `UsagePage: 0xFF5A`.
- Confirm whether Feature Report `0xA4` (11-byte RGB write report) is advertised on that collection.
- Confirm whether read-only Feature Report `0xA1` succeeds and lists lighting targets (e.g., `0x21` keyboard, `0x83` cover logo).

### 2. Verify `EnekRgbClient` Fix in PreySense Experimental

1. Stop or exit `AcerLightingService` / PredatorSense if running so PreySense owns the HID interface cleanly.
2. Launch `PreySense-Experimental.exe` from the separate test folder and open **Lighting**.
3. Test changing a static keyboard zone color, brightness, and a hardware effect (e.g. Breathing or Wave), then confirm whether the keyboard and/or cover logo respond immediately and whether any errors appear in `preysense.log`.

---

## Part 2: Opt-In Bounded Native EC Fan Write Validation (PH16-73 Turbo)

Production live EC fan-table writes remain disabled on PH16-73 until hardware writeback and restoration are verified. This diagnostic runs a single-byte, self-restoring probe on Turbo (`FANM = 0`, 11×11 = 121-byte table at XRAM `0x0800..0x0878`).

### Prerequisites

1. **AC power** connected.
2. **Exit all fan controllers**: close stable PreySense, PredatorSense, and NitroSense.
3. **Turbo mode** active (`WMI 0x05`, `FANM = 0`) with **both fans in OEM Auto**.
4. **Cool, steady state (< 90 °C)** with the CPU fan in an active non-terminal cooling stage (**Stages 1–6**; Stage 0 idle-off and Stages 7–10 are skipped automatically). If the laptop is cold in Stage 0, let a brief light workload warm it past 55 °C into Stage 1+ and close the workload before running the command.

### Command

Run from an **elevated** PowerShell window in the experimental test folder:

```powershell
.\PreySense-Experimental.exe --validate-zpc-fan-write --confirm-experimental-write
```

### Exact Safety Invariants

- **Hardware & Firmware Gate**: Verifies `Predator PH16-73`, BIOS `V1.53`, ZPC EC `1.05`, and ITE Super I/O chip ID `0x5570` before touching EC XRAM.
- **Exact 121-Byte Baseline Match**: Performs a coherent dual-read of XRAM `0x0800..0x0878` and resolves the factory variant (`0` or `1`) via XRAM `0x054E` bit 0. Any modified table, wrong mode, or wrong `FANM` slot is rejected with zero writes.
- **Single-Byte Bounded Delta**: Modifies only the **CPU target RPM low byte** of the active non-terminal stage (Stages 1–6) by **+50 RPM** (`0x0812`, `0x081D`, `0x0828`, `0x0833`, `0x083E`, or `0x0849`), strictly below the next stage's CPU target RPM and without crossing a high-byte boundary.
- **Stage 10 Terminal Ceiling Protected**: Stage 10 (`0x086E..0x0878`, `6000/6100 RPM` Custom boost ceiling) is never written and is checked verbatim before and after.
- **Thermal Ceiling**: Aborts immediately and restores the baseline if CPU or active GPU temperature reaches **≥ 90 °C** (or if AC power, OEM Auto ownership, mode, or stage changes during the 4-second observation window).

### Recovery Behavior

- **Before writing the single byte**, PreySense flushes a recovery journal (`zpc-fan-<id>.recovery.json`) to disk.
- During normal completion or abort, the `finally` block reverts the single byte and verifies an exact 121-byte readback match against the factory baseline, then deletes the recovery journal.
- If the process is interrupted (crash/power loss) and a `zpc-fan-*.recovery.json` file remains, put the machine back in **Turbo + OEM Auto** on AC and run:

```powershell
.\PreySense-Experimental.exe --recover-zpc-fan-write --confirm-experimental-write .\zpc-fan-<id>.recovery.json
```

Recovery only accepts the exact factory table or the exact single-byte probe mutation on matching hardware. If exact restoration still cannot be verified, switch performance modes in OEM Auto (or reboot) so the EC reloads the factory ROM table before running any load.

---

## What to Share on Issue #94

Review and attach:
1. `ph16-73-hid-lighting.json` (from Part 1) and whether keyboard/logo lighting responded in PreySense Experimental.
2. `zpc-fan-<id>.json` (sanitized report from Part 2; contains no personal paths, serial numbers, or unique device IDs).
