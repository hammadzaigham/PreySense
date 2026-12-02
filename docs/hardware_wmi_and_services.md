# Acer WMI and OEM services

Modes, fans, sensors, battery, USB charging, and overdrive use `root\WMI`. Verified EC lighting also uses Acer gaming WMI methods when firmware and method schemas confirm support.

There is no AcerService TCP client in PreySense. Additional lighting controllers can use the local named pipe of an already-running Acer Lighting Service. Native HID/USB and EC transports work independently; discovery does not start or re-enable OEM services. See [lighting devices](lighting_devices.md).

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

Some firmwares accept Set but refuse Get (or return an unknown mode byte). PreySense caches the last known Quiet/Balanced/Performance/Turbo/Eco value after a successful set or read, and GPU profile apply tolerates a missing readback so wattage / ERM4 apply is not blocked.

After a successful set, PreySense applies a Windows overlay scheme:

| Modes | GUID |
| :--- | :--- |
| Quiet, Eco | `961cc777-2547-4f9d-8174-7d86181b8a7a` (Efficiency) |
| Balanced | all-zero (no overlay) |
| Performance, Turbo | `ded574b5-45a0-4f42-8737-46345c09c238` (Performance) |

---

## Fans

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

## Battery charge limit

`BatteryControl.SetBatteryLimit`: status **1** = 80% cap, **0** = 100%. Preference stored as `Battery.ChargeLimitEnabled` in `preysense.json`.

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

To stop and disable them (and kill leftover OEM background processes so they do not respawn), run [`docs/scripts/Disable Acer Services.ps1`](scripts/Disable%20Acer%20Services.ps1) as Administrator. To restore and start them later, run [`docs/scripts/Enable Acer Services.ps1`](scripts/Enable%20Acer%20Services.ps1) as Administrator.

PredatorSense itself, if left running, will fight over mode and fans. Turn it off.

---
## Community compatibility matrix

Working features below are scoped to the recorded device and source. Community reports describe behavior on the reporter's hardware. Archived diagnostics confirm probe results only. Repository hardware verification is recorded separately.

| Model and firmware | CPU / GPU | Working or partial support | Unavailable or unverified | Source and next evidence |
| --- | --- | --- | --- | --- |
| PHN16S-71, EC 1.08 ZBJ-KQ | SKU-specific | Repository physical validation covers this firmware's factory fan reference and model-specific controls. | Other firmware revisions require their own validation. | [Engineering references](engineering-references.md) |
| PHN16-71, BIOS V1.20 / EC 1.05, RPL Compass_RTX | i5-13500HX / RTX 4060 | Reporter and archives show Acer performance and fan modes, discrete MUX readback, display enumeration and charge-limit interface. NVIDIA remains visible after a virtual adapter. | Collector 1.0.0/1.1.0 sensor results are invalid. Factory reference, RGB control, GPU limit writes and adapter limit remain unverified. CoolBoost probe indicates unsupported. | [#91](https://github.com/hammadzaigham/PreySense/issues/91). Compare corrected RPM samples with PredatorSense and identify the keyboard controller. |
| PHN16-71, BIOS V1.20 / EC 1.05, RPL Compass_RTX | i9-13900HX / RTX 4060 | Reporter confirms performance, CPU, fan and lighting tuning, GPU mode switching, display, charging and game tuning. Reported peaks are 6,379 CPU and 6,196 GPU RPM. | Reporter could not use factory curves or GPU/adapter power limits. CoolBoost probe indicates unsupported. | [#93](https://github.com/hammadzaigham/PreySense/issues/93). Capture OEM automatic fan tables per mode and power-control capability/readback. |
| PHN16-72 | Firmware and CPU/GPU unrecorded | Acer gaming controls reported on Linux. | Current PreySense tuning coverage unverified. | [ASense report](https://www.reddit.com/r/linuxapps/comments/1v0h8r2/asense_v020_native_linux_control_center_for_acer/). Need a current Windows probe. |
| PH16-71 / PH16-72 | Firmware and CPU/GPU unrecorded | Third-party fan and lighting implementations exist. | PreySense feature-by-feature verification pending. | [predator-sense](https://github.com/cleyton1986/predator-sense#compatibility). Need model-specific Windows reports and lighting controller IDs. |
| PT14-52T | Firmware and CPU/GPU unrecorded | Community reports identify power calibration and lighting as areas of interest. | Current PreySense behavior unverified. | Need a current Windows probe and OEM calibration/readback baseline. |
| PH315-52 / PH315-53 | Firmware and CPU/GPU unrecorded | Third-party legacy Acer fan and RGB support is model-dependent. | PreySense legacy support unverified. | [predator-sense](https://github.com/cleyton1986/predator-sense#compatibility). Need per-model WMI method and keyboard inventories. |
| PH315-54 | Firmware and CPU/GPU unrecorded | Reporter runs PreySense 3.3.2. | Tray placement defect reported. Hardware feature coverage unverified. | [#92](https://github.com/hammadzaigham/PreySense/issues/92). Verify fixed tray placement and tooltip in a maintainer build. |
| PH317 series | Firmware and CPU/GPU unrecorded | Third-party support exists for individual models, including PH317-53. | PreySense support and cross-model compatibility unverified. | [predator-sense](https://github.com/cleyton1986/predator-sense#compatibility). Need the full model suffix and firmware for each report. |
| ANV16-41 / ANV15-41 and Intel Nitro variants | AMD on the listed -41 models. Other SKUs vary. | Third-party ACTP reports cover ANV16-41. | PreySense adapter presets, AMD tuning and MUX switching require per-SKU evidence. | [Adapter-limit investigation](acer-adapter-limit-and-quick-settings-investigation.md). Need native WMI capability and readback on each model. |

### PHN16-71 archive analysis

The original i5 report failed in the collector's WMI output parser. The updated i5 and i9 reports both show `GetGamingFanTable(0x0001)` returning firmware status `0x01`. Both machines returned stable EC XRAM reads with different table contents. The snapshots contain sequential stage markers ten bytes apart. The production decoder expects eleven bytes per stage and rejects both sanitized test fixtures at the second stage. Confirm the field meanings and factory provenance with automatic-mode captures before using this layout as a reference. The i9 archive was captured while PreySense was active.

Both updated archives report no matched HID lighting device. The i9 owner's working lighting confirms the collector's HID result alone cannot determine lighting support. The i5 per-key controller and i9 lighting backend still need to be identified. `BatteryStaticData` failure does not invalidate the separate charge-limit WMI interface.

Both RTX 4060s returned `[N/A]` for current GPU power limit with numeric default/minimum/maximum fields. NVPCF presence and a successful `nvidia-smi` query establish discovery. Writable GPU limits and ACTP presets still require their own capability evidence. The Windows adapter enumeration used by GPU power already selects NVIDIA PCI IDs, so the virtual adapter's earlier position in the collector inventory supplies no evidence of a production selection bug.

The collector now uses the same sensor command encoding as PreySense runtime and the [upstream Acer WMI driver](https://github.com/torvalds/linux/blob/master/drivers/platform/x86/acer-wmi.c). Collector 1.1.0 and earlier used bare IDs, so their zero or missing samples cannot establish a broken firmware sensor.
