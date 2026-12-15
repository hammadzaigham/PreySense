# PreySense Documentation

Product overview: [README](../README.md).

## For Users

| Document | Contents |
| --- | --- |
| [User Guide](user-guide/README.md) | Installation, performance modes, fan curves, lighting, games, overlay, and shortcuts |
| [Hardware Probe Guide](../tools/hardware-research/USER-GUIDE.md) | How to capture and submit a read-only hardware report for unsupported models |
| [OEM Service Helpers](scripts/) | Optional scripts to pause/restore official PredatorSense or NitroSense services |

## For Hardware Researchers & Compatibility

| Document | Contents |
| --- | --- |
| [Hardware Compatibility Matrix](hardware/compatibility-matrix.md) | Verified retail models, EC families, capabilities, and remaining blockers |
| [Compatibility Inventory](hardware/compatibility-inventory.json) | Authoritative machine-readable hardware and firmware capability inventory |
| [Equivalence Evidence](hardware/equivalence-evidence.md) | Cross-family firmware equivalence, thermal limits, and lightbar evidence |
| [Fan Control Reference](hardware/fan_control.md) | Per-mode Auto / Max / Software / Firmware fan control semantics |
| [Driver Tuning](hardware/driver_tuning.md) | CPU/GPU power limits, thermal limits, calibration, and Apply/Save/Reset |
| [WMI & Services](hardware/hardware_wmi_and_services.md) | Acer WMI modes, battery controls, charging, and community notes |
| [GPU Switching & DDS](hardware/gpu_switching_and_dds.md) | NVIDIA Advanced Optimus and Acer BIOS MUX behavior |
| [Lighting Devices](hardware/lighting_devices.md) | Detected RGB keyboards, light bars, logos, and mode keys |
| [Display & Color](hardware/display_and_color.md) · [LCD Overdrive](hardware/lcd_overdrive.md) | Refresh rate switching, auto-60 Hz on battery, and panel overdrive |
| [Firmware & EC Research Notes](hardware/) | Deep-dive EC/ERAM/ACTP/USB-C PD research reports and decoded fan tables |
| [Hardware Probe Reference](../tools/hardware-research/README.md) | Field-level collector schema for maintainers and researchers |

## For Developers & Contributors

| Document | Contents |
| --- | --- |
| [Developer Index](developer/README.md) | Full developer documentation hub |
| [Architecture Overview](developer/architecture.md) | Solution projects, 3-state capability model, fan orchestration, and telemetry |
| [Adding Hardware Support](developer/adding-hardware-support.md) | Declarative checklist for adding a new laptop or EC family |
| [Build, Test & Release](developer/build-test-release.md) | Local builds, MSTest/Python suites, UI automation, and release staging |
| [Configuration Schema](configuration_json.md) | `preysense.json` SchemaVersion 4 specification and persistence rules |
| [Engineering References](engineering-references.md) | Prior art catalog and engineering decision log |
| [RaptorSense Upstream Integration](architecture/raptorsense-upstream-integration.md) | GPL-3.0-or-later licensing audit, RaptorSense boundaries, and upstream PR proposals |
| [Consolidation Ledger](architecture/consolidation-ledger.md) · [Production Footprint](architecture/production-footprint.md) | Subsystem consolidation status and single-file binary breakdown |
| [Localization Layout Inventory](localization-truncation-inventory.md) | Translation length and layout checks across all supported languages |
| [App Map](../App%20map.md) | View-by-view map of WPF windows, services, and UI tests |

## Releases & Diagnostics

| Document | Contents |
| --- | --- |
| [Upcoming / Baseline](releases/upcoming.md) | Current published baseline and active maintenance priorities |
| [Source Release Notes](releases/) | Versioned release notes (`v3.0.0` – `v3.4.3`) |
| [Release Publication](release-publication.md) | Release verification and publication checklist |
| [Diagnostic Distribution](diagnostic-distribution.md) | PreySense-Diagnostics Probe packaging and issue workflow |
