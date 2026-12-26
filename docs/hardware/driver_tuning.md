# Driver tuning

PreySense applies per-mode CPU limits through **PreySenseDriver**. On supported adapters, PreySense applies absolute per-mode GPU caps through its built-in GPU power library.

## Core Ultra 200HX register discovery

The host-bridge allowlist includes Intel's documented 200HX IDs `7D1C`, `7D2D`
and `7D2F`. Earlier code omitted the last two and could report "Could not find
CPU power registers" before attempting a power-limit transaction. For these
bridges, discovery reads the enabled MCHBAR at PCI configuration offset `48h`
using address bits `41:17`; package power limits remain at MCHBAR offset `59A0h`.
No physical base address is assumed, and unknown bridges remain rejected.

Sources: [Intel device IDs, document 832586](https://cdrdv2-public.intel.com/832586/832586_006.pdf)
and [Intel MCHBAR definition, document 835538](https://edc.intel.com/content/www/jp/ja/design/publications/core-ultra-p200s-series-processors-cfg-mem-registers/001/mchbar-base-address-register-mchbar-0-0-0-pci-offset-48/).
This fixes a documented discovery gap; it does not establish that every failure
with the same message has this cause or that firmware permits writes.

## Driver service

PreySense extracts `PreySenseDriver.sys` to `%ProgramData%\PreySense\Drivers` and registers the demand-start kernel service `PreySenseDriver`. If Windows returns **ERROR_FILE_NOT_FOUND (2)** on start, the SCM `ImagePath` is usually stale (upgrade, cleaned ProgramData, or a leftover service with a missing `.sys`). PreySense re-extracts the binary, recreates the service, and retries once. Run as Administrator if recreation is denied.

## Enablement and persistence

Enable Tuning is stored as `General.HardwareTuningEnabled` in `preysense.json`. When it is on, mode changes, AC/battery source profiles, startup, and resume apply that mode's saved CPU PL1/PL2/Tau and saved GPU power limit (`GpuPowerCapWatts`) from JSON. Unsaved editor values are not used for automatic restores.

- **Apply** writes the current editor values to hardware.
- **Save** applies those values and persists the mode profile after a successful driver transaction.
- **Reset** restores the mode to captured factory defaults.
- Disabling tuning leaves Acer mode switching active without custom CPU/GPU writes.

Unset user tuning fields stay null in JSON. The editor shows captured factory defaults as display fallbacks. Calibration never writes user profiles; only explicit Save does. Incomplete user profiles are skipped by automatic application.

## Factory calibration

At startup, missing factory defaults are captured automatically into `Tuning.FactoryDefaults` without a prompt. Calibration also reads global static CPU PL1/PL2 from MSR 0x610 into `FactoryStaticCpuPl1Watts` / `FactoryStaticCpuPl2Watts`. Existing complete defaults (including static floors) are preserved. Failed or incomplete captures are not saved.

When an Acer ERM4 (`"Predator"`) profile table is present, calibration reads all five mode CPU limits and GPU per-mode wattage baselines from that table without switching modes. On SKUs without ERM4 (for example PHN16-72), calibration switches each Acer mode briefly, settles, and reads live MCHBAR MMIO CPU PL1/PL2/Tau only. Calibration saves `Erm4GpuProfilesSupported: false` and leaves the GPU baseline unset. A saved CPU-only calibration can be recognized without switching modes again. Each selected mode is checked after the 2-second settling interval. The original mode is restored, allowed to settle, and read back before any captured defaults can be saved; restoration failure is reported, including the original capture error if both operations fail. Read-only locked MMIO limits can be captured, but later writes still honor the lock.

When applying CPU limits at or below those calibrated static floors, PreySense writes MMIO only and leaves MSR 0x610 unchanged. Raises above the floors still write both MSR and MMIO. Reset restores MSR 0x610 to the calibrated static floors when live MSR is above them, then writes the mode’s factory MMIO limits.

## Application order

All manual, automatic, and session-restore operations share the mode-switch semaphore.

1. Apply or clear the NVIDIA GPU runtime power limit via `PreySense.GpuPower` (`NVAPI`/`NVPCF` PCF V2 Bank 5) when GPU limits are managed.
2. Switch the Acer performance mode when restoring or switching modes. Manual Apply/Save with CPU-only changes does not switch Acer mode.
3. Write CPU package MSR and MCHBAR MMIO limits last, because an EC transition can reload CPU limits. Mode restores still switch Acer mode before CPU-only writes.

CPU writes snapshot register state, validate finite time windows and power ranges before conversion, check lock bits, verify readback, and attempt rollback on failure. A driver write returning failure is treated as potentially partial and also triggers verified rollback. Startup restore reports partial failure rather than claiming full success.

## Hardware discovery

No laptop-model or BIOS-version name check is required. Tuning still needs:

- Driver initialization
- A catalogued Intel host bridge / MCHBAR layout (`IntelMchbarLayouts`; includes Raptor/Arrow/Panther IDs such as `A702`, `7D1C`, `4637`, `463B`, `B002`)
- Either live ERM4 discovery (`OperationRegion(ERM4)` / `"Predator"` signature at known bases such as `0xFE800400` / `0xFE708400`) **or** Acer mode switching plus readable MCHBAR package limits for CPU-only factory capture

EC ERAM requested PL1/PL2 diagnostics (`EcDiagnosticsReader`) validate `5.0..500.0 W` bounds (`EramPowerReadingStatus.OutOfRange` preserves raw 16-bit words without treating values such as `1536.2 / 4096.2 W` on unverified Panther Lake `FPACE_PTB` layouts as valid power measurements). No speculative EC writes are performed on unverified platforms.

CPU tuning works without ERM4. ERM4 provides per-mode GPU wattage baselines when present, while a supported NVIDIA adapter enables the GPU power limit independently of ERM4.

GPU thermal-trip editing and injected ACPI controls are removed. Temperature telemetry and NVIDIA thermal-throttle reporting are unchanged.

## Audit references and limits

The package-limit register at MCHBAR + `0x59A0` is documented by [Intel's 13th-generation register reference](https://edc.intel.com/content/www/us/en/design/publications/13th-generation-core-processors-datasheet-volume-2-of-2/package-power-limit-package-rapl-limit-0-0-0-mchbar-pcu-offset-59a0/). Its lock makes the settings read-only; it does not prohibit reading them. The 7-bit time window follows `2^Y × (1 + F/4) × TimeUnit`, including encoded zero. Live calibration decodes zero rather than substituting a 56-second default; the editor then rounds/snaps the captured seconds to its supported selections. The apply API's `tauEncoded == 0` convention (preserve the previous window) is separate from hardware decoding.

The audit used mocked writes and mode controls. It did not exercise live tuning or calibration. EC settling, Acer-specific profile bytes, static-floor policy, and behavior on additional SKUs still require physical-machine verification; Intel's register documentation alone does not establish those Acer policies.

## Calibration orchestration

Startup requests one capture when factory profiles or static CPU limits are incomplete. Concurrent callers share that operation. The mode-switch gate and busy state cover the complete hardware capture; pending mode requests are cancelled before capture begins. The prior busy state and gate are restored on every exit.

A successful capture replaces the complete factory-profile set and its global metadata in one validated JSON update. Invalid or interrupted captures do not commit partial results. User tuning controls remain separate from captured factory defaults.

Enabling tuning waits for any active capture and requires both complete mode defaults and valid static CPU limits. It does not initiate calibration. Startup session restoration does not hide a calibration failure behind a generic success message. No calibration prompt, progress UI or retry control is added.

## GPU power limit in watts

`PreySense.GpuPower` controls the GPU runtime power limit through the NVIDIA user-mode driver (`nvapi64.dll` / `nvapi64_impl.dll` / `nvpcf.sys`) using dynamic PE entry-point resolution, adapter identity binding, and NVML min/max power constraints. Runtime caps are written to PCF V2 Bank 5 (`selector = 4`), while `selector = 8` reads the unoverridden live policy baseline and Bank 6/7 (`selector = 5`/`6`) are inspected to warn when an external power limit is overriding PreySense's cap.

On ERM4 systems, the GPU Power Limit slider defaults to the captured Acer factory wattage for the selected mode when available. On non-ERM4 systems (`Erm4GpuProfilesSupported == false`), it defaults to the GPU power-cap backend's reported maximum across all modes and in Games. When the backend is unavailable, the slider is disabled and no substitute range is reported. A saved `GpuPowerCapWatts` takes precedence. The allowed range starts at 5 W (or the adapter's reported minimum if higher) up to the adapter's reported maximum.

Apply a watt limit with its Acer mode already selected. Editing the watt limit does not switch modes. Saved limits are reapplied when you select a mode, and switching to a mode or game without a saved limit clears any active Bank 5 override. On supported laptops, the limit may affect Dynamic Boost and the shared CPU+GPU power budget. The enforced limit and actual power draw depend on the driver, firmware, and workload.

### When the GPU power limit is unavailable

If NVIDIA power control cannot initialize, check **Hardware Diagnostics** for the state of **NVIDIA Platform Controllers and Framework** (`nvpcf`). If the driver is missing, install the full NVIDIA notebook driver for the laptop and restart Windows. If it is stopped, check whether the device is enabled under **System devices** in Device Manager. If it is running, keep the reported status code for troubleshooting. A readable power range alone cannot confirm that the driver accepts power changes.

The [PHN16-72 report](https://github.com/hammadzaigham/PreySense/issues/187#issuecomment-8102741657) showed a 20–140 W range and two PCF initialization failures (`rc=-6`). The earlier Probe capture listed the ACPI device but no driver service. The return code alone does not establish why the service was unavailable. Across NVIDIA laptops, a failed acquisition now clears stale write qualification and checks the service on the background discovery path. A later successful refresh restores control. The check leaves GPU telemetry, Acer profile offsets, adapter selection and the existing sleep-safe write rules intact.

## Command line

Run one-shot hardware commands from an elevated PowerShell session with the PreySense desktop app closed.

```powershell
.\PreySense.exe --help | Out-Host
.\PreySense.exe --version | Out-Host
.\PreySense.exe --tune --pl1 35 --pl2 55 --tau 28 | Out-Host
.\PreySense.exe --tune --gpu-power-limit 100 | Out-Host
.\PreySense.exe --tune --clear-gpu-power-limit | Out-Host
```

`--help` (`-h`, `-?`, or `--tune --help`) prints CLI usage, `--version` prints the application version, `--minimized` / `--hidden` / `--tray` launch the desktop app minimized to the tray, and `--key=value` syntax is supported alongside `--key value`. `--clear-gpu-power-limit` releases any active GPU power limit. You can combine CPU limits with a GPU power limit or clear in one invocation. Omitted CPU fields use the current hardware values. The command applies settings to the current mode without saving a profile or switching modes. Exit codes are 0 for success, 1 for tuning failure, 2 for invalid usage, and 3 when another PreySense instance is running.
## Global CPU thermal limit

**Tuning → Tuning Settings → CPU Thermal Limit [PROCHOT]** shows the effective Intel TCC activation temperature, the CPU’s Tj-Max, and the selected target. The switch and slider stage edits locally. The inline **Save** icon applies and verifies the setting before saving it globally. The inline **Reset** icon restores the factory offset and clears the saved target. Saving with the switch off also restores the captured factory offset.

Mode settings and game profiles do not own this setting. Startup, mode transitions and resume reconcile the saved global target if the firmware changed the offset. The allowed target starts at the higher of 60 °C and the CPU’s minimum representable activation temperature. It ends at the detected Tj-Max, where the programmed offset is zero.

The controller requires a single CPU package, a known Intel offset mask, `MSR_PLATFORM_INFO[30]` programmability, and an unlocked `MSR_TEMPERATURE_TARGET[31]`. It captures the original offset before the first application write and associates the baseline with the local system and BIOS. The controller changes only the offset field and verifies the register after each write. A failed confirmation attempts to restore a safe prior offset while preserving unrelated bits. BIOS-locked or unsupported systems retain thermal readback where available.

Software Custom uses the verified effective activation temperature in its existing near-limit response. User-defined temperature and RPM points, smoothing below the immediate zone, and hysteresis remain in effect. Firmware Custom and Auto continue to run the EC's own fan control. Changing the TCC limit does not publish or rewrite a fan table. [Software thermal demand](software-cpu-thermal-demand.md) · [Hardware evidence](equivalence-evidence.md#global-cpu-thermal-limit)

## Intel EPO and CPU frequency limits

On a PHN16S-71 running Balanced, Intel IPF/DTT can replace the Windows maximum-frequency settings for the two processor efficiency classes while the base scheme and overlay stay unchanged. **Tuning → Tuning Settings → Intel EPO Override** lets PreySense manage these limits while keeping the Intel services and other Dynamic Tuning policies active. Apply the override and then save the P-core and E-core frequency limits for the desired mode. The maintainer verified this configuration on the PHN16S-71 using Balanced. [Issue #153](https://github.com/hammadzaigham/PreySense/issues/153) · [Windows maximum-frequency settings](https://learn.microsoft.com/en-us/windows-hardware/customize/power-settings/options-for-perf-state-engine-maxfrequency)

PreySense uses the active scheme and its eligible overlay. It maps P-core and E-core requests to the CPU’s detected classes and checks the written AC and battery values. When an active game resumes, its current Quick Gaming processor requests and inherited mode values are reapplied once through the same path. Leaving the game returns control to the mode profile.
