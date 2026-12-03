# Experimental hardware integration

This build is for compatibility testing alongside stable v3.3.3. Extract it into a separate writable folder. It has its own configuration and disables automatic updates. Use the collector ZIP for the model-specific test guides.

## Implemented

- Quick Game Launcher and the Games library default to Last Played, with alphabetical ties. Successful launches and detected games update the stored timestamp and refresh the order.
- Native fan layouts now describe record size, stage roles, and field permissions separately for each researched firmware family. The firmware editor supports a lead-in level on verified hardware. Unrounded Acer WMI tachometer readings are available to the app.
- PHN16S-71 Firmware Custom supports separate Stage 11 RPM overrides. The editor uses 4,500 RPM as a conservative policy floor and rejects normal-stage targets above an override. Factory Reset clears both overrides. Max and Software Hybrid retain factory ceilings.
- PCF Bank 5 discovery runs independently of legacy NVIDIA queries. The read-only GPU capability command reports adapter binding, PCF availability, and NVML constraints separately.
- ENEK HID discovery checks the lighting collection and feature reports. The collector includes descriptor and RGB capability diagnostics.

## Physically verified

- Cursor's PHN16S-71 validation covered mode switching, Auto and Max fan behavior, Hybrid Software Custom, and exact native table restoration on ZBJ-KQ EC 1.08. Those results apply to the tested hardware and firmware. See [hardware validation results](hardware-validation-results.md).

## Experimental

- PHN16-71 with ZGRJ EC 1.05 has named factory previews, an offline compiler, and a simulator with independent CPU/GPU stage state. The consent-only direct EC probe includes recovery from an exact, mode-bound snapshot. The prior stage 5 probe verified a physical EC write, sampled persistence, and exact factory restoration. A new stage 9 probe targets a more distinguishable RPM response.
- PH16-73 with ZPC EC 1.05 has an offline compiler, a verified Turbo factory preview, read-only ACTP diagnostics, and a consent-only native fan probe with recovery. Physical probe results and ENEK RGB behavior on this model remain pending.
- The GPU Power Limit diagnostic is available for issue #93. Editable power bounds still require verified direct NVML constraints and PCF discovery.

## Unsupported

- Production absolute Software RPM and native Firmware writes remain gated for PHN16-71 and PH16-73. Factory references and offline compilation do not authorize hardware writes.
- PH16-73 writable ACTP control and its unverified factory preview mode mappings remain gated.
