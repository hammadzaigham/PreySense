# PH16-73 OEM lighting follow-up (issue #94)

This is a passive user-mode trace of existing PredatorSense lighting calls; the tracer does not send lighting commands. The ENEK5130 interface is I2C-HID, not USB. The tracer resolves known collection handles by their NT object names and observes HID feature/output calls and matching HID IOCTLs. It does not collect input reports, keystrokes or unrelated device paths. No physical mapping is assumed.

## Run (Windows, administrator PowerShell)

1. Exit PreySense completely; keep official PredatorSense running, with Windows Dynamic Lighting disabled. Install Python 3 if it is not already available.
2. In a terminal in the downloaded script directory:

```powershell
py -m pip install frida
py .\Trace-Ph1673Lighting.py
```

The script prints attached Acer/Predator/lighting process IDs and readiness. If the lighting service has a different process name, get its PID using Task Manager or `Get-CimInstance Win32_Service | Where-Object { $_.Name -match 'Acer|Predator|Lighting' } | Select-Object Name,ProcessId`, then run with `--pid PID` (repeat for multiple processes). Do not bypass security software if attachment is blocked.

3. Enter a label in the terminal before each change in official PredatorSense Area Lighting. Change one area at a time; select Static and a distinct color, then wait two seconds. Restore the previous setting before moving on. Suggested labels: magkey-red, magkey-blue, infinity-ring-red, infinity-ring-blue, milky-way-red, milky-way-blue, lid-logo-red, lid-logo-blue. Record whether each effect visibly changed. If an area has no static setting, use two distinct supported settings instead.
4. Type `done` to detach and finish. Review `PH16-73-ENEK5130-trace.jsonl` and attach it along with the visible results and PredatorSense version. If no matched calls are recorded, report the attached process IDs and status messages. The script does not overwrite an existing trace: use `--output another.jsonl` for another run.
5. Optional: run the existing read-only Inspect-HidLightingDescriptors.ps1 with -Filter ENEK5130 -OutputJson ENEK5130-descriptors.json and include the output if it is not already available.

Do not run simultaneous controllers or replay reports. Capture only the normal OEM UI operations. The tracer is experimental and has not yet been tested on PH16-73.

## Evidence from the reporter

[OEM captures and observations](https://github.com/hammadzaigham/PreySense/issues/94#issuecomment-7469946489): WAVE is physically working and OEM ROWWAVE 0x31 is confirmed. OFF is performed by a direct per-key frame followed by 0x33 with brightness zero. OEM Activo uses effect 0x02 with random-color flag E0 and wire speed 01. Native NEON 0x08 is absent from the OEM UI. These facts do not identify the FF59 chassis banks; do not enable chassis writes until mapping and report semantics are established.
