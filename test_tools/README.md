# PreySense UI test tools

PowerShell helpers that launch PreySense on the interactive desktop (`WinSta0\Default`) so WPF windows are visible and capturable.

## Runner

```powershell
.\test_tools\Run.ps1 -Restart
.\test_tools\Run.ps1 -Monitor
.\test_tools\Run.ps1 -Capture
.\test_tools\Run.ps1 -Inspect
.\test_tools\Run.ps1 -Open Lighting
.\test_tools\Run.ps1 -Open Metrics
.\test_tools\Run.ps1 -Open Advanced
.\test_tools\Run.ps1 -Open Settings
.\test_tools\Run.ps1 -SmokeTest
```

`-SmokeTest` closes running instances, rebuilds, launches, and captures the main window plus the scripted subwindows. Use `-NoBuild` only against an already compiled binary. Do not use a force-stop-based smoke script to validate a running production installation: gracefully release hardware ownership, preserve the user’s configuration and hardware state, test the exact packaged binary, and restore the original state. Use opt-in hardware tests only with the correct identity and safeguards.

## Temporary output

Use the ignored `.artifacts/dev/` directory for disposable output. Runtime captures and smoke reports default to `captures/`, and benchmark reports default to `benchmarks/` within that directory. Scripts still accept explicit output paths.

For a one-off build or test run from the repository root:

```powershell
dotnet build PreySense.slnx -c Release --artifacts-path .artifacts/dev/build
dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --results-directory .artifacts/dev/test-results
```

The test command keeps the standard project build layout for tests that resolve fixtures relative to their assemblies. Keep release assets, personal configuration, and hardware research outside the disposable development directory.

After active builds finish, review older disposable outputs with `./tools/Clean-DevelopmentArtifacts.ps1`. It defaults to a dry run. Add `-Execute` after reviewing the list to remove eligible files. The script leaves linked worktrees, release output, and personal settings alone.

## Window map (`-Open`)

| Name | Automation id | Window |
| :--- | :--- | :--- |
| Lighting / Keyboard | `BtnNavLighting` | Keyboard / cover lighting |
| Metrics | `BtnNavMetrics` | Overlay column editor |
| Advanced / Tuning | `BtnNavMode` | Mode CPU/GPU limits |
| Settings | `BtnSettings` | Platform settings |
| Fans | `BtnNavFans` | Fan curve editor |
| Games | `BtnNavGames` | Per-game profiles |

## Scripts

- `Restart-PreySense.ps1` — close, build, spawn on the interactive desktop
- `Monitor-Window.ps1` — process health and HWNDs
- `Capture-Window.ps1` — GDI/`PrintWindow` PNG under `.artifacts/dev/captures`. Auto-crops the window drop shadow: DWM frame bounds when present, otherwise the near-black WPF `DropShadowEffect` fringe (measured **10px** per side on PreySense).
- `Inspect-UiTree.ps1` — UI Automation dump (`-Sliders`, `-Switches`, `-Buttons`)
- `Open-Subwindow.ps1` — click a footer/title-bar button, capture, optional inspect
- `Test-UiWorkflow.ps1` — smoke suite → `smoke_test_report.md`
## Native UI Automation

Use `./test_tools/UiAutomation.ps1 -ListWindows` to list visible HWND-backed windows as JSON. Use `-Window Settings -DumpTree` to enumerate controls and supported patterns, `-Inspect Settings.Theme` to read state, `-Invoke BtnSettings` to open Settings, `-Select Settings.Theme -Option Dark` to choose a localized option, or `-Capture Settings -OutputPath <path>` to capture a window. Use development settings and mock hardware for mutations.

Add `-AlwaysOnTop` to a single-window inspection, capture, invocation, or selection command to keep that target and its owned dialogs above unrelated windows while the command runs. The command restores the original Topmost states on exit, errors, and PowerShell cancellation. Run navigation focus-loss and auto-hide scenarios without this flag.

If UI Automation can see the native window but returns no controls, check the target and automation shell's integrity levels, and confirm the application was built with the expected identifiers. The toolkit runs with the caller's permissions. It omits password values from JSON. Capture Settings only with development credentials.

Use `./test_tools/UiAutomation.ps1 -Diagnostic` for visible and hidden HWNDs, owner handles, bounds, responsiveness, desktop access, and integrity SIDs. Use `-OpenWindow Lighting` to invoke Dashboard navigation and wait for the visible Lighting HWND. Use `-OpenWindow GameConfiguration -NavigationId Games.Configure.<profile-id>` with a seeded game in a development profile. `-ProcessId` scopes checks to a chosen process or fixture.

Run `./test_tools/Test-PreySenseNavigation.ps1 -OutputDirectory <directory>` for a read-only report. Add `-DevelopmentProfile` only after starting an isolated build or fixture with mock hardware and development credentials. The smoke test writes JSON and PNGs, checks reuse and close/reopen, and uses a process watchdog for stalled UI Automation calls. Exit codes are 0 for all passed, 1 for a failure, and 2 for blocked coverage. Dialogs without a safe route are reported as blocked.

Capture tries PrintWindow first. If the image is uniform, screen capture is allowed only when the target HWND is visible, on-screen, and foreground. The tool reports unavailable pixels instead of saving a black image as a successful capture.


## Public screenshots and development outputs

Use ignored `.artifacts/dev/` for temporary output; pass explicit output paths to capture tools until all local tooling changes are integrated. Publish only reviewed PNGs under `pics/<version>/`. Capture actual WPF windows with `UiAutomation.ps1 -Capture` or `Capture-Window.ps1`; confirm the window, content, source version and visible pixels. Do not use whole-desktop screenshots or edited/mock UI images. Prefer actual sanitized hardware readings and existing game artwork. If necessary seed a disposable configuration with display-only game entries and valid cached/provider artwork; never launch dummy executables or modify the real library. Remove secrets and identifying fields before capture, especially in Settings, Game Configuration and Hardware Diagnostics. Capture the Graphite dashboard while genuinely charging, full Games grid, six-cover Launcher, fan editors including Stage 11, tuning, lighting, overlay and settings; use representative alternate themes. Restore original settings and hardware state afterward. Keep historical PNGs unchanged.
