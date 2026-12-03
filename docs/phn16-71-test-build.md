# PHN16-71 diagnostic test build

This build is for issue #91 and the Predator PHN16-71 with BIOS V1.20 and ZGRJ EC 1.05. It pairs the named factory previews with a short, opt-in OEM WMI Custom percentage test. Direct absolute RPM and native table changes remain unavailable.

1. Exit stable PreySense from the tray. Extract the test package into a fresh, writable folder and launch `PreySense-Experimental.exe` from that folder. The test copy creates its own `preysense.json`; leave the stable configuration in its original folder. The experimental executable does not check for updates or register itself at startup.
2. Leave fan control on Auto. In Fans, open Factory Reference and select each performance mode. Selecting a reference changes the preview only.
3. To test actual mode transitions, switch modes using the Dashboard. Keep fan control on Auto. Record the Dashboard CPU/GPU RPM and, after the readings settle, run EC Probe once per mode. Note whether PredatorSense is installed or active. Restore your starting performance mode when done.
4. To validate the write path, leave the machine on AC and idle with both fans in Auto, exit PreySense and PredatorSense, then run `pwsh -NoProfile -File .\Collect-HardwareReport.ps1 -ValidateCompassBoost`. Avoid switching modes or starting a workload during the run. The test requests 10% through Acer WMI, verifies Custom and percentage readback, samples both RPMs and temperatures, and checks that both fans return to Auto in the starting performance mode. If the report warns that restoration failed, set both fans to Auto in the OEM utility and confirm the starting mode before using the laptop under load.
5. Run one test per performance mode if the first succeeds. Switch modes only between runs. Use `-MeasureFans` separately for OEM Max. The collector records WMI status, RPM samples, and Auto restoration under `fans.json` → `compassBoostValidation`. Share only relevant, redacted entries on issue #91.

Build both local components with `pwsh -NoProfile -File tools/Prepare-ReleaseAssets.ps1 -Experimental -Output dist/experimental-phn16-71`.
