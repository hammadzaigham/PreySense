# Experimental hardware integration

This build is for compatibility testing alongside stable v3.3.3. Extract it into a separate writable folder. It has its own configuration and disables automatic updates. Use the collector ZIP for the model-specific test guides.

## Implemented

- Quick Game Launcher and the Games library default to Last Played, with alphabetical ties. Successful launches and detected games update the stored timestamp and refresh the order.
- Native fan layouts now describe record size, stage roles, and field permissions separately for each researched firmware family. The firmware editor supports a lead-in level on verified hardware. Unrounded Acer WMI tachometer readings are available to the app.
- Qualified PHN16S-71 Firmware Custom supports independent Stage 11 RPM overrides from 0 RPM through the factory ceiling. Normal-stage targets must fit those limits. Factory Reset clears both overrides. Max and Software Hybrid use factory ceilings.
- PCF Bank 5 discovery runs independently of legacy NVIDIA queries. The read-only GPU capability command reports adapter binding, PCF availability, and NVML constraints separately.
- ENEK HID discovery checks the lighting collection and feature reports. The collector includes descriptor and RGB capability diagnostics.

## Physically verified

- Cursor's PHN16S-71 validation covered mode switching, Auto and Max fan behavior, Hybrid Software Custom, and exact native table restoration on ZBJ-KQ EC 1.08. Those results apply to the tested hardware and firmware. See [hardware validation results](hardware-validation-results.md).

## Experimental

- PHN16-71 with ZGRJ EC 1.05 has named factory previews, an offline compiler, and a simulator with independent CPU/GPU stage state. The consent-only direct EC probe includes recovery from an exact, mode-bound snapshot. The prior stage 5 probe verified a physical EC write, sampled persistence, and exact factory restoration. A new stage 9 probe targets a more distinguishable RPM response.
- PH16-73 with ZPC EC 1.05 has an offline compiler, a verified Turbo factory preview, identity-qualified ACTP register control (physical 230↔330 W class/staging on Emira_ARX; electrical enforcement and 180 W still open), and a consent-only native fan probe with recovery. Sunrex `05AF:667B` WAVE→ROWWAVE translation is implemented in software and awaits reporter physical validation. OFF/NEON and lid/side-bar FF59 banks remain evidence-gated.
- The GPU Power Limit diagnostic is available for issue #93. Editable power bounds still require verified direct NVML constraints and PCF discovery.

## Unsupported

- Production absolute Software RPM and native Firmware writes remain gated for PHN16-71 and PH16-73. Factory references and offline compilation do not authorize hardware writes.
- PH16-73 ACTP electrical enforcement, the 180 W preset, and USB-C inlet ACTP gating remain open. Unverified factory fan preview mode mappings stay gated.
