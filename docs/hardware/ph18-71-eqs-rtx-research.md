# PH18-71 EQS_RTX qualification (#134)

Source: user-submitted Probe 1.3.3 archive collected 2026-12-08 09:35 UTC. Model Predator PH18-71, EQS_RTX, BIOS V1.18, EC 1.06, i7-13700HX / RTX 4060. Offline analysis only.

- Extracted BIOS_1.16_ec_0.bin: 159744 bytes, SHA-256 44307d9ddeb65198487c3bb931a6986d9107d3589f4518b277d55d961df03961, byte-identical to the existing Discovery reference. Embedded version ZGRB-E 1.06, 2023/03/27.
- Driver running, ITE chip 0x5570, coherent 132-byte XRAM snapshot at 0x0800. WMI mode 0x04 before and after, FANM=2, selector 0x32 (low two bits = group 2), loaded slot 12. First 120 bytes match ROM slot 12 at 0x1071C exactly; trailing 12 bytes are zero. All 20 ROM tables use existing layout and maximum targets 5900/6100 RPM. Physical stop/restart not exercised.
- DSDT declares ERAM at 0xFE708500 and ERM4 at 0xFE708400, each 256 bytes. ACTP field present; Probe shows ACTP 0x09 and charger staging 8064, consistent with the shared EC policy. No ACTP write was exercised.
- Reuse the existing Discovery adapter and table compiler, including chip ID, mode/selector/slot, coherent factory/owned bytes, Auto ownership and readback/restoration checks. No direct EC boost or new lighting writes. ACTP shares existing register/staging validation, with PH18-71 separately marked not live-tested.
- The extracted image is from a local BIOS 1.16 capsule, not a direct read of the installed BIOS 1.18. Exact live factory data and matching EC revision provide independent corroboration. No hardware writes or physical validation were performed during this review.
