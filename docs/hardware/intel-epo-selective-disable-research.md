# Intel DTT EPO Selective Disable & PreySense Replacement Research (`PHN16S-71` / `ARL-HX 0xC066`)

## 1. Executive Summary

On the Predator `PHN16S-71` (`Intel Core Ultra 9 275HX`, CPUID `0xC0662` → `0xC066`, IPF `2.3.20306.4`, DTT `9.1.10011.2963`), Intel Dynamic Tuning Technology's **Energy Performance Optimizer (`DptfPolicyEnergyPerformanceOptimizer.dll`, Policy GUID `64BA264E-AEDE-E244-8796-95E7D0584890`)** dynamically writes Windows processor power settings on `Balanced` power schemes via `Dptf.dll` → `pipe://ipfsrv.dptf` → `ipf_uf.exe` (`ipfsvc`, `dppe.c`) → `PowrProf!PowerWriteACValueIndex` / `PowerWriteDCValueIndex` + `PowerSetActiveScheme`.

Live 120-second testing (`task-445`, `task-470`) confirmed that on `Balanced` AC:
- EPO overwrites `PROCFREQMAX` / `PROCFREQMAX1` (`5300` / `4700` MHz) and `PERFEPP` / `PERFEPP1` (`25` / `33`) during gear/workload transitions.
- Event-driven reconciliation calling `PowerSetActiveScheme` triggers `onOperatingSystemPowerSchemeChanged` inside EPO, causing an immediate `< 1 s` ping-pong overwrite.
- `Balanced` DC EPP and `SCHEDPOLICY` / `SHORTSCHEDPOLICY` persist without EPO overwrite.

---

## 2. Complete EPO Inventory vs. PreySense (`epo.config` Segment 9 `0xC066`)

`epo.config` (`24,063` bytes, 23 segments, 16-byte `<HHHHII` header with magic `0xD07F`, 32-bit FNV-1a seed-0 checksum, LZMA-Alone payload, no cryptographic signature) selects **Segment 9 (`0x02548`)** for `0xC066`:

- **OS Settings Targeted by Segment 9 (`P1..P12`, 8 of 18 global settings):**
  - `FrequencyCapAtom` (`75b0ae3f-bce0-45a7-8c89-c9611c25e100`, `PROCFREQMAX`)
  - `FrequencyCapCore` (`75b0ae3f-bce0-45a7-8c89-c9611c25e101`, `PROCFREQMAX1`)
  - `EnergyPerfPreferenceAtom` (`36687f9e-e3a5-4dbf-b1dc-15eb381c6863`, `PERFEPP`)
  - `EnergyPerfPreferenceCore` (`36687f9e-e3a5-4dbf-b1dc-15eb381c6864`, `PERFEPP1`)
  - `CPMinCoresAtom` (`0cc5b647-c1df-4637-891a-dec35c318583`, `CPMINCORES`)
  - `CPMaxCoresAtom` (`ea062031-0e34-4ff1-9b6d-eb1059334028`, `CPMAXCORES`)
  - `SoftParkLatency` (`97cfac41-2217-47eb-992d-618b1977c907`, `SOFTPARKLATENCY`)
  - `ParkingPolicy` (`71021b41-c749-4d21-be74-a00f335d582b`, `CPINCREASEPOLICY` / parking)
- **Other Segment 9 Actions:** `EPOT` (`AC Balanced` Gear `2`, `DC Balanced` Gear `5`), `CLMT` (`Collaboration`, `VC IP Alignment` via `SET_OPTIMIZATION_SLIDER` `0x3b4` / `0x3bf` / `0x3ba`), and `SocGear`. `EnduranceGaming`, `PerformanceGameMode`, `Customizations`, `IEOT`, and `EPOSFT` are **absent** from Segment 9.
- **What EPO Does NOT Manage:** CPU `PL1`/`PL2`/`Tau` (RAPL `0x610` / MCHBAR), `PERFBOOSTMODE` (`be337238-...`), `SCHEDPOLICY` / `SHORTSCHEDPOLICY`, GPU power caps, EC fan curves, or display refresh rates.

### Impact of Disabling EPO Frequency/EPP Writes

| Capability | Lost if EPO PPM Writes Are Bypassed | Replaced by PreySense? |
|---|---|---|
| Static/per-mode & per-game P/E EPP (`PERFEPP`/`1`) | Dynamic workload `P1..P12` EPP shifts (`25` ↔ `33`) | **Yes** (`WindowsProcessorPolicy`) |
| Static/per-mode P/E Max Frequency (`PROCFREQMAX`/`1`) | Dynamic `5300` / `4700` MHz `BliPPM` capping | **Yes** (if non-Balanced scheme is used; otherwise OS/BIOS default) |
| Dynamic `CPMinCoresAtom` (`32` ↔ `21`) & `SoftParkLatency` | Dynamic E-core parking floor shifts on `Balanced` AC | **No** (Windows inbox/provisioning defaults apply) |
| DTT Thermal / Power Policies (`Passive*`, `Active*`, `Critical`, `PowerBoss`, `PowerShare*`, `ITM*`), Intel APO, XTU | **None** — remain fully active as long as `ipfsvc`/`dptftcs` stay running | N/A (preserved) |

---

## 3. Selective EPO Disable Mechanisms Evaluated

1. **External `DriverData\Intel\DTT\configuration\epo.config` Override (`tools/intel_dtt_override.py --mode strip-epo-proc`):**
   - `Dptf.dll` (`ConfigurationFileManager`, `0x18020c4a0`–`0x18020c858`) loads `C:\Windows\System32\drivers\DriverData\Intel\DTT\configuration\` (`Key 3`) last-wins over DriverStore (`Key 2`), checking only the 16-byte `<HHHHII` header (`magic=0xD07F`, `flags=1` LZMA-Alone, 32-bit FNV-1a checksum seed `0`), with no cryptographic signature.
   - **Verified `EPO.dll` omission behavior:** Disassembly of `DptfPolicyEnergyPerformanceOptimizer.dll` (`readPpmSettingsFromActiveConfiguration` `0x18002f240`, `createInboxPpmPackage` `0x18002da20`, `setPpmPackage` `0x18003aed0`) confirms `EPO.dll` has **no** hardcoded `FrequencyCap*`/`EnergyPerfPreference*`/`PROCFREQMAX*`/`PERFEPP*` keys or GUIDs and is 100% data-driven: omitting those 4 keys from `PPMSettings` (`AC`/`DC` `P1..P12`) causes `EPO` to skip writing them completely without injecting fallback defaults.
   - `GearSettings` (`0x1800e9420`/`0x1800e4ea0`), `EnduranceGaming` (`0x1800c9220`), and `Collaboration` (`0x1800c2070`) do not write `PROCFREQMAX*` or `PERFEPP*` independently (and Segment 9 `0xC066` `Configuration.Gears` contains none of those 4 keys).
   - **Keep `WindowsOsSettings.Settings` intact by default:** Do not use `--strip-os-map` unless all segments/gears are also stripped, because `EPO.dll` throws `std::out_of_range` / `invalid map<K, T> key` (`0x180047710` / `0x1800e7de2`) and aborts PPM initialization if any remaining `PPMSettings`/`Gears` entry references a key missing from `WindowsOsSettings`.
   - `strip-epo-proc` removes `FrequencyCapAtom`, `FrequencyCapCore`, `EnergyPerfPreferenceAtom`, and `EnergyPerfPreferenceCore` from `Configuration.PPMSettings` (`AC`/`DC` packages `P1..P12`), while preserving `CPMinCoresAtom`, `CPMaxCoresAtom`, `SoftParkLatency`, `ParkingPolicy`, `CLMT`, `SocGear`, and all unrelated platform segments.
2. **External `DriverData\Intel\DTT\configuration\dtt.config` Override (`tools/intel_dtt_override.py --mode disable-epo`):**
   - Fallback if granular `epo.config` stripping still triggers EPO defaults: removes the `EPO` policy GUID (`64BA264E-AEDE-E244-8796-95E7D0584890`) from `DefaultPolicies` in `dtt.config` while preserving `APO` (`3BD73919-B7E7-4ACB-BA23-72C39B9BC3BD`), `Passive*`, `Active*`, `Critical`, `PowerBoss`, `PowerShare*`, `ITM*`, and XTU.
   - **Service lifecycle:** `dptftcs`/`ipfsvc` do not hot-reload `.config` overrides without an explicit service restart during install/A-B validation; routine PreySense mode/game transitions must never restart Intel services.
3. **Why Non-Balanced Power-Scheme Switching Is Rejected:**
   - Do **not** switch away from the Windows **Balanced** power scheme (`381b4222-f694-41f0-9685-ff5bb260df2e`) as an EPO workaround, because Windows 11 Power Mode overlays (`Best Power Efficiency` / `Balanced` / `Best Performance`) and standard Balanced scheduling/parking rely on `Balanced`.
4. **What Windows & Hardware Already Handle Adequately:**
   - Windows Balanced power scheme + Power Mode overlays + Intel HWP/Hardware Feedback Interface already manage baseline core parking and frequency scaling without reproducing Intel's dynamic `CLMT`/`SocGear` policies.

---

## 4. Consolidated Elevated A/B Validation

When back at the laptop, run the consolidated elevated validation scripts from an Administrator PowerShell prompt:
1. [tools/Test-SelectiveEpoDisable.ps1](file:///D:/Development/PreySense/tools/Test-SelectiveEpoDisable.ps1) — A/B compares **(A) Original OEM EPO**, **(B) Modified `epo.config`** (`--mode strip-epo-proc`, or with `-StripOsMap`), and **(C) Selectively disabled EPO (`dtt.config`, `--mode disable-epo`)** on the Balanced power scheme (restarting `ipfsvc`/`dptftcs` only between phases), verifying `PROCFREQMAX`/`1` + `PERFEPP`/`1` persistence over 5s and across Windows Power Mode overlays, core parking (`CPMINCORES*`/`CPMAXCORES*`), idle/loaded CPU performance counters, and exact restoration in `finally`.
2. [tools/Test-HardwareTurboRatioLimits.ps1](file:///D:/Development\PreySense/tools/Test-HardwareTurboRatioLimits.ps1) — Probes `MSR 0x0CE`, `0x194`, `0x1AD`, `0x1AE`, `0x650`, `0x651` via `PreySenseDriver` and tests reversible downward P/E ratio capping.
