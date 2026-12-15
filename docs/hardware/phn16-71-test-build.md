# PHN16-71 direct EC validation for issue #91

This experimental package is for PHN16-71 with BIOS V1.20, ZGRJ EC 1.05 and ITE 0x5570. It tests a 550 RPM increase in Performance CPU stage 9 (3,800 to 4,350 RPM). The complete table must match the captured factory baseline. The probe records recovery data before attempting the write and checks the complete table during sampling and after restoration. Stable v3.3.3 can remain installed.

1. Extract to a new writable folder. Plug in AC, choose Performance and set both fans to OEM Auto. Exit stable PreySense via its tray icon and close PredatorSense and any other controller. Leave them closed until the probe exits. PreySense uses its normal single-instance mutex. Third-party process checks are best effort and cannot guarantee exclusive access.
2. Use normal activity to bring the laptop to Performance CPU stage 9. Keep it in that stage long enough for the baseline, modified, and restored windows. Do not use a stress test, switch modes, or disconnect AC. The probe skips the write unless stage 9, a stable baseline RPM, and both temperatures below 75 °C are verified.
3. In PowerShell opened in the extracted folder, run the command below and accept Windows elevation if prompted. Wait for the results dialog.

~~~
.\PreySense-Experimental.exe --validate-compass-ec --consent
~~~

Share the resulting compass-ec-*.json report after reviewing it. No repeat OEM WMI test or five-mode capture is needed.

- **Write outcome** reports whether a hardware write was attempted and whether the complete table matched the expected mutation afterward.
- **Mutation persistence** reports whether the changed table and CPU stage matched throughout the recorded sampling window.
- **RPM response** reports an observed rise when the final five RPM samples are stable in each window, the restored median is within 75 RPM of the baseline median, and the modified samples clear both baseline and restored ranges by at least 150 RPM. Otherwise the result is inconclusive.
- **Restoration** is verified only when the complete factory table reads back in the starting mode. A blocked preflight needs no restoration if no write was attempted.

The probe samples baseline for 8 seconds before writing, the modified table for 15 seconds before rollback, and the restored table for 10 seconds after rollback. Stage 9 uses a factory target of 3,800 RPM, below stage 10's 4,450 RPM. The high byte is changed first, producing 4,312 RPM, then the low byte produces 4,350 RPM. Rollback takes the reverse path. All three states are checked against the complete 132-byte snapshot. These are requested RPM values. The tachometer response is reported independently.

## Interrupted test or unresolved restoration

Keep the original recovery journal. Close controllers and ensure Performance and OEM Auto. From the same folder run the command below, replacing the sample journal name with the original one.

~~~
.\PreySense-Experimental.exe --recover-compass-ec --consent ".\compass-ec-<id>.recovery.json"
~~~

Recovery checks model, BIOS, EC firmware, chip, current mode and the full table. It accepts only the exact factory baseline or its exact one-byte mutation. If recovery refuses or exact restoration remains unresolved, retain the reports and journal, restore normal OEM Auto operation by restarting, and contact the maintainer before reattempting. Share the probe and recovery reports when applicable. Keep the journal locally unless the maintainer requests it.
