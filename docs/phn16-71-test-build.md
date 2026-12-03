# PHN16-71 diagnostic test build

This build is for issue #91 and the Predator PHN16-71 with BIOS V1.20 and ZGRJ EC 1.05. Its factory-curve previews and direct EC tachometer path are read-only. The native table and absolute-RPM controls require evidence of write ownership, verified recovery, and Max and emergency behavior before a write test can be distributed.

1. Exit stable PreySense from the tray. Extract the test package into a fresh, writable folder and launch `PreySense-Experimental.exe` from that folder. The test copy creates its own `preysense.json`; leave the stable configuration in its original folder. The experimental executable does not check for updates or register itself at startup.
2. Leave fan control on Auto. In Fans, open Factory Reference and select each performance mode. Selecting a reference changes the preview only.
3. To test actual mode transitions, switch modes using the Dashboard. Keep fan control on Auto. Record the Dashboard CPU/GPU RPM and, after the readings settle, run EC Probe once per mode. Note whether PredatorSense is installed or active. Restore your starting performance mode when done.
4. For an optional OEM Max measurement, exit both control apps first and follow the EC Probe guide for `-MeasureFans`. Record the stabilization result and check that the collector reports successful restoration. Use standard collection without flags if you want a read-only capture.
5. Share only the relevant, redacted fan, lighting, and capability entries from the results on issue #91. A report of separate WMI and EC readings is useful even when one source is unavailable.

Build both local components with `pwsh -NoProfile -File tools/Prepare-ReleaseAssets.ps1 -Experimental -Output dist/experimental-phn16-71`.
