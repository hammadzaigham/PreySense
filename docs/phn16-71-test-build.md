# PHN16-71 direct EC validation for issue #91

This experimental package is for PHN16-71 with BIOS V1.20, ZGRJ EC 1.05 and ITE 0x5570. It tests a single 50 RPM increase in Performance CPU stage 5 (2,450 to 2,500 RPM). The complete table must match the captured factory baseline. The probe records recovery data before attempting the write and checks the complete table during sampling and after restoration. Stable v3.3.3 can remain installed.

1. Extract to a new writable folder. Plug in AC, choose Performance and set both fans to OEM Auto. Exit stable PreySense via its tray icon and close PredatorSense and any other controller. Leave them closed until the probe exits. PreySense uses its normal single-instance mutex. Third-party process checks are best effort and cannot guarantee exclusive access.
2. If the laptop is cold, use it normally until warm, then close the workload and run the probe promptly. Stage 5 must already be active. Do not use a stress test or switch modes during the probe. If stage 5 or both temperatures cannot be verified below 75 °C, the probe skips the write. Leave the power source unchanged.
3. In PowerShell opened in the extracted folder, run the command below and accept Windows elevation if prompted. Wait for the results dialog.

~~~
.\PreySense-Experimental.exe --validate-compass-ec --consent
~~~

Share the resulting compass-ec-*.json report after reviewing it. No repeat OEM WMI test or five-mode capture is needed.

- **Write outcome** reports whether a hardware write was attempted and whether the complete table matched the expected mutation afterward.
- **Mutation persistence** reports whether the changed table and CPU stage matched throughout the recorded sampling window.
- **RPM response** reports an observed rise when the final two CPU RPM samples are each at least 50 RPM above prewrite RPM. Otherwise the result is inconclusive. Normal tachometer variation can mask a 50 RPM target change.
- **Restoration** is verified only when the complete factory table reads back in the starting mode. A blocked preflight needs no restoration if no write was attempted.

## Interrupted test or unresolved restoration

Keep the original recovery journal. Close controllers and ensure Performance and OEM Auto. From the same folder run the command below, replacing the sample journal name with the original one.

~~~
.\PreySense-Experimental.exe --recover-compass-ec --consent ".\compass-ec-<id>.recovery.json"
~~~

Recovery checks model, BIOS, EC firmware, chip, current mode and the full table. It accepts only the exact factory baseline or its exact one-byte mutation. If recovery refuses or exact restoration remains unresolved, retain the reports and journal, restore normal OEM Auto operation by restarting, and contact the maintainer before reattempting. Share the probe and recovery reports when applicable. Keep the journal locally unless the maintainer requests it.
