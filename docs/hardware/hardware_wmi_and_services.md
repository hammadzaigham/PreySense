# Acer WMI and background services

Modes, fans, sensors, battery settings, USB charging, and screen overdrive use Windows WMI (`root\WMI`). Supported EC lighting uses the same interface when firmware supports it.

PreySense does not use `AcerService` TCP. Extra lighting controllers can talk to Acer Lighting Service over a local pipe only if that service is already running. Built-in HID/USB and EC lighting work without it, and PreySense never starts or re-enables Acer's services. See [lighting devices](lighting_devices.md).

---

## Classes

| Class | ACPI | Used for |
| :--- | :--- | :--- |
| `AcerGamingFunction` | `\_SB.WMID` / `WMBH` | Mode, fans, sensors, overdrive, BIOS GPU mux (reboot), boot sound |
| `BatteryControl` | `\_SB.AMW0` | 80% charge limit |
| `APGeAction` | `WMAA` | USB power-off charging, some LED timeout |

Namespace is always `root\WMI`.

---

## Power mode

Acer `AcerHardwareService` / `AcerSysHardwareService` use the same WMI getters and setters on every model (`kSvcCmdGetOperationMode` / `kSvcCmdSetOperationMode`). There is no alternate `GetCurrentPowerMode` path: both call `GetGamingMiscSetting` / `SetGamingMiscSetting` with index `0x0B`. `GetGamingProfile` is a different configuration API and does not report the live operating mode.

```text
SetGamingMiscSetting( 0x0B | (mode << 8) )
GetGamingMiscSetting( 0x0B )  →  status in bits 0..7, mode in bits 8..15
```

| Mode | Byte |
| :--- | :---: |
| Quiet | `0x00` |
| Balanced | `0x01` |
| Performance | `0x04` |
| Turbo | `0x05` |
| Eco | `0x06` |

Some firmware accepts mode writes but refuses reads. GPU profile application tolerates a missing readback so wattage and ERM4 settings can still apply.

During startup and resume, PreySense retries mode discovery once after 250 ms if it cannot confirm a supported mode. If WMI still returns an unknown or unsupported identifier, PreySense requests Balanced through `SetGamingMiscSetting(0x010B)`. This requires a known, stable power source and explicit Balanced support in the firmware mask (`0x0A`). PreySense verifies the settled `0x0B` readback before continuing the normal saved-session or game policy. A failed read, missing support, failed write or unconfirmed result leaves the mode unknown and logs a warning. Runtime polling never requests this recovery.

The same WMI checks apply across the [compatibility inventory](compatibility-inventory.json), including Quanta, Compal, ENE and unclassified systems. A fallback list of modes cannot authorize recovery. Existing EC protocols and CPU power-limit management are unchanged. Physical evidence below covers one PHN16S-71.

In PredatorSense 5.2.109, `AcerHardwareService.exe` (`FUN_14000d650`) returns the WMI result and `AcerAgentService.exe` (`FUN_140019dc0` / `FUN_14003c210`) extracts the mode byte. The inspected path showed no special handling for `0x02`, EC lookup or mux-specific recovery. The UI defaults to Balanced and can send the current profile mode during initialization.

The initial PHN16S-71 reading of `0x02` was outside the supported mask `0x73`. Its loaded fan table matched Balanced. Explicit Balanced selection returned `0x01` and MMIO PL2 settled at 140 W. This observation does not establish a universal meaning for `0x02` or identify what caused the initial state. The original capture script truncated the high bytes of ERAM words, so its 26/0 W readings are invalid. The corrected Balanced sample showed EC Requested 90/160 W. The initial EC words were not preserved.

The following readings were captured on a PHN16S-71 with ZBJ-KQ EC 1.08, variant 0 (`0x054E=0x30`), AC power and dGPU-only mode.

| Mode | WMI `0x0B` | `FANM` (`0x0554`) | `LOADED_SLOT` (`0x016F`) | Active Table (`0x0800..`) | `MSR 0x610` PL1/PL2 | `MCHBAR` MMIO PL1/PL2 |
| :--- | :---: | :---: | :---: | :--- | :---: | :---: |
| Initial (before set) | `0x02` | `0x02` | `0x02` | `Balanced:v0` | `85 / 140 W` | `65 / 160 W` |
| Eco | `0x06` | `0x04` | `0x04` | `Quiet:v0, Eco:v0` | `85 / 140 W` | `45 / 50 W` |
| Quiet | `0x00` | `0x03` | `0x03` | `Quiet:v0, Eco:v0` | `85 / 140 W` | `55 / 140 W` |
| Balanced | `0x01` | `0x02` | `0x02` | `Balanced:v0` | `85 / 140 W` | `65 / 140 W` |
| Performance | `0x04` | `0x01` | `0x01` | `Performance:v0` | `85 / 140 W` | `75 / 140 W` |
| Turbo | `0x05` | `0x00` | `0x00` | `Turbo:v0` | `85 / 140 W` | `85 / 140 W` |

After a successful set, PreySense applies a Windows overlay scheme:

| Modes | GUID |
| :--- | :--- |
| Quiet, Eco | `961cc777-2547-4f9d-8174-7d86181b8a7a` (Efficiency) |
| Balanced | all-zero (no overlay) |
| Performance, Turbo | `ded574b5-45a0-4f42-8737-46345c09c238` (Performance) |

---

## Fans

Legacy WMI fan controls (`SetGamingFanBehavior` / `SetGamingFanSpeed`) are retained only for OEM Auto/Max mode transitions and diagnostics; WMI fan-percentage headroom is not a primary custom fan-curve fallback.

`SetGamingFanBehavior`:

| UI | Payload |
| :--- | :--- |
| Auto | `0x410009` |
| Max | `0x820009` |
| Custom | `0xC30009` |

Custom cooling request: `SetGamingFanSpeed` with

```text
gmInput = ((percent * 25600 / 100) & 0xFF00) + fanId
```

`fanId` 1 = CPU, 4 = GPU. The percentage is a firmware request, not raw PWM or a linear percentage of maximum RPM. The verified PHN16S-71 EC 1.08 image adds a fraction of remaining RPM headroom above its current factory target; this is not established for every Acer model. A 0% request does not guarantee stopped fans.

The editor separates last sent requests from measured RPM and software-controller status. Neither cached commands nor firmware behavior readback establish actual EC ownership or enforcement. Identical requests are not rewritten on a timer; behavior is sent only when the cached control mode changes. There is no automatic reclaim loop. See [fan behavior and the offline factory reference](fan_control.md).

---

## Sensors (`GetGamingSysInfo`)

| Id | Reading |
| :---: | :--- |
| `0x01` | CPU °C |
| `0x02` | CPU fan RPM |
| `0x0A` | GPU °C |
| `0x06` | GPU fan RPM |

---

## Battery charge limit and calibration

`BatteryControl.SetBatteryLimit`: status **1** = 80% cap (`Optimized`), **0** = 100% (`Full`). Preference stored as `Battery.ChargeLimitEnabled` in `preysense.json`.

`BatteryCalibrationService` / `WmiController.ReadBatteryHealthControlStatus` / `WmiController.SetBatteryCalibration`:
- **Query (`root\WMI:BatteryControl.GetBatteryHealthControlStatus`):** passes `uBatteryNo = 1`, `uFunctionQuery = 1` (with `uFunctionMask` fallback for legacy MOFs), `uReserved = [0, 0]`. Returns `uReturn` (`[0, 0]` / `0` = success), `uFunctionList` bitmask (`bit 0` = 80% Optimized charge limit, `bit 1` = Battery Calibration, `bit 2` = Boundary Charging), and `uFunctionStatus` bytes (`[0]`: `0` = Full 100%, `1` = Optimized 80%, `2` = legacy Calibration; `[1]`: `1` = Battery Calibration active).
- **Write (`root\WMI:BatteryControl.SetBatteryHealthControl`):** verified from official Acer PredatorSense 5.2.109 (`AcerCCAgent.exe`):
  - Charge limit (`uFunctionMask = 1`): `uFunctionStatus = 0` (Full) or `1` (Optimized), `uReservedIn = [0, 0, 0, 0, 0]`.
  - Battery calibration (`uFunctionMask = 2`): `uFunctionStatus = 1` (Start) or `0` (Cancel/Abort), `uReservedIn = [0, 0, 0, 0, 0]`, `uReturn == 0` accepted.
- **Lifecycle & Safety:** Calibration requires `(uFunctionList & 0x02) != 0` and AC power connected, is serialized with `BatteryControl` via `BatteryCalibrationService.ExecuteSerialized`, does not mutate saved `Battery.ChargeLimitEnabled` in `preysense.json`, and relies on firmware/EC execution (no forced software discharge or fabricated percentage progress). Firmware without `uFunctionList` bit 1 keeps calibration gated.

---

## GPU mux

Optimus / Automatic / Advanced Optimus use NVIDIA DDS only. Acer `SetGamingMiscSetting(((mode + 1) << 8) | 0x02)` stages the BIOS mux for **dGPU Only** and does not switch the live panel. See [GPU switching](gpu_switching_and_dds.md).

---

## Mode key

Chassis Mode/Turbo is not a WMI *set*. PreySense listens on:

1. `APGeEvent` / `AcerGenericEvent` (category `0x07`)
2. HID `ACPI\1025174B` / `HID\1025174B` report `04 85 FF` (non-keyboard collections)
3. Low-level keyboard hook scan `0x85` (and related chassis scans)

---

## OEM services

PreySense does not need Acer/PredatorSense OEM services (`AASSvc`, `ASMSvc`, `AcerHardwareService`, `AcerSysHardwareService`, `AcerLightingService`, `AcerServiceSvc`, `AcerCentralService`, `PredatorSenseService`, `AICO_svc`, `AICO2_svc`, etc.).

To stop and disable them (and kill leftover OEM background processes so they do not respawn), run [`docs/scripts/Disable Acer Services.ps1`](../scripts/Disable%20Acer%20Services.ps1) as Administrator. To restore and start them later, run [`docs/scripts/Enable Acer Services.ps1`](../scripts/Enable%20Acer%20Services.ps1) as Administrator.

PredatorSense itself, if left running, will fight over mode and fans. Turn it off.

---
## Community compatibility matrix

Working features below are scoped to the recorded device and source. Community reports describe behavior on the reporter's hardware. Archived diagnostics confirm probe results only. Repository hardware verification is recorded separately.

| Model and firmware | CPU / GPU | Working or partial support | Unavailable or unverified | Source and next evidence |
| --- | --- | --- | --- | --- |
| PHN16S-71, EC 1.08 ZBJ-KQ | RTX 5070 Ti test unit. Other SKUs vary. | Native Firmware/Software Custom with independent absolute RPM, below-factory and zero-RPM, Advanced Stage Editor, exact factory restoration, and ACTP presets selectable on battery, USB-C or barrel with register readback. Packaged elevated validation on this unit passed for v3.3.5. | Sustained adapter electrical enforcement and some peak-RPM stabilization cases remain outside the validated path. | [Engineering references](../engineering-references.md) |
| PHN16S-71 RTX 5060, firmware unrecorded for lighting report | CPU unrecorded / RTX 5060 | Reporter confirms GPU power limit, keyboard timeout and brightness behavior. | Turbo Key and Cover Logo synchronization after reboot is fixed in the startup path and covered by fixture tests. Physical reboot and resume confirmation is pending. | Community report from bowanmystic. Verify with PredatorSense installed and PreySense launched by Windows. |
| PHN16-71, BIOS V1.20 / ZGRJ EC 1.05, RPL Compass_RTX | i5-13500HX / RTX 4060 | Reporter and archives show Acer performance and fan modes, discrete MUX readback, display enumeration and charge-limit interface. NVIDIA remains visible after a virtual adapter. Earlier physical validation confirmed native Firmware Custom RPM tracking (~3782 at 3800, ~2420 at 2400), proportional tach response to native table writes, factory restoration, and performance-mode transitions. v3.3.5 ships that Firmware/Software Custom path plus ACTP presets (230/330 W) with fixture coverage. | Zero-RPM stop/restart and ACTP apply/restore remain physically unverified on this SKU. Independent zone lighting and GPU limit writes also remain unverified. CoolBoost probe indicates unsupported. | [#91](https://github.com/hammadzaigham/PreySense/issues/91#issuecomment-7394425141). Compare direct EC and WMI RPM with OEM software in different states, and check individual WMI lighting zones. |
| PHN16-71, BIOS V1.20 / ZGRJ EC 1.05, RPL Compass_RTX | i9-13900HX / RTX 4060 | Reporter confirms performance, CPU, fan and lighting tuning, GPU mode switching, display, charging and game tuning. Reported peaks are 6,379 CPU and 6,196 GPU RPM. v3.3.5 ships the same native fan and ACTP paths as the i5 SKU; the i5 physical Firmware Custom RPM/restoration evidence above applies to the shared ZGRJ layout. | Zero-RPM stop/restart, ACTP apply/restore and GPU power-limit writes remain physically unverified on this SKU. CoolBoost probe indicates unsupported. | [#93](https://github.com/hammadzaigham/PreySense/issues/93). Check matching factory curves on the i9 cooling variant and verify power-control readback. |
| PHN16-72 | Firmware and CPU/GPU unrecorded | Acer gaming controls reported on Linux. | Current PreySense tuning coverage unverified. | [ASense report](https://www.reddit.com/r/linuxapps/comments/1v0h8r2/asense_v020_native_linux_control_center_for_acer/). Need a current Windows probe. |
| PH16-71 / PH16-72 | Firmware and CPU/GPU unrecorded | Third-party fan and lighting implementations exist. | PreySense feature-by-feature verification pending. | [predator-sense](https://github.com/cleyton1986/predator-sense#compatibility). Need model-specific Windows reports and lighting controller IDs. |
| PT14-52T | Firmware and CPU/GPU unrecorded | Community reports identify power calibration and lighting as areas of interest. | Current PreySense behavior unverified. | Need a current Windows probe and OEM calibration/readback baseline. |
| PH315-52 / PH315-53 | Firmware and CPU/GPU unrecorded | Third-party legacy Acer fan and RGB support is model-dependent. | PreySense legacy support unverified. | [predator-sense](https://github.com/cleyton1986/predator-sense#compatibility). Need per-model WMI method and keyboard inventories. |
| PH315-54 | Firmware and CPU/GPU unrecorded | Reporter runs PreySense 3.3.2. | Tray placement defect reported. Hardware feature coverage unverified. | [#92](https://github.com/hammadzaigham/PreySense/issues/92). Verify fixed tray placement and tooltip in a maintainer build. |
| PH317 series | Firmware and CPU/GPU unrecorded | Third-party support exists for individual models, including PH317-53. | PreySense support and cross-model compatibility unverified. | [predator-sense](https://github.com/cleyton1986/predator-sense#compatibility). Need the full model suffix and firmware for each report. |
| ANV16-41 / ANV15-41 and Intel Nitro variants | AMD on the listed -41 models. Other SKUs vary. | Third-party ACTP reports cover ANV16-41. | PreySense adapter presets, AMD tuning and MUX switching require per-SKU evidence. | [Adapter-limit investigation](acer-adapter-limit-and-quick-settings-investigation.md). Need native WMI capability and readback on each model. |

### PH16-73 archive analysis

The two diagnostic archives and accompanying report for BIOS V1.53 / EC 1.05 show an ITE 0x5570 and a coherent Turbo table with 11 indexed 11-byte records followed by 11 zero bytes. This differs from both the 12-record PHN16S-71 and the 10-byte-record PHN16-71. Terminal targets are 6,000 CPU / 6,100 GPU RPM. The separate OEM Max run recorded peaks of 5,940 / 6,091 RPM and reported Auto restoration. A single mode capture and a peak sample cannot establish the terminal record's role or a writable layout.

The boot policy word at `0x012E` reports a 330 W label. The DSDT maps live ACTP separately at `0xFE80056D`, initialized to `0x09` at EC image offset `0xAA51`. ZPC dispatch at `0x17825` maps the following explicit nominal policy labels.

| ACTP code | 00 | 01 | 02 | 04 | 05 | 06 | 07 | 08 | 09 | 0A | 0B |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Nominal W | 65 | 90 | 135 | 45 | 280 | 100 | 180 | 230 | 330 | 140 | 400 |

The dispatch defaults to the 65 W branch, including for code `0x03`. Charger lookup at `0x175CA` indexes big-endian words at image offset `0x10130`. The 180/230/330 W nominal candidates correspond to raw staging values 4480/5632/8064. Code `0x0A` shares code `0x09`'s staging value. The reported factory capture matches 8064 at XRAM `0x05DE`. These are firmware staging units. v3.3.5 exposes the 180/230/330 W presets in production with register readback and barrel-conditional charger staging checks. Physical ACTP apply/restore on PH16-73 remains unverified. The experimental qualification command below still performs one bounded, journaled write/readback/restore transaction without changing the saved preset.

On the verified PH16-73 (Emira_ARX, BIOS V1.53, ZPC EC 1.05, ITE 0x5570), exit PreySense and other Acer controllers, connect the OEM 330 W barrel adapter. Run from a writable directory containing the ordinary portable executable.

```powershell
.\PreySense.exe --validate-zpc-actp-write --confirm-experimental-write 180
```

The command requires matching EC barrel-inlet indicators, factory code `0x09`, raw staging value 8064, and boot policy 330 W. It accepts only the lower nominal 180 W and 230 W presets. Keep the same OEM 330 W barrel adapter connected throughout application and restoration. The firmware policy is corroborating context and the application cannot read the physical adapter's rated wattage or identity. If the adapter changes, the prior baseline cannot qualify restoration. The command checks the requested register and raw staging value, then verifies both at the factory baseline. Review the `zpc-actp-validation-*.json` output next to the executable. If `zpc-actp.recovery.json` remains, restore the required barrel conditions and run the recovery command in the same directory.

```powershell
.\PreySense.exe --recover-zpc-actp-write --confirm-experimental-write
```

The validation command restores the original code before exiting. To explicitly leave a verified lower setting active on the same OEM 330 W barrel adapter, use the separate downshift command.

```powershell
.\PreySense.exe --apply-zpc-actp-downshift --confirm-experimental-write 230
```

The downshift command retains the recovery journal after success. An unverified write attempts immediate restoration. Recover with the command above while using the same OEM adapter. Firmware may reset the setting during hardware transitions. PreySense does not save or automatically reapply the downshift.

These commands write only the ACTP byte. Charger staging is observed read-only. The command results are independent of electrical draw, steady-state wall power, or platform power-limit verification.

The official Insyde 1.0.53.0 capsule was extracted from Microsoft Update Catalog without running the protected Acer installer. The capsule SHA-256 is 7a563b8a69821cd8bf239fc31a4fd69e7ffbd09723158929d256827b626c56cd. It contains ten contiguous 121-byte fan tables starting at capsule offset 0x1F7F78. Slots 0 and 5 exactly match the live Turbo record bytes. All ten tables have terminal targets of 6,000 / 6,100 RPM. This suggests a common ceiling while the Max execution path remains unverified. EC Probe decodes this layout for the matching model, firmware, and chip and reports terminal targets separately from measured Max. [Official capsule](https://www.catalog.update.microsoft.com/ScopedViewInline.aspx?updateid=102c79cd-533c-4ff1-bf5b-0d1b82e32302)

The RGB failure is a real feature request rejection. ENEK5130 collections 1–3 advertise FF59:0001 and collection 4 advertises FF5A:0001. The 1025174B backlight and mode-key collections are separate. The archive lacks feature report lengths and IDs, so first-match ENE selection is an unresolved candidate rather than a confirmed fix. [PH16-73 diagnostics](https://github.com/hammadzaigham/PreySense/issues/94)

The ZPC table loader at EC image offset 0x10F7C selects a slot using FANM and adds five for ESID bit 0 before copying a 121-byte table to XRAM. The CPU Custom branch at 0x113B1–0x11403 uses the stage-10 CPU RPM word at XRAM 0x0874 as its percentage-boost ceiling. The GPU branch at 0x2127F uses the corresponding stage-10 word at 0x0876. Both paths interpolate between the active normal target and terminal ceiling. The terminal record therefore requires protection even though the OEM Max route remains unverified.

The CPU lookup at image offset `0x114F5` indexes the table with XRAM `0x0555`. The GPU lookup at `0x21395` uses `0x054F`. XRAM `0x0556` holds a temperature proxy. The setters cap both indices at 10. All five distinct factory tables use 127 °C rise thresholds in record 9, so the setter limit alone does not establish ordinary cooling at record 10. The CPU transition path at `0x11205–0x112CB` reads separate row threshold fields and maintains rise and fall counters at `0x08B3/0x08B4`. The counter lookup at `0x11507` reads byte 1 of the active record and recognizes `0xFF` as bypass. The filter lookup at `0x11598` reads byte 10, and the branch at `0x111BC` selects filtered sampling when the flag is 1. Separate indices allow different CPU and GPU tables of thresholds and targets, while the transition logic can still consider both sensors.

The Custom branches select per-fan boost with `0x0564` bits 4 and 5 and read CPU/GPU percentages from `0x0549` and `0x054A`. Both PWM output helpers have a full-duty override on `0x0563` bit 4, writing `0xFF` to `0x1808` for CPU or `0x1807` for GPU. Those static paths establish target selection and a full-output override. Direct host ownership, override entry and release during an edited curve, and zero-RPM restart still lack live verification.

Every decoded ZPC factory table has 0/0 RPM in record 0. The CPU and GPU regulator dispatchers at `0x11421–0x11458` and `0x212DE–0x21313` distinguish a zero target. With a nonzero tachometer reading, the zero branch requests zero duty through the same PWM helpers, subject to their full-duty override. The normal feedback paths adjust duty against a ±100 RPM band. The zero-tachometer branches at `0x1136A–0x113AF` and `0x21228–0x2126B` count consecutive evaluations with a nonzero table target and check 70 °C and 100 counts before requesting the startup duty value from `0x1841`. Separate wrapper flags can bypass the regulators at stage 0. This establishes firmware-managed stop and restart logic. A factory zero target and the feedback deadband establish neither an arbitrary editable zero capability nor a measured minimum continuous nonzero speed.

The offline compiler preserves independent CPU and GPU curve points, including descending RPM targets within the terminal ceilings. Temperature ordering and protected records still constrain the candidate. The multi-record simulator applies bounded RPM edits against a coherently identified factory snapshot. It rejects a word if neither byte order keeps the intermediate RPM between the original and requested targets. Each step verifies all 132 bytes and the mode and variant selectors. Recovery reverses a recognized partial write, accepts an exact factory reload in the original mode, and refuses an unfamiliar table or different mode or variant. The production path serializes host writes in OEM Auto against a coherent factory or app-owned snapshot. Firmware Custom can edit the normal targets, temperature thresholds, counters and filter flags. Stage 0 keeps zero in the physical row. A nonzero editable lead-in shifts that fan’s temperature and RPM fields into the normal feedback stages and requires one free normal stage. Transition counters and filter flags are shared per physical record: they move with the lead-in only when both CPU and GPU lead-ins are nonzero. CPU-only or GPU-only lead-ins leave shared fields in their original rows so the other fan stays coherent in the Advanced Stage Editor. The rise limits into Stage 10, its terminal record and padding are protected. Software Custom uses uniform per-fan RPM targets in stages 1–9 and lowers the Stage 0 rise and Stage 1 fall thresholds to zero so a positive temperature leads into the feedback path. Firmware still owns the stop/start conditions and full-PWM override. The production path verifies each byte, reverses a recognized partial update and accepts a coherent factory reload without further writes. Software target-only updates compare and verify each changed byte against the current selectors, Auto bits and the Stage 0 rise witness. Coherent whole-table and WMI checks bracket the update. Steady targets check the witness on the existing telemetry tick at four-second intervals. Simulated tests cover all ROM slots, independent targets and exact restoration. Physical stop and restart behavior at low temperature remains unverified.

### PHN16-71 archive analysis

The original i5 report failed in the collector's WMI output parser. The updated i5 and i9 reports both show `GetGamingFanTable(0x0001)` returning firmware status `0x01`. All three live captures contain 11 indexed 10-byte records and 22 zero bytes of trailing XRAM padding. The 110 record bytes match the BIOS 1.13 EC extract from #93 exactly. The i9 capture has FANM 0 and matches at EC offset `0x1017C`. The two i5 captures have FANM 2 and match at `0x10258`. Both matches occur once in the extracted bytes. The extract SHA-256 is `266dca8621ac14f85efab40c01d38165237ae10f641f19df802d1510f9812c95`.

The official Microsoft Update Catalog capsule validates the source independently. Update `bc00383f-1ef0-4976-9ec2-ab59070d1944` declares UEFI resource `41434552-648C-4365-BAFD-EB869F00170F`. The capsule contains board marker ZGRJ and EC version 1.05 dated 2023-04-25. Its 159,744-byte research window at `0x1E77B0` is byte-for-byte identical to the BIOS 1.13 extract, including both live tables. The official Acer V1.20 ZIP itself contains only instructions. The complete update capsule is preserved locally. The standalone EC window has no verified outer length marker. [Microsoft Update Catalog entry](https://www.catalog.update.microsoft.com/ScopedViewInline.aspx?updateid=bc00383f-1ef0-4976-9ec2-ab59070d1944) · [Acer PHN16-71 support](https://www.acer.com/us-en/support/product-support/PHN16-71/NH.QLVEF.00G/details)

The loader at EC image offset `0x103B4` reads FANM at XRAM `0x0554`, masks the low nibble and clamps it to 4. It selects one of five adjacent 110-byte tables starting at image offset `0x1017C`. Tables 1 and 4 are byte-identical. Archive pairs are FANM 0 with WMI `0x01` and FANM 2 with WMI `0x04`. New stable WMI captures from #91 match Balanced to slot 0, Performance to slot 2, and Turbo to slot 3. Quiet and Eco both match the identical contents of slots 1 and 4. Their exact selector values cannot be distinguished by these bytes. All five 132-byte fixtures contain the 110 record bytes followed by 22 zero bytes. [Five-mode capture](https://github.com/hammadzaigham/PreySense/issues/91#issuecomment-7361234875)

| Performance mode | Highest CPU target field | Highest GPU target field |
| --- | ---: | ---: |
| Eco | 2,550 RPM | 2,550 RPM |
| Quiet | 2,550 RPM | 2,550 RPM |
| Balanced | 3,350 RPM | 3,400 RPM |
| Performance | 4,450 RPM | 4,500 RPM |
| Turbo | 6,050 RPM | 6,100 RPM |

The collector measured stabilized 6,417 CPU / 6,023 GPU RPM, with peaks of 6,436 / 6,039, after both fan controllers were closed. The reporter observed missing dashboard RPM with PredatorSense installed and normal readout after uninstalling it. The installation correlation does not isolate a process, service, driver, or firmware owner. Compare paired direct EC and encoded WMI reads at steady Auto RPM with OEM software absent, installed but idle, and active. Record service state and each provider's response independently. No service changes are needed in PreySense.

Native writes still need evidence for the live destination and write protocol, ownership and mode-change behavior, emergency/Max behavior, and exact factory restoration verified by readback on this firmware. See the [comparison of Max and terminal-stage evidence](fan-maximum-evidence.md).

The normal dual-temperature path at `0x105C2–0x10685` uses bytes 2–5 as CPU rise, CPU fall, GPU rise and GPU fall thresholds. At or above either rise threshold qualifies for advance. At or below both fall thresholds qualifies for retreat. Byte 1 controls debounce in evaluation counts, with `0xFF` bypassing that wait. The normal comparator treats 127 as a literal threshold. CPU and GPU use separate runtime stage indexes, each capped at 10. The big-endian words at bytes 6 and 8 are RPM targets, corroborated by comparisons to the CPUF and GPUF tachometer fields. Exact loop timing and alternate paths still limit simulator parity. The BIOS container declares its enclosing image size, and the research EC window ends inside padding, leaving the standalone EC length unverified.

### Official firmware library

The local library records downloaded packages, original updater containers, extracted members, and SHA-256 provenance for ten models. Standard Insyde metadata yielded complete EC **container components** for PHN16-72 V1.20 and ANV16-41 V1.16 (163,840 bytes each), PH315-53 V2.04 and PH315-54 V1.15 (two 131,072-byte components each). PH315-52 V1.12 yielded a legacy marker window with unverified boundaries. The PH16-71 V1.16, PH16-72 V1.11, PT14-52T V1.31 and ANV15-51 V1.53 updater wrappers were preserved for further offline analysis. These extractions supply evidence for future profile work. Per-model installed EC revisions and control support require their own verification.

### PHN16-71 lighting and power evidence

Both available PHN16-71 DSDTs define 16-bit CPUF and GPUF fields at ERAM offsets `0x5C` and `0x6A`. These match the offsets used by the existing signature-qualified Predator tachometer reader, and the ZGRJ cooling loop compares their big-endian values against the factory RPM targets. The archives lack paired live tachometer readings, so runtime read availability and agreement with corrected WMI readings still need confirmation. The firmware evidence establishes the tachometer fields independently of writable absolute RPM control.

Both available DSDTs define an 8-bit ACTP field at ERAM offset `0x6D` (`0xFE70856D`). ZGRJ initialization at image offset `0x9DB5` sets ACTP to `0x08`. The boot-policy routine at `0x175BC` handles two values for the big-endian word at XRAM `0x012E`, `0x08` for 230 W and `0x09` for 330 W. The ACTP charger path at `0x17560` indexes the big-endian table at image offset `0x10168` and stages the result at XRAM `0x05DE` in little-endian order. The `0x08` entry is 5760 raw, distinct from the ZBJ-KQ and ZPC value of 5632, and the `0x09` entry is 8064 raw. The firmware gates that lookup separately from its alternate input path. The read-only profile identifies these static labels independently of the live raw code. Stable diagnostics keep that byte separate from reported boot policy and charger staging. Production applies the 230 W and 330 W presets on qualified ZGRJ EC 1.05 hardware and verifies charger staging only when the verified barrel inlet and charger-policy gates select that path. It verifies the register and staging after the write and attempts rollback if the original inlet and requested register value are still observable. Physical validation is pending.

The firmware change watcher at `0x20077–0x2008D` compares ACTP `0x056D` against its shadow at `0x0361`. On change it updates the shadow and dispatches to `0x175E2`, which runs the boot-policy and charger dispatch routines. The ACTP charger branch requires bit 0 at both `0x1604` and `0x0540`. Boot can initialize charger staging to `0x0800` before that branch runs. The AML exposes a byte field with no companion action. A future shared transaction can change ACTP alone and observe the firmware-owned branch, preserving the ZGRJ staging values. The captured 230 W factory configuration has no established lower reversible preset, and 330 W would exceed its baseline adapter capacity. Charger application and exact restoration still need verification independent of staging readback.

#### Inlet applicability

- ZBJ-KQ source changes and ACTP changes converge on the inlet-aware charger staging path. The ACTP watcher at `0x202D1` dispatches to `0x17859`; that path uses the active source to select and scale current before staging `0x05DE`. A separate platform staging path switches directly on ACTP, and the ACTP class feeds the minimum acceptable PD wattage at `0x01CC`. Retention across an inlet change does not exercise those effects of writing the byte while on USB-C.
- ZPC's ACTP watcher at `0x202B8` dispatches through `0x6824` to `0x178B7`. The staging routine at `0x177C5` distinguishes barrel from other inlets. Its input selector at `0x1758F–0x175E5` uses PD data for USB-C and the ACTP table for barrel. The watcher also invokes platform policy at `0x11943` and raises notifications, so the charger branch is only one part of a write's effects.
- ZGRJ gates the ACTP charger lookup inside `0x1754B`, after the watcher has already processed the boot-policy word. The separate platform staging dispatch also branches on the ACTP code.

The Predator ACTP preset can be selected on any inlet, independently of performance mode. Production verifies the register universally and checks charger staging only while a verified barrel path uses the ACTP lookup. PreySense issues no USB-C negotiation commands. Firmware may update its own platform policy in response to ACTP. Inlet changes preserve the configured preference without triggering an ACTP write. Startup and resume read the preset first and write only when the verified live byte differs from the saved preset.


Both updated archives report no matched HID lighting device. The i9 owner reports working lighting. An OpenSense community probe on a PHN16-71 V1.20 reports four zones and valid Acer WMI keyboard lighting responses with no EC HID device, consistent with PreySense's existing SMBIOS and WMI-based zone discovery. The #91 i5 owner confirmed that PredatorSense presents zones only, that an individual zone change had no visible effect, and that PreySense can set a whole-keyboard color. The existing Acer WMI path discovers a keyboard and its zone count from SMBIOS type 172 and matches WMI signatures independently of HID. Whole-keyboard color does not establish independent zone behavior. The next targeted capture should include the lighting capability and zone declaration, matching WMI methods and statuses, and the visible response to changing one zone in the OEM UI. `BatteryStaticData` failure does not invalidate the separate charge-limit WMI interface. [OpenSense PHN16-71 probe](https://github.com/archivesteak/opensense/issues/10)

Both RTX 4060s returned `[N/A]` for the collector's `power.limit` query with numeric default/minimum/maximum fields. The driver can expose limits independently. PreySense now collects the NVML enforced limit, associates NVAPI results with the NVIDIA PCI device, and treats NVPCF as a separate source. These archives contain neither the independent enforced reading nor per-query native result codes. Writable GPU limits and ACTP presets remain unverified. The Windows adapter enumeration used by GPU power already selects NVIDIA PCI IDs, so the virtual adapter's earlier position in the collector inventory supplies no evidence of a production selection bug. [NVIDIA SMI power readings](https://docs.nvidia.com/deploy/nvidia-smi/index.html)

The collector now uses the same sensor command encoding as PreySense runtime and the [upstream Acer WMI driver](https://github.com/torvalds/linux/blob/master/drivers/platform/x86/acer-wmi.c). Collector 1.1.0 and earlier used bare IDs, so their zero or missing samples cannot establish a broken firmware sensor.

### Monitoring provider audit

The shared telemetry coordinator serializes timed and explicit refreshes, limits demand-driven polls to one per second, and stops its timer when hardware telemetry and overlay demand are absent. Acer thermal telemetry prefers validated EC readings and retains the WMI fallback. GPU device power state comes from Windows-maintained CM_POWER_DATA. That reports the recorded device power state, rather than GPU load, MUX routing, or an independently measured rail. The NVIDIA diagnostic reader skips sensor calls for devices outside D0. A verified EC rail indicator with demonstrated validity across sleep and resume is still needed before replacing that gate.

The NVIDIA diagnostic path now obtains minimum and maximum constraints from the same NVML call. This reduces that specific operation from two native calls to one per bound GPU and keeps both values from the same sample. Native latency, EC contention, idle CPU use, and GPU wakeups have not been measured. Keep capability and interactive diagnostic reads separate from recurring telemetry until their freshness and cost are measured on the target machine.

CPU temperature previously evaluated the package MSR fallback before selecting the EC value. The shared sampler now short-circuits that fallback. A valid EC CPU temperature removes one package-temperature read per requested sample. A missing EC value still falls back to the package temperature.

| Metric | Current shared sampling path | Provider comparison still needed |
| --- | --- | --- |
| CPU temperature | Verified EC CTMP, then package MSR | Compare against steady-state and transient package readings. The sensors describe different points. |
| GPU temperature | NVIDIA when Windows reports D0, then valid EC GTMP | Compare delay and validity during transitions. GTMP availability alone does not establish PCI power state. |
| CPU/GPU fan RPM | One EC thermal snapshot per cycle, WMI for missing channels | Measure EC and WMI latency and verify zero RPM independently of unavailable readings. |
| CPU clocks, voltage, power and throttling | Driver-backed counters and MSRs, requested per metric | Benchmark active/effective clock reads, energy deltas and topology sampling separately. |
| CPU power limits | Driver MCHBAR and MMIO readback | Compare with MSR limits as distinct settings. Measure the cost of resolving MCHBAR separately. |
| GPU usage, clocks and power | Native NVIDIA sensor reader after passive Windows power-state check | Compare requested metric combinations and test wakeups on hybrid systems. |
| Battery power and temperature | Windows battery reader and model-qualified EC temperature | Measure tag revalidation cost and verify invalidation across resume. |
| AC line state and USB-C power | Windows `GetSystemPowerStatus` supplies AC presence. EC probe fields are used for model-specific diagnostics. | AC presence cannot identify the connector or negotiated watts. Compare EC diagnostic fields with the reported input during USB-C and barrel transitions. |
| GPU MUX and DDS | Acer WMI reads the staged firmware MUX setting. NVIDIA DDS supplies the live display path during GPU capability and mode refreshes. | Measure each provider separately. A pending BIOS setting and the live route can legitimately differ, and neither establishes whether the GPU is awake. |
| Keyboard and auxiliary lighting | Lighting discovery resolves the device, then reads brightness on request only when its backend exposes readback. Timeout ownership follows the applied setting and the software effect lifecycle. | Measure cold discovery separately from an individual read. Validate HID brightness and firmware countdown on each supported lighting implementation before changing providers. |

On the PHN16S-71, the opt-in `Hardware_MeasureWindowsGpuPowerStateReadLatency` test measured 64 read pairs through the production Windows power-state cache. Uncached reads averaged 0.1160 ms with a P95 of 0.0554 ms. Cache hits averaged 0.0002 ms with a P95 of 0.0002 ms. All pairs returned matching known states. This measures query cost in one desktop session. Measuring device wakeups requires observing a sleep transition independently.

### Tray startup and idle comparison

An elevated PHN16S-71 run on December 2, 2026 compared the published v3.3.2 executable with v3.3.3 commit `986c277`. Both started tray-only from fresh, isolated portable directories. Each run began with Windows reporting NVIDIA D3. The observer read the Windows PnP power property and process counters, without using NVIDIA APIs.

| Build | Windows state across 40 samples | CPU time across the final 25 s | Final private memory | Final working set |
| --- | --- | --- | --- | --- |
| v3.3.2 | 2 D0, 38 D3 | 46.9 ms | 92.84 MiB | 163.80 MiB |
| v3.3.3 | 2 D0, 38 D3 | 0 ms recorded | 94.57 MiB | 163.65 MiB |

The D0 observations occurred around 1.4–2.7 seconds after startup. Both builds returned to D3 and stayed there in the remaining samples. This single run establishes that a brief D0 state was observable during startup. It cannot attribute the transition to a specific startup call or establish that shorter wakes never occur. The process counter recorded no additional CPU time for v3.3.3 in the final window. The run did not measure hardware transaction counts, telemetry freshness, or lighting restoration.

Startup traces found two paths into the NVIDIA control-panel library during ordinary initialization. GPU display discovery and its background refresh called the DDS availability probe, which initializes NvCpl before reading display status. The power-cap availability getter could also call that probe. Passive discovery now checks the Windows D0 state first and retains known DDS state while asleep. The availability getter uses cached capabilities. Explicit GPU operations and first-time factory calibration retain their live discovery behavior.

An elevated follow-up compared `986c277` and `3e29ddb` with identical saved factory profiles and the existing 70 W GPU baseline. Both started in D3, using Windows PnP power data and process module enumeration. In 15 samples, the baseline reported D0 once at 1.57 s with NvCpl loaded. The candidate reported D0 at 1.53 s and 2.69 s with NvCpl absent. At 3.82 s, the candidate reported D3 and NvCpl was present. Both remained in D3 through the final sample at approximately 16 s. The guard eliminates the unconditional DDS probe while asleep, but this launch still reached D0 before NvCpl loaded. The initiating operation remains unisolated.

### EC temperature accuracy

In the PHN16S-71 probe archive, `nativeFanTable.status` describes discovery of Acer's WMI fan-table methods. The separate `liveEcXram` section records the direct EC read. On the test unit, WMI fan-table discovery returned unsupported while two EC table reads matched and WMI reported Balanced before and after capture.

With both fans initially in OEM Auto and PreySense closed, the elevated Max-fan probe measured peaks of 6,143 CPU and 6,360 GPU RPM before its 20.5-second timeout. The samples did not meet the stabilization criterion. The probe reported success returning to Auto and restoring the starting mode. A separate elevated follow-up confirmed Balanced and matched the decoded thresholds and RPM targets to the factory reference. The follow-up temporarily started the driver service and returned it to Stopped.

Two native fan writes restored the original 132 bytes exactly. The full-table test raised the active targets to 2,750 RPM, with tachometers reaching 2,722 CPU and 2,743 GPU RPM. The production software boost test read back 10% CPU and 35% GPU, measured 2,298 and 3,461 RPM respectively, and returned to Auto. Its two direct updates issued zero WMI fan-speed calls.

The barrel ACTP test applied 180 W (`0x07`) and restored the original 230 W byte (`0x08`). This verifies EC register readback on the PHN16S-71. Sustained electrical draw and the PHN16-71 preset mapping remain unverified.

The three PHN16-71 community reports each recorded 0 °C for CPU and no GPU temperature in the Acer WMI baseline fields. The live EC sections contain fan table data and lack instantaneous CTMP and GTMP readings. Factory table thresholds describe cooling decisions. These captures therefore provide no paired samples for estimating sensor error.

On December 2, 2026, the elevated `Hardware_CapturePairedEcAndNativeTemperatures` test on the PHN16S-71 captured 12 CPU pairs over 12 seconds with no controlled load. EC CTMP minus native package temperature ranged from −8 to +26 °C, with a mean absolute difference of 6.25 °C. The largest gap occurred as package temperature fell from 84 to 57 °C between samples while CTMP fell from 86 to 83 °C. The two read calls started in the same millisecond at that sample. This is consistent with different sensor locations or refresh behavior. It does not establish the cause or a steady-state correction. One valid GPU pair matched at 43 °C, which is insufficient to establish GPU accuracy.

Compare idle, stable load and cooldown samples next to distinguish steady-state differences from update lag. A separate PHN16-71 run needs verified access to its instantaneous EC sensor fields. Keep existing provider selection until those comparisons establish the size and timing of the differences.

### PHN16-71 write validation

Before testing an experimental backend, capture the selected WMI mode, FANM slot, complete live table and fan-mode state together in OEM Auto. Repeat for each named mode and verify both fan RPMs under a bounded load. For software absolute RPM, establish an independently reversible target mechanism and compare its readback with the tachometers. For native tables, first verify ownership transfer, the reload triggered by a mode change, and byte-for-byte OEM restoration on the target firmware. A matching XRAM read does not establish the write transport or its behavior on a partial update. Keep Max and emergency control available and use OEM Auto as the abort state. For ACTP, compare the raw code and actual adapter input behavior on barrel and USB-C separately before assigning wattage or enabling presets. These checks require the PHN16-71 itself.
