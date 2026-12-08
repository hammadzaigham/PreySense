# PreySense Probe

Standalone PowerShell toolkit for Acer Predator and Nitro laptops. Use it to collect a hardware report that helps expand PreySense support on models the maintainer does not own.

This package does **not** require the PreySense desktop app. It uses built-in Windows CIM/WMI, Registry, PnP, and Win32 APIs.

## Quick start

1. Extract this ZIP to a permanent local folder.
2. Open **Windows PowerShell** or **PowerShell 7**.
3. Approve the Administrator elevation prompt, or open PowerShell as Administrator first.
4. Run:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\Collect-HardwareReport.ps1
```

Optional switches:

```powershell
# Save under a chosen parent folder
powershell -NoProfile -ExecutionPolicy Bypass -File .\Collect-HardwareReport.ps1 -OutputRoot .\reports

# Set both fans to OEM Auto, then close PreySense and PredatorSense / NitroSense
# Temporarily measure Max fan RPMs, then return the fans to Auto
powershell -NoProfile -ExecutionPolicy Bypass -File .\Collect-HardwareReport.ps1 -MeasureFans
```

Use `-MeasureFans` only from OEM Auto. The test returns the fans to Auto because it cannot read back and restore an arbitrary starting fan profile.

## What you get

Each run creates:

- `PreySense-HardwareReport-<timestamp>/` with `SUMMARY.md`, JSON capability files, and logs
- `PreySense-HardwareReport-<timestamp>.zip` archive for manual attachment

Review the archive before sharing. Default collection includes ACPI binaries exposed by Windows (excluding MSDM and SLIC licensing tables).

The lighting section reports Acer WMI declarations and HID candidates separately. A keyboard can expose RGB zones through Acer WMI even when the probe finds no matching HID device. A supported WMI result confirms that the interface was found. To report whether a particular zone responds, note what you observed separately. The probe never changes lighting.

## Privacy

The current standalone Probe (v1.3.3) does not automatically redact reports. Hardware identifiers and raw firmware evidence are preserved. Review all files in the ZIP for serial numbers, UUIDs, Windows usernames and personal paths, MAC/IP addresses, monitor serials, battery unique IDs, and other sensitive information before sharing.

Never collected: Windows product keys, SPI flash dumps, arbitrary memory, TPM secrets, credentials, or NVRAM variables.

No network uploads — nothing leaves your PC unless you attach the report yourself.

## Submit a report

1. Review `SUMMARY.md` and the entire diagnostic ZIP for sensitive information; remove personal identifiers before posting while preserving relevant hardware and firmware evidence.
2. Open a [Hardware Support Request](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml).
3. Attach the diagnostic ZIP. You can also paste `SUMMARY.md`.

### PHN16-71 fan mode follow-up

If a maintainer already has your report and only needs the mode-to-table mapping, share just the `liveEcXram` object from `fans.json`. On AC power, leave fan control in OEM Auto and select an available performance mode using the normal Acer controls. Wait for the mode change to settle, then run the collector without `-MeasureFans`. Keep the mode unchanged during collection. Repeat for the requested modes and restore your original mode afterward.

Label each excerpt with the selected mode, BIOS and EC versions, and AC or battery state. A usable excerpt has `tableCoherent: true`, a nonempty `stableWmiMode`, and `raw0800Hex`. If coherence fails, repeat after the system settles. These captures establish table selection and do not require any custom fan table or adapter power writes.

### PHN16-71 experimental WMI fan test

Use only on a PHN16-71 with BIOS V1.20 / EC 1.05. Connect AC, leave the system idle with both fans in Auto, and exit fan-control applications. Run `pwsh -NoProfile -File .\Collect-HardwareReport.ps1 -ValidateCompassBoost`. Keep the performance mode unchanged until the run ends.

The optional test issues one 10% Custom request per fan through Acer WMI. It reports the starting mode, command responses, percentage readback, RPM and temperature samples, and verified Auto restoration in `fans.json` under `compassBoostValidation`. Run Max measurement separately. If Auto restoration fails, use the OEM utility to restore Auto and confirm the starting performance mode before loading the system.

### PHN16-71 adapter power follow-up

If a maintainer asks for adapter evidence, export Diagnostics from the PreySense desktop app and share only the relevant rows under **Battery & AC Adapter**. Include **Active Power Inlet**, **USB-C Negotiated Contract**, **EC ACTP Class / Fw Barrel Label**, and **Charger InputCurrent staging**. Keep unavailable entries as shown. Label each sample with the BIOS and EC versions, the connector in use, and the adapter's rated wattage. Sample the normal barrel adapter and USB-C separately if both connections are already supported on your machine. Leave power presets at their existing settings.

The raw ACTP code is in parentheses in the ACTP row. The adjacent firmware label and charger staging value do not measure adapter watts. If you already have an input-power measurement, label its source and include it separately.

## Included files

| File | Purpose |
| --- | --- |
| `Collect-HardwareReport.ps1` | Main collector |
| `Extract-FirmwareInfo.ps1` | Offline firmware inspection and manifest |
| `Get-AcerFirmwarePackage.ps1` | Official package acquisition |
| `extract_sfx_firmware.py` | Offline firmware extraction from supported updater archives |
| `extract_factory_fans.py` | Offline factory fan table export for verified images |
| `analyze_reports.py` | Maintainer-side report analysis helper (optional) |
| `README.md` | This guide |

For field-level documentation, see the repository copy under [`tools/hardware-research/`](https://github.com/hammadzaigham/PreySense/tree/main/tools/hardware-research).
### Optional official firmware collection

Pass `-AcquireOfficialFirmware` to the collector to look up the detected Acer model and exact installed BIOS in its compatibility research catalog. Add `-IncludeComparisonFirmware` to acquire one additional cataloged version for comparison. This may increase the ZIP size substantially. Review the firmware manifest and package contents before sharing.

Packages are downloaded from Acer or Microsoft Update Catalog and inspected offline. The manifest records the package URL, declared BIOS version, component sizes and SHA-256 hashes. Standard 7-Zip updater containers can be inspected with Python 3.10+ and Windows `tar.exe`. Completeness labels refer to the evidence available for each component. The collector never runs updater executables.

When the manifest reports `manual_lookup`, use the listed Acer support page and exact BIOS version. For Windows Update-only versions, match the firmware resource ID in the manifest to Microsoft Update Catalog. Obtain the package for offline inspection.


## EC research when normal extraction fails

For an EC investigation, leave the existing PreySenseDriver service running, select OEM Auto fans, and avoid changing performance modes during collection. Close other hardware tools accessing the same EC ports. The Probe does not start a stopped driver or unlock an unknown controller.

Run the collector from an elevated Windows PowerShell or PowerShell 7 session:

```powershell
.\Collect-HardwareReport.ps1 -IncludeUnrecognizedFirmware
```

The opt-in includes a copy of a bounded existing Insyde .fd/.cap update file when no EC payload was recognized, together with its SHA-256. It is not an SPI dump or NVRAM extraction. Review the ZIP before sharing; the copied binary is not text-redacted.

The collector reports raw ITE chip-ID observations (including failures), active XRAM fan table bytes where the existing EC2I interface is available, and independent read-only ERAM power bytes / ERM4 profile-window captures for the DSDT-confirmed Discovery_RTX and FPACE_PTB boards. Stable mode and matching double-read evidence are recorded separately. An unsuccessful ITE probe does not prove there is no EC. A successful XRAM capture is live data, not the entire EC program image.

For multiple modes, collect one report per manually selected mode. Do not run fan-control writes or firmware updates during collection.
