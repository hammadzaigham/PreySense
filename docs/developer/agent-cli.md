# Controlling a running PreySense instance

Start PreySense normally. From an elevated PowerShell in the same Windows account and session, use the same build of the executable as the running app. Pipe the GUI executable's output to PowerShell so the shell waits for the JSON response.

```powershell
$exe = 'D:\Applications\PreySense\PreySense.exe'
& $exe --agent help | ConvertFrom-Json
$status = & $exe --agent status | ConvertFrom-Json
if (!$status.ok) { throw $status.error }
$status.data
(& $exe --agent overlay | ConvertFrom-Json).data.telemetry.gpu
(& $exe --agent fans | ConvertFrom-Json).data.modes
```

The local named pipe authenticates both processes by account, session and elevation. It rejects remote connections. Each invocation returns one JSON object with `schema: 1`, `ok`, and either `data` or `error`. Runtime replies include `simulated`. Help runs offline. Check `ok` or the process exit code (zero for success). If a response is lost, read back state before retrying a write.

## Reads

| Command after `--agent` | Result |
| --- | --- |
| `status` | App version, power source, supported modes, active, pending and in-flight modes, suspension and sampling state |
| `settings` | Overlay settings and slots, global cooling preferences, per-mode tuning overrides |
| `fans` | Configured software and firmware curves, fan control mode and detected factory references by mode |
| `overlay` | Last received CPU, GPU, fan and battery samples, age in milliseconds, and current frame metrics when ETW is active |
| `sample` | Requests three seconds of detailed sampling including clocks, voltages, power limits and throttling. The CLI waits up to 2.5 seconds for a new snapshot, with the overlay left as it was. |

A passive read leaves the overlay and sampling demand unchanged. Check `sampling`, `sample_age_ms`, `telemetry.sequence` and each sensor's `freshness`. Unavailable values are null. A cached snapshot can outlive its sampling session. Timestamps are in the source clock domain. The overlay's FPS session only runs when configured and active.

Factory rows contain CPU rise temperature, GPU rise temperature, CPU RPM and GPU RPM. Each rise threshold governs entry to the next stage. Saved software rows instead carry point temperatures and their targets. Read the table's own columns and units. An omitted tuning override inherits the normal policy.

## Changes

Use `--dry-run` immediately before `set` for validation without dispatch. Omit it to send the action through the same runtime handler as the UI. Settings use the normal delayed configuration save. The reply shows the request and current state. A mode request can be queued. Check `status` for the confirmed active mode, then check telemetry for the hardware response.

```powershell
& $exe --agent --dry-run set mode balanced | ConvertFrom-Json
& $exe --agent set response smooth | ConvertFrom-Json
& $exe --agent set hysteresis 3 | ConvertFrom-Json
& $exe --agent settings | ConvertFrom-Json
```

| Setting | Accepted value |
| --- | --- |
| `mode` | Supported power mode, subject to AC restrictions |
| `overlay`, `show-fps` | `on` or `off` |
| `scale` | 50–200 percent |
| `opacity` | 0–100 percent background opacity |
| `response` | `fast`, `balanced`, `smooth` |
| `hysteresis` | 0–15 °C |
| `curve MODE` | A single JSON array with 2–10 paired rows of integers in the order CPU °C, GPU °C, CPU RPM, GPU RPM |

Curve writes require an existing Custom Software profile with verified RPM control. Each temperature column must increase within 0–100 °C. Each RPM column must stay level or increase within the detected fan limits. The command replaces both fans' points for one mode. It does not change the global cooling method. An active mode can apply immediately. Check the factory table and the laptop's thermal limits before choosing values.

```powershell
$rows = '[[40,35,1500,1400],[60,55,2700,2500],[80,75,4400,4200],[90,80,5500,5100]]'
& $exe --agent --dry-run set curve turbo $rows | ConvertFrom-Json
```

Use a disposable `--config=...` when launching a simulator. The agent targets the already running instance. Startup flags such as `--simulate` and `--config` cannot redirect an agent request. Verify `simulated` before testing writes. The interface does not accept arbitrary file paths, raw EC writes or arbitrary configuration patches.
