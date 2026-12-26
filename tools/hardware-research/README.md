# PreySense Probe field reference

Standalone PowerShell hardware research collector for Acer Nitro / Predator laptops. Runs independently of the PreySense desktop application using built-in Windows CIM/WMI, Registry, PnP, and Win32 APIs.

**End users:** download [PreySense-Probe.zip](https://github.com/hammadzaigham/PreySense-Diagnostics/releases/latest/download/PreySense-Probe.zip) and follow the [user guide](USER-GUIDE.md). This README is the field reference for maintainers and advanced contributors.

## Collect a report

Use **Create Report.cmd** in the latest Probe package. It runs the standard collector and opens the Reports folder. The standard run leaves fan and power modes unchanged. It includes the ACPI tables exposed by Windows except for licensing tables. Use `OutputRoot` to select a different output folder in automated runs.

## Capability Status Taxonomy

Every probe in `capabilities.json` and `SUMMARY.md` uses a five-state taxonomy so individual failures never abort report generation:

| Status | Meaning |
| --- | --- |
| `supported` | Hardware/interface is present and responded as expected. |
| `unsupported` | Hardware/interface is confirmed absent or not applicable on this model. |
| `unavailable` | Interface exists or may exist, but is currently inaccessible (e.g., driver not running, dGPU asleep, optional script absent). |
| `unverified` | The interface exists but the available evidence cannot confirm its behavior. |
| `failed` | Probe threw an unexpected error; error details are recorded in `logs/collector.log` and `capabilities.json`. |

## Output Structure (`PreySense-HardwareReport-<timestamp>/` + `.zip`)

### `SUMMARY.md`
Human-readable overview of system identity, CPU/GPU summary, capability matrix, and included files.

### `hardware.json`
| Section / Field | Source | Research Purpose |
| --- | --- | --- |
| `system.os` | `Win32_OperatingSystem` | Identify Windows version, build, and architecture for driver/OS compatibility. |
| `system.computerSystem` | `Win32_ComputerSystem` | Exact Acer model, manufacturer, family, RAM capacity. |
| `system.product` | `Win32_ComputerSystemProduct` | Product name and version (`identifyingNumber` and `uuid` redacted). |
| `system.baseBoard` | `Win32_BaseBoard` | Motherboard/platform board ID and revision (`serialNumber` redacted). |
| `system.bios` / `system.ecVersion` | `Win32_BIOS` | SMBIOS BIOS version, release date, and EC major.minor version (`serialNumber` redacted). |
| `ecDiscovery.acpiEcDevices` | `Win32_PnPEntity` (`PNP0C09`, `ITE`, `ENE`, `1025174B`) | Identify ACPI Embedded Controller node and vendor EC devices. |
| `ecDiscovery.hidEcInterfaces` | `Win32_PnPEntity` (`VID_048D`, `1025174B`, `VID_04F2`) | Identify EC HID / ENEK5130 / Chicony keyboard & backlight channels. |
| `ecDiscovery.dsdtEcMarkers` | ASCII scan of extracted `DSDT` | Detect ACPI EC/WMI/NVPCF tokens (`PNP0C09`, `WMID`, `APGE`, `NVPCF`, etc.). |
| `keyboardLighting` | Acer SMBIOS type 172, `AcerGamingFunction`, `Win32_PnPEntity` (`HID\*`) | Report firmware RGB declarations, keyboard zone count, WMI lighting method signatures, read-only lightbar counts and separate HID candidates. |

### Lighting evidence

`hardware.json` keeps HID candidates and enumeration status under `keyboardLighting.hidDevices` and `hidStatus`. Zero HID matches does not rule out Acer WMI lighting. The `wmi` section reports the OEM SMBIOS revision and declarations, matched method parameters, any read errors, and the firmware status and per-side LED counts from `GetGamingLED(0x10)` on eligible firmware. The raw SMBIOS table is not exported. Lightbar counts can be available even when a required setter signature is missing. `lightbarInterfaceDetected` distinguishes those cases.

`capabilities.json` and `SUMMARY.md` report the Acer WMI keyboard interface and HID candidate count separately. A supported WMI keyboard result means the firmware declaration, method signatures, and an Acer WMI instance were found. A HID candidate alone leaves keyboard control unverified. Standard collection never sends a lighting write, and `controlVerified` stays false.
| `battery` | `Win32_Battery`, `root\wmi:Battery*`, `root\wmi:BatteryControl` | Design capacity, full-charge capacity, cycle count, chemistry, and Acer 80% charge-limit WMI support (`serialNumber`/`uniqueId` redacted). |
| `powerInput` | `Win32_PnPEntity` | USB-C connector manager, UCSI and ACPI adapter interfaces and hardware IDs. Negotiated voltage and current are available in in-app Hardware Diagnostics on supported models. |
| `pciDevices` | `Win32_PnPEntity` (`PCI\*`) | Full PCI vendor, device, subsystem, and revision IDs for chipset, bridges, and controllers. |

### `capabilities.json`
Normalized capability matrix using the 5-state taxonomy (`supported`, `unsupported`, `unavailable`, `unverified`, `failed`) with source attribution and concise details for each subsystem.

### `acer-wmi.json`
| Field | Source | Research Purpose |
| --- | --- | --- |
| `discoveredClasses` | `Get-CimClass -Namespace root\wmi` | Catalog all Acer/APGe/Gaming/BatteryControl WMI classes, methods, parameter types, and properties. |
| `gamingFunction.supportedModesMask` / `supportedModes` | `AcerGamingFunction.GetGamingMiscSetting(0x000A)` | Decode firmware-supported operating modes (`Balanced`, `Performance`, `Turbo`, `Quiet`, `Eco`). |
| `gamingFunction.currentMode` | `AcerGamingFunction.GetGamingMiscSetting(0x000B)` | Read active operating mode byte. |
| `gamingFunction.gpuMuxMode` | `AcerGamingFunction.GetGamingMiscSetting(0x0002)` | Read hardware GPU MUX mode (`Optimus`, `Discrete`, `Automatic/DDS`). |
| `gamingFunction.sensors` | `AcerGamingFunction.GetGamingSysInfo` (`0x0101`, `0x0201`, `0x0601`, `0x0A01`) | Read CPU/GPU temperatures and fan RPMs. |
| `gamingFunction.fanTableReadProbe` | `AcerGamingFunction.GetGamingFanTable(0x0001)` | Read-only probe of native fan table method if exposed. |
| `apgeAction` | `APGeAction.GetFunction` (`0x0007`, `0x0207`, `0x0004`) | Probe CoolBoost kind/state and USB off-line charging state. |
| `batteryControl` | `root\wmi:BatteryControl` | Verify presence of `SetBatteryHealthControl`. |

### `fans.json`
| Field | Source | Research Purpose |
| --- | --- | --- |
| `fanControlStatus` / `supportedFanModes` | `AcerGamingFunction.SetGamingFanBehavior` | Determine whether `Auto`, `Max`, and `Custom` duty control are exposed. |
| `coolBoost` | `APGeAction` (`0x0007`, `0x0207`) | Detect CoolBoost support and current state. |
| `nativeFanTable` | `AcerGamingFunction.GetGamingFanTable` / `SetGamingFanTable` | Check if firmware exposes native fan table methods. |
| `baselineSensors` | `AcerGamingFunction.GetGamingSysInfo` | Baseline idle/current RPMs and temperatures. |

### `cpu.json`
| Field | Source | Research Purpose |
| --- | --- | --- |
| `processors` | `Win32_Processor` | CPU model, core/thread counts, max clock, architecture (`ProcessorId` redacted). |
| `hostBridges` | `PCI\VEN_8086*` | Intel Host Bridge VEN/DEV IDs used to verify MCHBAR RAPL MMIO compatibility. |
| `thermalPlatformServices` | `Win32_Service` | Detect Intel DTT/IPF/ESIF or AMD thermal/tuning services. |
| `activePowerPlan` | `root\cimv2\power:Win32_PowerPlan` | Active Windows power plan name and GUID. |
| `mchbarCapability` | Derived from CPU vendor + `PreySenseDriver` | Indicate whether Intel MCHBAR PL1/PL2 tuning is supported or unverified. |
| `preySenseDriver` | `Win32_SystemDriver` + `%ProgramData%\PreySense\Drivers\PreySenseDriver.sys` | Service state, start mode, exit code, and driver binary SHA-256 if present. |

### `gpu.json`
| Field | Source | Research Purpose |
| --- | --- | --- |
| `adapters` | `Win32_VideoController` | All display adapters, PCI VEN/DEV/SUBSYS/REV, driver version, VRAM, and refresh bounds. |
| `nvpcf` | `Win32_PnPEntity` (`NVDA0820`) + `Win32_SystemDriver` (`nvpcf`) | NVIDIA Platform Controllers and Framework (Dynamic Boost) availability. |
| `nvidiaSmi` | `nvidia-smi.exe` (if installed) | GPU name, VBIOS version with hyphen-separated bytes, driver version, enforced/default/min/max power limits, and P-state. |
| `muxDds` | `AcerGamingFunction.GetGamingMiscSetting(2)` | Hardware MUX / NVIDIA DDS capability status. |

### `display.json`
| Field | Source | Research Purpose |
| --- | --- | --- |
| `monitors` | `root\wmi:WmiMonitorID`, `WmiMonitorBasicDisplayParams`, `WmiMonitorConnectionParams` | Panel manufacturer, product code, friendly name, physical size, and connector type (`serialNumberId` redacted). |
| `displayModes` | `user32.dll!EnumDisplaySettings` | Enumerated resolutions and supported refresh rates (e.g., `2560x1600@240Hz`). |

### `acpi/`
Raw ACPI binary tables exported from `HKLM\HARDWARE\ACPI` (`DSDT`, `SSDT`, `FADT`, `MCFG`, etc.) plus `acpi-index.json` with SDT header metadata. Sensitive licensing tables (`MSDM`, `SLIC`) are **always excluded**.

### `firmware/`
If `tools/hardware-research/Extract-FirmwareInfo.ps1` is present, `Collect-HardwareReport.ps1` invokes it automatically (passing `-OutputDir` / `-OutDir` / `-OutputPath` if supported) and records `firmware-status.json`. If absent, it records `unavailable` without failing.

### `logs/collector.log`
Timestamped execution log with all redactions applied.

## Privacy & Safety Guarantees
- **Redacted automatically**: Serial numbers, system/machine UUIDs, Windows usernames and `C:\Users\<name>` paths (`C:\Users\<REDACTED>`), UNC hostnames, MAC addresses, IPv4 addresses, monitor serials, and battery unique IDs.
- **Never collected**: Windows product keys (`MSDM`/`SLIC` ACPI tables, `SoftwareLicensingService`), SPI flash dumps, arbitrary physical memory, TPM secrets, credentials, or NVRAM variables.
- **No network activity**: Never uploads or transmits any collected data.
## Official firmware acquisition

Use `Collect-HardwareReport.ps1 -AcquireOfficialFirmware` to include vendor firmware packages in a hardware report. Add `-IncludeComparisonFirmware` for one cataloged comparison version. The collector uses the detected model and BIOS version. For a different model, run the extractor without probing that machine.

```powershell
.\Extract-FirmwareInfo.ps1 -AcquireOfficialFirmware -IncludeComparisonFirmware -AcerModel PHN16-71 -AcerBiosVersion V1.20 -OutputDir .\firmware-research
```

The acquisition catalog records verified Acer download IDs and the PHN16-71 V1.20 Microsoft Update Catalog entry. Unlisted versions fall back to vendor support lookup. It keeps the original ZIP or CAB and recognized components. The scanner reads source files in bounded chunks. Standard 7-Zip SFX extraction uses Python and `tar.exe` to read firmware members as data. Protected or unknown wrappers remain preserved as source files. A verified Insyde EC record can supply a complete **container component**. Legacy marker windows are labeled partial or unverified. A complete component does not establish that the same bytes are installed on a specific machine.

The report analyzer compares coherent PHN16-71 EC 1.05 snapshots from multiple archives against supplied EC payloads. JSON output records the stride, stage count, FANM value, exact-match offset and EC payload hash. A byte match does not enable runtime fan control.

NVIDIA reports query the enforced limit separately when the driver supports that field. ACPI output includes exported binaries and the parsed table-header index. Full AML disassembly is outside the collector.

## Follow-up checks for maintainers

### PHN16-71 fan mode follow-up

If a maintainer already has your report and only needs the mode-to-table mapping, attach the requested report ZIP with the `liveEcXram` object in `fans.json`. On AC power, leave fan control in OEM Auto and select an available performance mode using the normal Acer controls. Wait for the mode change to settle, then create a standard report. Keep the mode unchanged during collection. Repeat for the requested modes and restore your original mode afterward.

Label each ZIP with the selected mode, BIOS and EC versions, and AC or battery state. A usable excerpt has `tableCoherent: true`, a nonempty `stableWmiMode`, and `raw0800Hex`. If coherence fails, repeat after the system settles. These captures establish table selection and do not require any custom fan table or adapter power writes.

### PHN16-71 experimental WMI fan test

Use only on a PHN16-71 with BIOS V1.20 / EC 1.05. Connect AC, leave the system idle with both fans in Auto, and exit fan-control applications. Run `pwsh -NoProfile -File .\Collect-HardwareReport.ps1 -ValidateCompassBoost`. Keep the performance mode unchanged until the run ends.

The optional test issues one 10% Custom request per fan through Acer WMI. It reports the starting mode, command responses, percentage readback, RPM and temperature samples, and verified Auto restoration in `fans.json` under `compassBoostValidation`. If Auto restoration fails, use the OEM utility to restore Auto and confirm the starting performance mode before loading the system.

### PHN16-71 adapter power follow-up

If a maintainer asks for adapter evidence, export Diagnostics from the PreySense desktop app and attach a text file containing only the relevant rows under **Battery & AC Adapter**. Include **Active Power Inlet**, **USB-C Negotiated Contract**, **EC ACTP Class / Fw Barrel Label**, and **Charger InputCurrent staging**. Keep unavailable entries as shown. Label each sample with the BIOS and EC versions, the connector in use, and the adapter's rated wattage. Sample the normal barrel adapter and USB-C separately if both connections are already supported on your machine. Leave power presets at their existing settings.

The raw ACTP code is in parentheses in the ACTP row. The adjacent firmware label and charger staging value do not measure adapter watts. If you already have an input-power measurement, label its source and include it separately.

## EC research when normal extraction fails

For an EC investigation, leave the existing PreySenseDriver service running, select OEM Auto fans, and avoid changing performance modes during collection. Close other hardware tools accessing the same EC ports. The Probe does not start a stopped driver or unlock an unknown controller.

The `-IncludeUnrecognizedFirmware` option includes a copy of a bounded existing Insyde .fd/.cap update file when no EC payload was recognized, together with its SHA-256. It is not an SPI dump or NVRAM extraction. Review the ZIP before sharing; the copied binary is not text-redacted.

The collector reports raw ITE chip-ID observations (including failures), active XRAM fan table bytes where the existing EC2I interface is available, and independent read-only ERAM power bytes / ERM4 profile-window captures for the DSDT-confirmed Discovery_RTX and FPACE_PTB boards. Stable mode and matching double-read evidence are recorded separately. An unsuccessful ITE probe does not prove there is no EC. A successful XRAM capture is live data, not the entire EC program image.

For multiple modes, collect one report per manually selected mode. Do not run fan-control writes or firmware updates during collection.
