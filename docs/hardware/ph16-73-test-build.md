# PH16-73 (Emira_ARX) Diagnostic Test Build

This guide is for issue #94 on the **Predator PH16-73** (`Emira_ARX`, BIOS `V1.53`, ZPC EC `1.05`, ITE `0x5570`). It covers:

1. Read-only HID RGB descriptor diagnostics and `EnekRgbClient` fix verification.
2. An opt-in, bounded, self-restoring two-phase native EC fan-table write & physical RPM response validation for Turbo mode (`FANM = 0`).

Extract the experimental test build into a **separate writable folder** from your stable PreySense installation. The executable product name must be `PreySense Experimental`. Use the supplied wrappers to wait for the diagnostic process and report its exit code. Exit stable PreySense from the tray before testing.

---

## Current qualification

- The reporter confirmed OEM WMI Auto, Max and Custom and supplied a coherent native fan-table capture in Turbo. Its WMI mode is `0x05` and its EC selector is `FANM = 0`. Both variant slots for Turbo contain the same factory table. Quiet, Balanced, Performance and Eco retain WMI control. Their native factory preview is unavailable until the mode-to-selector relationship is established.
- Firmware analysis shows that OEM percentage Custom interpolates from the active normal target to the protected Stage 10 ceiling of 6000 CPU / 6100 GPU RPM. The offline decoder and compiler cover the 11 × 11-byte table. Native Firmware Custom and Software absolute RPM, including below-factory and zero-RPM requests, remain gated pending write-back, tachometer, arbitration and restoration evidence. The experimental validation below tests one CPU target in Turbo under OEM Auto.
- ENEK5130 per-target collection routing and read-only ACTP diagnostics are available to test. RGB writes await reporter confirmation on PH16-73. ACTP code `0x09` corresponds to the 330 W factory barrel adapter label. The staging value 8064 is in firmware units. ACTP preset writes remain disabled.

[PH16-73 evidence and experimental checkpoint](https://github.com/hammadzaigham/PreySense/issues/94)

## Part 1: Read-Only HID RGB Diagnostic & `EnekRgbClient` Verification

### 1. Capture HID Lighting Descriptors (Read-Only)

Run the read-only PowerShell diagnostic from the test folder (works on stock Windows PowerShell 5.1 or PowerShell 7+; sends no HID writes):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\Inspect-HidLightingDescriptors.ps1 -OutputJson .\ph16-73-hid-lighting.json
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

## Part 2: Opt-In Two-Phase Native EC Fan Write & RPM Response Validation (PH16-73 Turbo)

Production live EC fan-table writes remain disabled on PH16-73 until hardware writeback, measurable physical RPM response, and exact 132-byte restoration are verified. This single diagnostic command automatically executes two bounded phases on Turbo (`FANM = 0`, 11×11 = 121-byte table + 11 trailing padding bytes = 132-byte snapshot at XRAM `0x0800..0x0883`):

1. **Phase 1 — Write Acceptance (`+50 RPM`, 1 byte)**: Establishes a 2 s baseline, writes a single low byte on the active cooling stage (Stages 1–6), verifies immediate 132-byte readback, samples for 4 s to confirm mutation persistence, restores the exact 132-byte baseline, and samples 2 s post-restore.
2. **Phase 2 — Physical RPM Response (`+500..+1,000 RPM`, preferring `+1,000 RPM`, 2-byte big-endian u16)**: Runs automatically **only if Phase 1 passes completely and restores exact 132 bytes** and the active stage has `>= 500 RPM` headroom before the next stage (Stages 2–6: `+600`, `+750`, `+1,000`, `+600`, `+500` RPM). Establishes an 8 s baseline, writes the 2-byte big-endian CPU target RPM as two deterministic single-byte steps (low byte first, verifying coherent 132-byte readback and permitted intermediate RPM bounds after each byte), samples for 15 s to measure physical tachometer response and persistence, restores in strict reverse byte order (verifying exact 132-byte readback after each byte), and samples 10 s post-restore.

If any prerequisite, readback, persistence, or restoration check fails in Phase 1, Phase 2 is immediately aborted.

### Prerequisites

1. **AC power** connected.
2. **Exit all fan controllers**: close stable PreySense, PredatorSense, and NitroSense.
3. **Turbo mode** active (`WMI 0x05`, `FANM = 0`) with **both fans in OEM Auto**.
4. **Cool, steady state (< 90 °C)** with the CPU fan in an active non-terminal cooling stage (**Stages 2–6** for both phases; Stage 1 runs Phase 1 only and skips Phase 2 cleanly due to +400 RPM adjacent-stage headroom; Stage 0 and Stages 7–10 are skipped automatically).

### Command

Run from an **elevated** PowerShell window in the experimental test folder:

```powershell
powershell -ExecutionPolicy Bypass -File .\Run-PH16-73-FanWrite-Validation.ps1
```
(Or directly: `.\PreySense-Experimental.exe --validate-zpc-fan-write --confirm-experimental-write`)

### Exact Safety Invariants

- **Hardware & Firmware Gate**: Verifies `Predator PH16-73`, BIOS `V1.53`, ZPC EC `1.05`, and ITE Super I/O chip ID `0x5570` before touching EC XRAM.
- **Complete 132-Byte Snapshot Match**: Performs coherent dual-reads of all 132 bytes (`0x0800..0x0883`, including the 11 trailing padding bytes) and resolves the factory variant (`0` or `1`) via XRAM `0x054E` bit 0.
- **Adjacent-Stage & Stage 10 Protection**: Preserves non-decreasing adjacent-stage ordering (`Stage N <= Stage N+1 <= 6,000 RPM`), never modifies Stage 10 (`0x086E..0x0878`, `6000/6100 RPM` terminal ceiling), and never modifies the 11 trailing padding bytes.
- **Thermal & Asleep-GPU Safeguard**: Aborts immediately and restores the exact 132-byte baseline if CPU or GPU temperature reaches **≥ 90 °C**, if GPU temperature is missing while the dGPU is not confirmed asleep, or if AC power, OEM Auto ownership, mode, or active stage changes during sampling.

### Recovery Behavior

- **Before writing in each phase**, PreySense flushes a recovery journal (`zpc-fan-<id>.recovery.json`) with the complete 132-byte baseline and exact byte mutation to disk.
- During normal completion, per-byte failure, or abort, the `finally` block recognizes the baseline, any deterministic intermediate single-byte state, or the complete mutation, reverts applied bytes in strict reverse order, and verifies an exact 132-byte readback match after each restored byte, deleting the journal only when all phases are verified restored.
- If the process is interrupted (crash/power loss) and a `zpc-fan-*.recovery.json` file remains, put the machine back in **Turbo + OEM Auto** on AC and run:

```powershell
.\PreySense-Experimental.exe --recover-zpc-fan-write --confirm-experimental-write
```

---

## What to Share on Issue #94

Review and attach:
1. `hid-lighting-descriptors.json` and `zpc-actp-*.json` (from `Run-PH16-73-ReadOnly-Diagnostics.ps1`).
2. `zpc-fan-*.json` (single consolidated two-phase report from `Run-PH16-73-FanWrite-Validation.ps1`; contains no personal paths, serial numbers, or unique device IDs).
3. `preysense.log` (if you tested RGB and Turbo fan preview in `PreySense-Experimental.exe`).
