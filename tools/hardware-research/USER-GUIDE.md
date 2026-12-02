# PreySense Hardware Probe

Standalone PowerShell toolkit for Acer Predator and Nitro laptops. Use it to collect a **redacted** hardware report that helps expand PreySense support on models the maintainer does not own.

This package does **not** require the PreySense desktop app. It uses built-in Windows CIM/WMI, Registry, PnP, and Win32 APIs.

## Quick start

1. Extract this ZIP to a permanent local folder.
2. Open **Windows PowerShell** or **PowerShell 7**.
3. Prefer **Run as administrator** for richer Acer WMI / driver / live EC status (standard collection still works without elevation).
4. Run:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\Collect-HardwareReport.ps1
```

Optional switches:

```powershell
# Save under a chosen parent folder
powershell -NoProfile -ExecutionPolicy Bypass -File .\Collect-HardwareReport.ps1 -OutputRoot .\reports

# Temporarily measure Max fan RPMs, then restore Auto / previous settings
# Close PreySense and PredatorSense / NitroSense first
powershell -NoProfile -ExecutionPolicy Bypass -File .\Collect-HardwareReport.ps1 -MeasureFans

# Include raw ACPI table binaries (MSDM/SLIC licensing tables are always excluded)
powershell -NoProfile -ExecutionPolicy Bypass -File .\Collect-HardwareReport.ps1 -IncludeAcpiBinaries
```

## What you get

Each run creates:

- `PreySense-HardwareReport-<timestamp>/` with `SUMMARY.md`, JSON capability files, and logs
- `PreySense-HardwareReport-<timestamp>.zip` companion archive (unless `-NoZip`)

Review `SUMMARY.md` before sharing.

## Privacy

Automatically redacted: serial numbers, UUIDs, Windows usernames and personal paths, MAC/IP addresses, monitor serials, and battery unique IDs.

Never collected: Windows product keys, SPI flash dumps, arbitrary memory, TPM secrets, credentials, or NVRAM variables.

No network uploads — nothing leaves your PC unless you attach the report yourself.

## Submit a report

1. Confirm redaction in `SUMMARY.md`.
2. Open a [Hardware Support Request](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml).
3. Paste `SUMMARY.md` and optionally attach the ZIP.

## Included files

| File | Purpose |
| --- | --- |
| `Collect-HardwareReport.ps1` | Main collector |
| `Extract-FirmwareInfo.ps1` | Optional firmware helpers invoked by the collector when present |
| `analyze_reports.py` | Maintainer-side report analysis helper (optional) |
| `README.md` | This guide |

For field-level documentation, see the repository copy under [`tools/hardware-research/`](https://github.com/hammadzaigham/PreySense/tree/main/tools/hardware-research).
