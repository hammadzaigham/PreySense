# PreySense UI test tools

PowerShell helpers that launch PreySense on the interactive desktop (`WinSta0\Default`) so WPF windows are visible and capturable without disturbing user configuration or running instances.

## Quick start (non-disruptive defaults)

```powershell
# Lightweight, non-disruptive smoke test (reuses existing dev build/process, no window flashing)
.\tools\ui\Run.ps1 -SmokeTest

# Full interactive navigation, reuse, and close/reopen lifecycle suite
.\tools\ui\Run.ps1 -SmokeTest -Full

# Unified screenshot runner (captures Fans-Firmware.png, Fans-Software.png, Fans-Advanced-Stage-Editor.png)
.\tools\ui\Capture-Screenshots.ps1 -Scenario Fans
```

- `Run.ps1 -SmokeTest` checks startup/init, window construction, UI Automation readiness, and crash logs without flashing every subwindow or stealing keyboard focus.
- `Run.ps1 -SmokeTest -Full` runs `Test-PreySenseNavigation.ps1` across all active windows to verify HWND reuse and close/reopen lifecycle.
- Shared process management (`ProcessManagement.ps1`) automatically detects and gracefully closes conflicting PreySense instances (waiting for shutdown and hardware restoration, force-killing only as a last resort) and reuses an existing dev instance when appropriate. It never modifies or deletes anything under `D:\Applications\PreySense`.

## Unified screenshot runner (`Capture-Screenshots.ps1`)

`Capture-Screenshots.ps1` runs an isolated development configuration (`SchemaVersion = 4`) with `PREYSENSE_CAPTURE_SESSION=1` (suppressing auto-hide, focus-loss dismissal, tray auto-hide, and entrance/exit animations) and leaves hardware cleanly restored on exit. Development configurations may be freely modified or reset without backing up or restarting the original PreySense instance.

```powershell
.\tools\ui\Capture-Screenshots.ps1 -Scenario Fans
.\tools\ui\Capture-Screenshots.ps1 -Scenario Dashboard -Theme Graphite
.\tools\ui\Capture-Screenshots.ps1 -Scenario Firmware,Software,AdvancedStageEditor -OutputDir .artifacts\dev\captures
.\tools\ui\Capture-Screenshots.ps1 -Scenario All -ExecutablePath .\target\release\PreySense.exe
```

### Supported `-Scenario` values

| Scenario | Output file | Description |
| :--- | :--- | :--- |
| `Fans` | `Fans-Firmware.png`, `Fans-Software.png`, `Fans-Advanced-Stage-Editor.png` | Captures all three Fan documentation views in Balanced mode |
| `Firmware` | `Fans-Firmware.png` | Balanced mode, Custom + Native EC / Firmware curve |
| `Software` | `Fans-Software.png` | Balanced mode, Custom + Software curve |
| `AdvancedStageEditor` | `Fans-Advanced-Stage-Editor.png` | Native EC Stage Editor with original factory values |
| `FanSettings` | `Fans-Settings.png` | Fans window with `Fans.ExpanderSettings` expanded |
| `Dashboard` | `Dashboard.png` | Main Dashboard window |
| `Tuning` | `Tuning.png` | Mode CPU/GPU power tuning |
| `Lighting` | `Lighting.png` | Unified Lighting studio (`Lighting` tab with live preview, effects, colors, & profiles) |
| `LightingGallery` | `Lighting-Gallery.png` | Lighting studio **Effect Gallery** tab with searchable animated effect thumbnails |
| `LightingAnimations` | `Lighting-Animations.png` | Lighting studio **Animations** tab with custom timeline & frame editor |
| `LightingStudio` | `Lighting.png`, `Lighting-Gallery.png`, `Lighting-Animations.png` | Captures all three Lighting studio tabs |
| `Games` | `Games.png` | Per-game library (seeded with `tools\ui\fixtures\DevGame.exe`) |
| `GameConfig` | `Game-Configuration.png` | Per-game configuration for seeded fixture |
| `GameLauncher` | `Game-Launcher.png` | QuickGaming overlay (reports `BLOCKED` if hotkey is not active) |
| `OverlaySettings` | `Overlay-Settings.png` | Performance overlay settings |
| `AppSettings` | `Settings.png` | Application settings |
| `All` | All capturable scenarios above | Runs the full capture suite |

### Parameters

- `-Scenario <string[]>`: Scenario name(s) or alias (`Fans`, `All`). Default: `Fans`.
- `-Theme <string>`: Built-in theme (`Graphite`, `Dark`, `Light`, `Glass`, `Predator`, etc.). Default: `Graphite`.
- `-ExecutablePath <string>`: Explicit `PreySense.exe` path. Reuses existing builds by default without rebuilding.
- `-OutputDir <string>`: Output directory. Default: `.artifacts\dev\captures\`.
- `-Config <Release|Debug>`: Build configuration to discover or build. Default: `Release`.
- `-Build`: Force `dotnet build` before launching.
- `-AllowForegroundFallback`: Allow temporary `Topmost`/foreground fallback only if `PrintWindow` returns a uniform/blank image (restores `Topmost` and previous foreground window immediately).

### Capture behavior, DPI & limitations

- **Selected capture method (background `PrintWindow`)**: `Capture-Window.ps1` uses `PrintWindow` (`PW_RENDERFULLCONTENT`) with Per-Monitor V2 DPI awareness (`SetProcessDpiAwarenessContext`), bounded retries, and pixel-variance verification. It captures real application HWNDs without stealing keyboard focus, moving the mouse, or switching the foreground app, and never falls back to unrelated HWNDs or saves a uniform/blank image as a pass.
- **Interactive desktop bridge**: When invoked from a non-`Default` desktop (e.g., an agent background shell), `ProcessManagement.ps1` (`Invoke-OnInteractiveDesktopIfNeeded`) transparently bridges execution onto `WinSta0\Default` (`CREATE_NO_WINDOW`) so UI Automation and `PrintWindow` see the live WPF surfaces.
- **Glass / DWM backdrop limitation**: Background `PrintWindow` renders all normal WPF themes (`Graphite`, `Dark`, `Light`, `Predator`, etc.) and `Glass` window surfaces cleanly without leaking desktop contents, though live DWM desktop-backdrop blur behind `Glass` is composited only on-screen (pass `-AllowForegroundFallback` if a `Glass` capture specifically requires live DWM backdrop compositing). Virtual display drivers or separate `CreateDesktop` sessions are unnecessary for normal captures.

## Temporary output

Use the ignored `.artifacts/dev/` directory for disposable output. Runtime captures, capture reports (`capture-report.json`), and smoke reports (`smoke_test_report.md`, `smoke_test_report.json`) default to `.artifacts/dev/captures/`.

## Other helpers

- `Restart-PreySense.ps1` — stop, optionally build, launch on `WinSta0\Default` (supports `-ExecutablePath`, `-ReuseExisting`, `-CaptureSession`)
- `Monitor-Window.ps1` — process health, HWNDs, and crash logs
- `Capture-Window.ps1` — DPI-aware `PrintWindow` PNG capture with shadow cropping
- `Inspect-UiTree.ps1` — UI Automation dump (`-Sliders`, `-Switches`, `-Buttons`)
- `Test-PreySenseFunctionalAudit.ps1` — disposable-config, cycle-safe UIA functional & optional screenshot audit across every window (`-Theme`, `-Simulate`, `-Exhaustive`, `-CaptureDir`, `-ExecutablePath`)
- `UiAutomation.ps1` — low-level UIA navigation, inspection, selection, and `-Diagnostic`
- `Test-PreySenseNavigation.ps1` — full visible-window navigation, reuse, and close/reopen report
