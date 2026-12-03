# PreySense — Agent Instructions

## Engineering

- Follow reference-driven-development for substantial changes. Consult docs/engineering-references.md before researching again.
- Prefer simple native implementations, existing services and proven upstream techniques.
- Use relevant skills and subagents selectively.
- Preserve other agents' work and coordinate shared-file ownership.
- Remove obsolete code and development-only compatibility. Base migration requirements on publicly released versions.
- **Experimental Hardware Support Policy**: Deliver feature-complete support wherever verified firmware semantics support it; qualify hardware by verified hardware + EC firmware-family semantics rather than brittle single BIOS-version string gates (while keeping unqualified hardware read-only/safely gated); and require comprehensive integrated regression testing before shipping.
- Commit with the repository owner's configured Git identity; never add automated AI-agent branding or co-author trailers (`Co-authored-by`, `Made-with`, etc.) in owner-directed commits.
- Use concise conventional Git commit messages without optional AI attribution trailers; do not repeatedly investigate attribution during commits.

## Architecture

- Core owns hardware, telemetry and configuration.
- Frontend owns WPF views, view models and shared controls.
- Overlay owns native performance rendering.
- Preserve game-session restoration and hardware capability checks.

## Performance and Responsiveness

- **Telemetry provider selection**: Reuse demand-driven snapshots and existing hardware coordination before adding a read or polling loop. Compare verified providers on the target firmware for accuracy, average and P95 latency, contention, CPU cost, and device wakeups. Prefer the lowest-overhead provider that preserves semantics and a reliable fallback. Check GPU power state through a passive source before querying NVIDIA APIs and keep hardware reads off the UI thread.

- **Threading & Async**: Keep the UI thread for UI and lightweight state only; move blocking hardware, file, image, discovery and network work off it. Use native async I/O (`Task.Run` only for blocking sync or CPU-bound work) and never block the UI thread (`Thread.Sleep`, `.Wait()`, `.Result`). Batch and marshal only necessary `Dispatcher` updates, respect WPF thread affinity and freeze transferable `Freezable`s. Support cancellation for superseded/abandoned operations, prevent overlapping background work or stale results overwriting newer state, and serialize hardware operations via existing coordination.
- **Resource Efficiency**: Prefer event-driven updates over polling, keep telemetry demand-driven, stop unnecessary background work when hidden and avoid waking the dGPU unnecessarily. Reuse existing hardware readings/cached results, debounce frequent input/config changes (e.g., `UiDebouncer`), bound caches/queues/tasks, and dispose resources and unsubscribe handlers on owner disposal. Avoid hot-path allocations, unnecessary LINQ materialization and repeated computation; do not add dependencies for functionality covered by existing infrastructure.
- **WPF Rendering & UI**: Use UI virtualization for large collections, display-sized image decoding, and incremental updates with targeted property-change notifications rather than rebuilding visual trees or collections. Avoid redundant `Measure`, `UpdateLayout` or forced rendering; animate `RenderTransform`/`Opacity` instead of layout properties, respect reduced motion, defer nonessential window initialization and reuse shared controls, styles and resources.
- **Hardware Operations**: Never write hardware during UI initialization, rendering or property getters; skip redundant writes when the effective value is already applied. Preserve operation ordering, capability checks and failure recovery; do not increase polling frequency without demonstrated need, and never trade hardware correctness for marginal speed.
- **Optimization**: Prevent regressions during normal development, prefer simple maintainable solutions, and optimize demonstrated bottlenecks with before/after measurement for substantial changes.

## Configuration

- Use ConfigurationService and one preysense.json beside the executable.
- Preserve atomic persistence, coalesced writes and DPAPI-protected credentials.
- No separate databases, secrets files, custom themes or redundant configuration systems.
- See docs/configuration_json.md for the current schema and supported upgrade baseline.

## Logging

- Maintain a single bounded `preysense.log` alongside `PreySense.exe` (LocalAppData fallback only when the portable directory is not writable; 20 MB cap, trimming the oldest entries to ~10 MB on the background writer without rotation backups or a `logs` subdirectory).
- Log meaningful lifecycle, hardware, game-session, update, and error events only; never log continuous telemetry ticks, polls, raw input, or frame loops.
- Keep logging asynchronous, bounded, and lightweight via `AppLogger`; gate verbose `Debug` formatting behind `AppLogger.IsDebugEnabled` or `AppLogger.Debug(Func<string>)`.
- Include error codes and concise context on failure; do not silently swallow unexpected exceptions or duplicate logs across layers.
- Never log credentials, tokens, API keys, serial numbers, unique device IDs, or personal paths.

## UI

- Read DESIGN.md before UI changes.
- Reuse shared controls, semantic theme resources, Lucide icons and Motion.
- Preserve native window lifecycle, dynamic sizing and keyboard/controller accessibility.
- Synchronize Dashboard and active primary feature subwindow visibility centrally via `MainWindow` (at most one primary feature subwindow open at a time; hiding/minimizing the Dashboard hides the active subwindow without discarding unsaved edits and restoring the Dashboard restores it; closing a subwindow independently never closes the Dashboard; native metrics overlay remains independent).
- Use existing UiDebouncer for hardware writes.
- Keep the approved Games, Game Launcher and Game Tuning behavior.
- **Shared Interface Convention**: Related interfaces (e.g., Games, Game Launcher, Game Configuration, Game Tuning) must share reusable components, semantic resources, artwork resolvers (canonical 2:3 portrait pipeline), and interaction conventions. Changes to one representation must be evaluated across every related interface to prevent design drift.
- Do not reintroduce Xbox Game Bar widgets or IPC.
- **Window Closing and Dismissal**: Use the existing top-right `X` (`WindowTitleBar`) as the single close/dismiss control on dialogs, popups, and secondary windows, with consistent appearance, hover state, tooltip, and accessible name. Do not add standalone `Close` buttons in footers or action bars on existing or new windows/dialogs; preserve meaningful functional action buttons (`Save`, `Apply`, `Cancel`, `Discard`, `Later`, `Retry`, `OK`).
- **Slider Implementation Rules**: Reuse existing `SettingSliderRow` and `SliderDebounce` infrastructure—use `SliderDebounce.DraftValueChanged` for immediate UI synchronization and committed `ValueChanged` for hardware application and persistence without duplicating debounce logic per window. Verify draft updates, commit behavior, rapid adjustments, and final-value application with regression tests whenever creating or modifying sliders.

## Localization

- Use RESX and LocalizationService exclusively.
- Maintain all six supported languages.
- Use stable semantic keys and preserve technical abbreviations.
- Keep diagnostics in English.
- See PreySense.Frontend/Localization/README.md.

## Validation

- Validation should be proportional to the change:
  - Labels, icons, colors: build and visual inspection
  - Shared UI controls: focused tests
  - Configuration changes: relevant persistence tests
  - Hardware logic: targeted hardware and regression tests
  - Major architecture changes: appropriate performance and regression tests
  - Final release: full test suite, portable publish and smoke test
- Batch edits. Run `--filter` targeted tests during development and `dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --blame-hang-timeout 15s` after integration; do not repeat full audits or benchmarks for unrelated edits.
- **Test Categories & Isolation**: Use `[TestCategory("UI")]` for WPF window/control tests, `[TestCategory("Hardware")]` for opt-in physical hardware tests, and `[DoNotParallelize]` for tests mutating process-wide singletons (`ConfigurationService.Instance`, `UpdateCheckService`).
- **WPF Test Lifecycle**: Use `WpfTestApplication.Invoke` for lightweight WPF element tests and isolate full `PreySense.Frontend.App` resource tests in child `dotnet vstest` processes. Guard production UI/modal/dispatcher calls with `Application.Current is App` and `ReferenceEquals(_dispatcher, app.Dispatcher)`, and always dispose `MainViewModel` and close windows in `finally`.
- Use `.\test_tools\Run.ps1 -SmokeTest` for lightweight, non-disruptive default smoke verification (without repeated visible window flashing or capturing every window); use `-Full` only when full interactive/visible-window navigation and lifecycle verification is required.
- Use the unified screenshot runner (`.\test_tools\Capture-Screenshots.ps1`) for application screenshots, keeping non-disruptive defaults (background `PrintWindow` (`PW_RENDERFULLCONTENT`) with `PREYSENSE_CAPTURE_SESSION=1` and a `WinSta0\Default` desktop bridge without stealing focus, moving the mouse, or disrupting the user's desktop; optional `-AllowForegroundFallback` only if live DWM Glass backdrop blur is required). Do not rediscover UI navigation, write temporary capture scripts or manually manipulate the desktop when an existing capture scenario is available. If a scenario fails, fix the reusable tooling rather than creating a one-off workaround.
- Use the shared process-management helper in `test_tools/` for builds, screenshots, and smoke tests: never modify or delete anything under `D:\Applications\PreySense`, automatically detect and gracefully close running PreySense instances when needed (waiting for shutdown and hardware restoration; force-kill only as a last resort), reuse an existing instance when appropriate or launch the dev executable, and freely modify/reset dev configurations without restoring the previous app session (hardware restoration remains required).
- Use test_tools/UiAutomation.ps1 for elevated runtime verification.
- Distinguish fixture, automated and live hardware results.
- Never claim unperformed tests passed.

## Release

- Use the preysense-release-writing skill.
- Describe changes relative to the last public release, not intermediate development work.
- Do not publish without explicit authorization.
