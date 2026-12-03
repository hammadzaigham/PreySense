# PHN16-71 diagnostic test build

This build is for issue #91 and the Predator PHN16-71 with BIOS V1.20 and ZGRJ EC 1.05. It pairs the named factory previews with a short, opt-in OEM WMI Custom percentage test. Direct absolute RPM and native table changes remain unavailable.

1. Exit stable PreySense from the tray. Extract the test package into a fresh, writable folder and launch `PreySense-Experimental.exe` from that folder. The test copy creates its own `preysense.json`; leave the stable configuration in its original folder. The experimental executable does not check for updates or register itself at startup.
2. Leave fan control on Auto. In Fans, open Factory Reference and select each performance mode. Selecting a reference changes the preview only.
3. To test actual mode transitions, switch modes using the Dashboard. Keep fan control on Auto. Record the Dashboard CPU/GPU RPM and, after the readings settle, run EC Probe once per mode. Note whether PredatorSense is installed or active. Restore your starting performance mode when done.
4. To validate the write path, leave the machine on AC and idle with both fans in Auto, exit PreySense and PredatorSense, then run `pwsh -NoProfile -File .\Collect-HardwareReport.ps1 -ValidateCompassBoost`. Avoid switching modes or starting a workload during the run. The test requests 10% through Acer WMI, verifies Custom and percentage readback, samples both RPMs and temperatures, and checks that both fans return to Auto in the starting performance mode. If the report warns that restoration failed, set both fans to Auto in the OEM utility and confirm the starting mode before using the laptop under load.
5. Run one test per performance mode if the first succeeds. Switch modes only between runs. Use `-MeasureFans` separately for OEM Max. The collector records WMI status, RPM samples, and Auto restoration under `fans.json` → `compassBoostValidation`. Share only relevant, redacted entries on issue #91.

Build both local components with `pwsh -NoProfile -File tools/Prepare-ReleaseAssets.ps1 -Experimental -Output dist/experimental-phn16-71`.

## Direct EC validation

The experimental executable also has a separate, explicit opt-in test for BIOS V1.20 / EC 1.05 and ITE 0x5570. Use a fresh writable folder, AC power, OEM Auto fans, and Performance mode. Exit all fan controllers and leave the machine idle. Run `.\PreySense-Experimental.exe --validate-compass-ec --consent` from PowerShell after reviewing the procedure.

The test waits for no workload and skips the write unless CPU stage 5 is already active with the exact coherent factory table and valid telemetry. It changes the low byte at XRAM 0x0839 from 0x92 to 0xC4, which requests 2,500 RPM in place of 2,450 RPM. It checks the complete table, samples RPM and temperature for up to four seconds under normal call timing, and checks complete restoration after reverting the byte. Leave the mode unchanged and let the process exit normally. If sampling aborts or exact restoration cannot be verified, check OEM Auto and restore the factory table through the normal mode selection or a restart, then collect a fresh readback before using the machine under load.

Share the generated `compass-ec-*.json` with the maintainer after reviewing it. It includes coherent table snapshots, write status, temperature and tachometer samples, and the restoration outcome. The command is specific to this diagnostic build and stage.

Stage 5 is a precondition, so an idle run may skip. Let an ordinary workload warm the laptop in Performance and close it before launching the test. Do not use a stress test to force stage 5. An out-of-range or missing temperature aborts the write. The report distinguishes byte readback from persistence through sampling. Compare the measured RPM samples with the baseline separately, since a 50 RPM request can be smaller than normal tachometer variation.

After an interrupted run, keep the original recovery journal. With the machine back in Performance and both fans in Auto, run `.\PreySense-Experimental.exe --recover-compass-ec --consent ".\compass-ec-<id>.recovery.json"`. Recovery accepts only the exact factory table or the exact one-byte mutation on matching hardware. If it refuses recovery, retain both reports for review. The PreySense mutex blocks overlapping PreySense launches. Keep third-party fan controllers closed because their startup is independent of that mutex.
