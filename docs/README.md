# PreySense Documentation

Main overview: [README](../README.md).

## For users

| Document | What's inside |
| --- | --- |
| [User Guide](user-guide/README.md) | Setup, performance modes, fan curves, lighting, games, overlay, and shortcuts |
| [PreySense Probe Guide](../tools/hardware-research/USER-GUIDE.md) | How to create and send a hardware report for your laptop |
| [Service Helper Scripts](scripts/) | Optional scripts to pause or restore PredatorSense or NitroSense services |

## Hardware compatibility & technical notes

| Document | What's inside |
| --- | --- |
| [Hardware Compatibility](hardware/compatibility-matrix.md) | Tested laptop models, what works, and what's still blocked |
| [Compatibility Inventory](hardware/compatibility-inventory.json) | Structured list of laptops, firmware versions, and supported features |
| [Equivalence Evidence](hardware/equivalence-evidence.md) | Notes comparing firmware behavior across similar laptop families |
| [Fan Control](hardware/fan_control.md) | How Auto, Max, Software Custom, and Firmware Custom fan modes work |
| [Power & Tuning](hardware/driver_tuning.md) | CPU/GPU power limits, temperature limits, calibration, and Apply/Save/Reset |
| [Acer Controls & Services](hardware/hardware_wmi_and_services.md) | Performance modes, battery limits, charging, and community notes |
| [GPU Switching](hardware/gpu_switching_and_dds.md) | NVIDIA Advanced Optimus and BIOS graphics switching |
| [Lighting Devices](hardware/lighting_devices.md) | Supported RGB keyboards, light bars, logos, and mode keys |
| [Display & Color](hardware/display_and_color.md) · [LCD Overdrive](hardware/lcd_overdrive.md) | Refresh rate switching, auto-60 Hz on battery, and screen overdrive |
| [Firmware Research Notes](hardware/) | Detailed hardware investigations and decoded fan tables |
| [Probe Field Reference](../tools/hardware-research/README.md) | Details on what PreySense Probe collects |

## For contributors

| Document | What's inside |
| --- | --- |
| [Contributing](../CONTRIBUTING.md) | How to report issues, add laptop support, build, and open pull requests |
| [Developer Index](developer/README.md) | All developer guides |
| [Architecture Overview](developer/architecture.md) | How the projects, hardware profiles, fan control, lighting, and readings fit together |
| [Adding Hardware Support](developer/adding-hardware-support.md) | Step-by-step guide to adding a new Predator or Nitro laptop |
| [Build, Test & Release](developer/build-test-release.md) | Building locally, running tests, and preparing releases |
| [Settings File Format](configuration_json.md) | How `preysense.json` is structured and saved |
| [Engineering References](engineering-references.md) | Past research, prior art, and design decisions |
| [RaptorSense Integration](architecture/raptorsense-upstream-integration.md) | Licensing notes, lighting engine origins, and upstream PR drafts |
| [Consolidation Status](architecture/consolidation-ledger.md) · [Executable Size](architecture/production-footprint.md) | Architecture cleanup status and release file size breakdown |
| [Translation Layout Checks](localization-truncation-inventory.md) | Text fit checks across all supported languages |
| [App Map](../APP%20MAP.md) | Window-by-window overview of the UI, services, and UI tests |

## Releases & diagnostics

| Document | What's inside |
| --- | --- |
| [Upcoming / Current Baseline](releases/upcoming.md) | Latest release and current priorities |
| [Release Notes](releases/) | Notes for published versions |
| [Publishing PreySense](release-publication.md) | Build, check, and release steps |
| [Diagnostic Distribution](diagnostic-distribution.md) | Packaging and sharing PreySense Probe via Acer-Firmware-Archive |
