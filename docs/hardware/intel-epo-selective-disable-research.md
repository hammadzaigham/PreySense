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

1. **`DriverData\Intel\DTT\configuration\epo.config` Override (Key 3 > Key 2):**
   - `Dptf.dll` (`ConfigurationFileManager`, `0x180100760`) loads `C:\Windows\System32\drivers\DriverData\Intel\DTT\configuration\epo.config` over the DriverStore copy, and checks only FNV-1a (no signature).
   - **Limitation:** `Dptf.dll` has no file watcher and ESIF Shell `ConfigReloadCommand` is disabled in `PRODUCTION` builds, so changes require restarting `ipfsvc`/`dptftcs` (unsuitable for dynamic Game Tuning) and elevated write access to `DriverData`.
2. **`/features/epo_customization_disabled` DataVault Key (Partial Only):**
   - Binary RE (`EPO!0x1800d3800`) shows setting this key to `1` only disables `PolicyCustomizations` (`[rsi + 0x690]`); core EPO (`DynamicEfficiency`, `PpmSet`, `SocAssist`) continues executing normally.
3. **`DriverData\Intel\DTT\configuration\dtt.config` Override (Cleanest Service-Restart Path):**
   - `Dptf.dll` (`SupportedPolicyList::update`, `0x1801d0a70`) loads policies from ACPI `IDSP` (`GET_SUPPORTED_POLICIES`), falling back to `dtt.config` `/Configuration/DefaultPolicies` only when `IDSP` is empty (`0x1801d1180`). Removing EPO (`64BA264E-AEDE-E244-8796-95E7D0584890`) from a `DriverData` `dtt.config` override prevents `DptfPolicyEnergyPerformanceOptimizer.dll` from loading when `IDSP` is empty (while preserving `APO`, `Passive*`, `Active*`, `Critical`, `PowerBoss`, `PowerShare*`, `ITM*`), but requires `ipfsvc`/`dptftcs` restart.
4. **Non-Balanced Windows Power Scheme Personality (Dynamic, Zero Service Restart):**
   - `ipf_uf.exe` (`EsifSetActionDelegatePpmParamValuesSettingWin`, `0x140122300`) **rejects** `SET_PPM_PARAM_VALUES` whenever the active scheme's personality is not `Balanced` (`"Power scheme personality is not Balanced. Unable to Set PPM param values."`), and Segment 9 (`0xC066`) defines **no** `PerformanceGameMode` (`SET_PPM_NON_BALANCED_VALUES`) entries.
   - Switching to a PreySense-managed non-Balanced scheme (e.g. cloned from `High performance` `8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c`) immediately stops EPO PPM overwrites dynamically without restarting `ipfsvc`/`dptftcs`, while preserving DTT thermal policies, Intel APO, and XTU.
   - **Trade-off:** Windows 11 Power Mode overlays (`Efficiency` / `Balanced` / `Best Performance`) only apply on `Balanced` schemes, so this should be an **optional, opt-in PreySense-managed CPU policy mode** rather than enabled globally by default before elevated qualification.

---

## 4. Consolidated Elevated Validation

When back at the laptop, run the two consolidated elevated validation scripts from an Administrator PowerShell prompt:
1. [tools/Test-SelectiveEpoDisable.ps1](file:///D:/Development/PreySense/tools/Test-SelectiveEpoDisable.ps1) — A/B tests a temporary non-Balanced scheme (`High performance` personality) with `ipfsvc`/`dptftcs` running: verifies `PROCFREQMAX`/`1` + `PERFEPP`/`1` persistence for 120s, actual loaded clocks, thermal/fan/PL1/PL2 stability, AC/DC transitions, and full restoration of the original `Balanced` scheme and overlay.
2. [tools/Test-HardwareTurboRatioLimits.ps1](file:///D:/Development/PreySense/tools/Test-HardwareTurboRatioLimits.ps1) — Probes `MSR 0x0CE`, `0x194`, `0x1AD`, `0x1AE`, `0x650`, `0x651` via `PreySenseDriver` and tests reversible downward P/E ratio capping.
