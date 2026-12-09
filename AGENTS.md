# PreySense — Agent Instructions

## Engineering

- **Maintenance & approved architecture consolidation:** Prioritize correctness, reliability, working functionality, and consistent UI/responsiveness alongside the maintainer-approved architecture consolidation (unified fan orchestration/adapters, centralized hardware profiles, 3-state runtime capability model, build-time PreySense/Probe shared definitions, and capability-first subsystem interfaces). Avoid speculative features, unrequested UI redesigns, 1–2% micro-optimizations, or broad dead-code cleanup passes without a concrete defect or consolidation goal. Keep issues #93, #94, #95, and #101 open unless explicitly resolved and verified. Issue #99 is closed.
- **Public baseline:** Published **v3.3.6.7** (and Probe **v1.3.1** from `e43f5b5`), with the Graphite UI (`e207bb2`) preserved; see `docs/releases/upcoming.md`.
- **Agent coordination & ownership:** Inspect the latest public release and current branch/worktree before editing; use isolated worktrees for concurrent agents. Assign one primary owner per shared file group and one release owner. Hardware-specific register investigation and physical validation run separately from shared architecture edits; keep independent review focused on safety and regression risks. Use a single agent by default; delegate only independent, bounded tasks and integrate their results before validation.

- Follow reference-driven-development for substantial changes. Consult docs/engineering-references.md before researching again.
- Prefer simple native implementations, existing services and proven upstream techniques.
- Use relevant skills and subagents selectively.
- Preserve other agents' work and coordinate shared-file ownership.
- Remove obsolete code and development-only compatibility. Base migration requirements on publicly released versions.
- Commit with the repository owner's configured Git identity; never add automated AI-agent branding or co-author trailers (`Co-authored-by`, `Made-with`, etc.) in owner-directed commits.

## Architecture

- Core owns hardware, telemetry, capability contracts, fan orchestration, and configuration.
- Frontend owns WPF views, view models and shared controls.
- Overlay owns native performance rendering.
- Preserve game-session restoration and hardware capability checks.
- **Approved architecture goals:**
  - **Unified fan architecture:** One shared orchestration layer (snapshot, apply, ownership, readback, rollback, restoration) paired with thin hardware-specific adapters owning register addresses, table encodings, bitfields, write sequences, and readback decoding.
  - **Centralized hardware profiles:** Register new hardware support centrally (identity, profile, adapter where needed, tests, and evidence) instead of scattering model checks across ViewModels, UI, and unrelated services.
  - **Capability-driven architecture:** Use three runtime capability states (`Available`, `Unavailable`, `TemporarilyInaccessible`), keeping runtime availability, hardware/interface support, and write qualification/evidence strictly separate.
  - **Shared hardware definitions:** Share build-time definitions (PCI IDs, EC families, register layouts, hardware identities, capability metadata) between PreySense and PreySense Diagnostics (Probe) without introducing runtime dependencies from Probe to PreySense.
  - **Cross-subsystem consistency:** Apply capability-first interfaces to ACTP, ERAM, Lighting, Hotkeys, MCHBAR, Telemetry, and GPU power management without forcing distinct hardware protocols into identical implementations.

## Performance and Responsiveness

- **Telemetry provider selection**: Reuse demand-driven snapshots and existing hardware coordination before adding a read or polling loop. Compare verified providers on the target firmware for accuracy, average and P95 latency, contention, CPU cost, and device wakeups. Prefer the lowest-overhead provider that preserves semantics and a reliable fallback. Check GPU power state through a passive source before querying NVIDIA APIs and keep hardware reads off the UI thread.

- **Threading & Async**: Keep the UI thread for UI and lightweight state only; move blocking hardware, file, image, discovery and network work off it. Use native async I/O (`Task.Run` only for blocking sync or CPU-bound work) and never block the UI thread (`Thread.Sleep`, `.Wait()`, `.Result`). Batch and marshal only necessary `Dispatcher` updates, respect WPF thread affinity and freeze transferable `Freezable`s. Support cancellation for superseded/abandoned operations, prevent overlapping background work or stale results overwriting newer state, and serialize hardware operations via existing coordination.
- **Resource Efficiency**: Prefer event-driven updates over polling, keep telemetry demand-driven, stop unnecessary background work when hidden and avoid waking the dGPU unnecessarily. Reuse existing hardware readings/cached results, debounce frequent input/config changes (e.g., `UiDebouncer`), bound caches/queues/tasks, and dispose resources and unsubscribe handlers on owner disposal. Avoid hot-path allocations, unnecessary LINQ materialization and repeated computation; do not add dependencies for functionality covered by existing infrastructure.
- **WPF Rendering & UI**: Use UI virtualization for large collections, display-sized image decoding, and incremental updates with targeted property-change notifications rather than rebuilding visual trees or collections. Avoid redundant `Measure`, `UpdateLayout` or forced rendering; animate `RenderTransform`/`Opacity` instead of layout properties, respect reduced motion, defer nonessential window initialization and reuse shared controls, styles and resources.
- **Hardware Operations**: Never write hardware during UI initialization, rendering or property getters; skip redundant writes when the effective value is already applied. Preserve operation ordering, capability checks and failure recovery; do not increase polling frequency without demonstrated need, and never trade hardware correctness for marginal speed.
- **Optimization**: Prevent regressions during normal development, prefer simple maintainable solutions, and optimize demonstrated bottlenecks with before/after measurement for substantial changes.

## Cross-model hardware qualification

- **Mandatory cross-family review:** Whenever a hardware-control, telemetry, discovery, safety or recovery mechanism is added or improved for one model, evaluate the same improvement across every known compatible firmware family and affected backend during the same development pass. This applies to fan control, EC/MMIO, CPU/GPU tuning, adapter power, charging, display and lighting; do not restrict a generally useful improvement to the first reporting model by default.
- Consult `docs/hardware/compatibility-inventory.json`, `compatibility-matrix.md`, `equivalence-evidence.md` and existing firmware/physical evidence. Compare operation-specific handler semantics, address mapping, mode/ownership flags, cached and applied values, selector/layout differences, reload behavior and safe restoration. Identical chip IDs, register addresses or raw instruction-reference counts alone do not establish equivalence.
- Reuse a shared implementation and capability descriptors wherever equivalence is established; enable the improvement for all qualified variants in the same pass. Preserve family-specific mechanisms where necessary (e.g. direct EFN Hybrid versus native-table Software). For new or changed writers require verified ownership, applied-value readback, safe ordering, partial-write recovery and factory restoration as applicable. Use cached-request staging only where supported by verified firmware semantics. Keep recurring hardware actuation low-latency and avoid recurring WMI/SMI calls where a verified native alternative exists.
- **Firmware evidence → native implementation:** Whenever sufficient firmware evidence establishes (1) hardware identity, (2) fan-table address and layout, (3) record size and count, (4) field offsets and encoding, (5) CPU/GPU stage semantics, (6) selector and ownership behavior, (7) write ordering and applied-value readback, and (8) safe rollback and factory restoration, implement native fan-table support in the same development pass. Do not leave decoded and qualified tables dormant as research-only functionality, and do not wait for an arbitrary number of reporter confirmations or individual retail laptop tests when firmware evidence and demonstrated equivalence establish behavior.
- Qualify capabilities independently. Keep an unresolved operation gated without disabling other verified capabilities. Reuse adequate prior physical evidence plus demonstrated firmware/handler equivalence; do not require redundant physical tests for each retail model. Physical validation is required only where a material uncertainty remains. Never enable an unsafe or unverified write just to achieve feature parity.
- **Power/EC & dGPU guardrails:** Prefer native control over WMI workarounds and decode firmware layouts instead of guessing. Do not perform speculative EC writes, do not silently interpret uncalibrated/out-of-range ERAM bytes (e.g., Panther Lake `1536/4096`) as valid power measurements, do not add a Keep dGPU Awake toggle or automatic dashboard hiding, and do not change NVIDIA/NVAPI/PCF/DDS resource lifetimes without evidence.
- Record the cross-family outcome in the relevant compatibility inventory, matrix, evidence or change notes: families checked, improvements shared, existing equivalent behavior, intentionally incompatible mechanisms, and unresolved blockers with the required next evidence. A model-specific fix is not complete until this review is done. Do not turn it into another broad audit, speculative refactor or unnecessary release delay.

## Configuration

- SchemaVersion 4 / public v3.3.3 is the minimum supported upgrade baseline. Reject missing, older and future schemas without modifying their files; preserve current valid settings and required same-schema normalization. Do not reintroduce historical migrations or remove real hardware fallbacks and recovery paths.
- User PL1 and PL2 requests are independently configurable from 5–250 W; normalize saved requests above 250 W, preserve nullable inheritance, and never clamp measured hardware or captured factory calibration to the user-input envelope. Factory Reset restores verified factory state. Unknown overlay themes use Match Application.
- Battery Calibration uses the verified Acer `SetBatteryHealthControl(1, 2, 1/0, [0, 0, 0, 0, 0])` contract gated by `GetBatteryHealthControlStatus.uFunctionList & 0x02` and AC power, serialized with `BatteryControl`, without mutating saved `Battery.ChargeLimitEnabled`.

- Use ConfigurationService and one preysense.json beside the executable.
- Preserve atomic persistence, coalesced writes and DPAPI-protected credentials.
- No separate databases, secrets files, executable theme files or redundant configuration systems. The maintainer-approved editable application palette is stored in General.CustomTheme; keep overlay themes independent.
- See docs/configuration_json.md for the current schema and supported upgrade baseline.

## Logging

- Maintain a single bounded `preysense.log` alongside `PreySense.exe` (LocalAppData fallback only when the portable directory is not writable; 20 MB cap, trimming the oldest entries to ~10 MB on the background writer without rotation backups or a `logs` subdirectory).
- Log meaningful lifecycle, hardware, game-session, update, and error events only; never log continuous telemetry ticks, polls, raw input, or frame loops.
- Keep logging asynchronous, bounded, and lightweight via `AppLogger`; gate verbose `Debug` formatting behind `AppLogger.IsDebugEnabled` or `AppLogger.Debug(Func<string>)`.
- Include error codes and concise context on failure; do not silently swallow unexpected exceptions or duplicate logs across layers.
- Never log credentials, tokens, API keys, serial numbers, unique device IDs, or personal paths.

## UI

- **Display targeting:** PreySense may enumerate internal and external displays and change the refresh rate of the active display selected in the Dashboard. Default to the built-in panel when it is identifiable and active. Bind manual preview and revert to the same monitor identity and validated CCD source/target, and revalidate before every write. Disable ambiguous or shared-source writes and never redirect a pending operation after a topology change. Automatic AC/battery refresh policy and DDS refresh restoration target only the verified built-in panel. Skip those operations when the panel is ineligible, regardless of the selected or primary display. External support is limited to manual refresh rate; do not add resolution, HDR, brightness, display arrangement, or external automation controls. Keep hidden Dashboard monitor and refresh bindings synchronized through the visibility-aware presentation path.

- Read DESIGN.md before UI changes.
- Reuse shared controls, semantic theme resources, Lucide icons and Motion.
- Preserve native window lifecycle, dynamic sizing and keyboard/controller accessibility.
- Synchronize Dashboard and active primary feature subwindow visibility centrally via `MainWindow` (at most one primary feature subwindow open at a time; hiding/minimizing the Dashboard hides the active subwindow without discarding unsaved edits and restoring the Dashboard restores it; closing a subwindow independently never closes the Dashboard; native metrics overlay remains independent).
- Use existing UiDebouncer for hardware writes.
- Keep the approved Games, Game Launcher and Game Tuning behavior.
- **System tray scope:** The tray menu has exactly two actions: **PreySense** shows and activates the Dashboard, and **Quit** gracefully shuts down the application. Mouse and keyboard activation of the tray icon always show and activate the Dashboard (never toggle it hidden). Do not add metric icons, feature shortcuts, nested menus or duplicate controls. Expose new functionality through the existing Dashboard or relevant feature window.
- **Shared Interface Convention**: Related interfaces (e.g., Games, Game Launcher, Game Configuration, Game Tuning) must share reusable components, semantic resources, artwork resolvers (canonical 2:3 portrait pipeline), and interaction conventions. Changes to one representation must be evaluated across every related interface to prevent design drift.
- Do not reintroduce Xbox Game Bar widgets or IPC.
- **Window Closing and Dismissal**: Use the existing top-right `X` (`WindowTitleBar`) as the single close/dismiss control on dialogs, popups, and secondary windows, with consistent appearance, hover state, tooltip, and accessible name. Do not add standalone `Close` buttons in footers or action bars on existing or new windows/dialogs; preserve meaningful functional action buttons (`Save`, `Apply`, `Cancel`, `Discard`, `Later`, `Retry`, `OK`).
- **Slider Implementation Rules**: Reuse existing `SettingSliderRow` and `SliderDebounce` infrastructure—use `SliderDebounce.DraftValueChanged` for immediate UI synchronization and committed `ValueChanged` for hardware application and persistence without duplicating debounce logic per window. Verify draft updates, commit behavior, rapid adjustments, and final-value application with regression tests whenever creating or modifying sliders.

## Cooling contracts

- **Universal coupled-fan & zero-RPM policy:** Every fan supports a zero-RPM request; do not add artificial minimum RPM restrictions or redundant 0-RPM capability distinctions. CPU and GPU fans remain coupled through their shared thermal-stage progression; do not promise or implement independent CPU/GPU temperature curves or independent fan-stop behavior. Preserve distinct CPU/GPU RPM targets or ceilings only where the actual firmware layout supports them. Do not use or reintroduce WMI percentage-based fan fallback.
- Software curves accept every valid distinct temperature point; the first point is not anchored to zero and uses its configured demand below its temperature. Keep linear interpolation, shared cooling demand, hysteresis and decrease delay. Zero is optional; retain valid saved independent legacy curves supported by the current schema.
- On verified PHN16S-71 EC 1.08, Firmware has Stage 0 lead-in, normal Stages 1–10, and terminal Stage 11. Stage 0 is a non-deletable vertical-only graph handle at the left edge; its temperature fields follow existing firmware permissions. Normal enabled stages are editable points. Stage 11 is not a graph point: display all 12 records in the Advanced Stage Editor and allow independent 0-to-factory CPU/GPU ceilings only on qualified firmware. Keep structural terminal fields protected and normal targets within their ceiling; graph axis remains factory-based. Respect model-specific layouts.
- Keep Software Hybrid's factory terminal record and OEM Max's exact factory verification/restoration and ownership checks. Do not overwrite unowned tables, bypass EC safeguards, or implement raw PWM overrides. Live evidence confirms both fans already reach full PWM on the primary model. Preserve verified transports, thermal safeguards, safe write ordering, rollback, and restoration.
- Do not add calibration menus, redundant graphs, overlays or additional feedback loops without evidence of a user need.

## Localization

- Use RESX and LocalizationService exclusively.
- Maintain all six supported languages.
- Use stable semantic keys and preserve technical abbreviations.
- Keep diagnostics in English.
- See PreySense.Frontend/Localization/README.md.

## Validation

- Validate in proportion to the change:
  - Cosmetic changes: successful production build.
  - Functional changes: targeted tests for affected behavior.
  - Hardware changes: relevant hardware validation.
  - Major changes: full regression testing and appropriate smoke testing.
  - Documentation changes: no application rebuild.
- Batch edits and use `--filter` for targeted tests. For major changes run `dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --blame-hang-timeout 15s`. Reuse evidence for unchanged functionality.
- **Test Categories & Isolation**: Use `[TestCategory("UI")]` for WPF window/control tests, `[TestCategory("Hardware")]` for opt-in physical hardware tests, and `[DoNotParallelize]` for tests mutating process-wide singletons (`ConfigurationService.Instance`, `UpdateCheckService`).
- **WPF Test Lifecycle**: Use `WpfTestApplication.Invoke` for lightweight WPF element tests and isolate full `PreySense.Frontend.App` resource tests in child `dotnet vstest` processes. Guard production UI/modal/dispatcher calls with `Application.Current is App` and `ReferenceEquals(_dispatcher, app.Dispatcher)`, and always dispose `MainViewModel` and close windows in `finally`.
- Use `test_tools/UiAutomation.ps1` when elevated runtime verification is warranted. Cosmetic releases require no elevation, shutdown, UAC approval or screenshots.
- Distinguish fixture, automated and live hardware results.
- Never claim unperformed tests passed.
- Preserve production configuration when publishing validation builds.

## Development artifacts and screenshots

- Put transient captures, test builds, reports and benchmarks in ignored `.artifacts/dev/` subdirectories. Keep real research evidence, published pictures and release assets separate. Use the reviewed cleanup tool when available, dry-run first; never clean tracked or uncommitted work, personal configuration, active worktrees or published assets indiscriminately.
- When updating screenshots, use genuine application-window PNG captures from the current build, not generated UI mockups. Prefer sanitized real hardware readings and the maintainer's existing games/artwork; add only isolated demo game entries or mock values for states that cannot be captured safely. Never expose credentials, usernames, paths, identifiers or private settings. Use a disposable copy of the configuration, no actual launches from dummy paths, and restore the original running state.
- The Graphite dashboard hero should show the genuine green battery charging bar and charging status when available (USB-C inlet/contract when actually connected). Capture a full Games library with real cover artwork and six complete covers in the Launcher, plus representative current feature windows. Stage and visually inspect every PNG before updating README links; preserve historical images and release tags.

## Release

- Use the preysense-release-writing skill.
- Use three-component versions for regular releases and a nonzero fourth component for maintenance hotfixes (e.g. `3.3.4.1`). Assembly and file metadata have four components. Treat omitted and zero revisions as equivalent for updates.
- Describe changes relative to the last public release, not intermediate development work.
- Require a descriptive first heading `# PreySense v{version} - {Key Improvements}`; use it as the GitHub release name, without duplicating it in the body. Use reviewed Markdown and verify image links and literal formatting.
- Prefer local publication of the verified production executable. Keep CI independent and the manual build-and-draft path available with optional full testing. Never create a tag while a competing tag-triggered publication path is active.
- Verify the exact source SHA, version, production identity and checksums before publication. Supply test or smoke evidence when obtained and distinguish source-equivalent builds from identical bytes. Verify draft assets before publication. Preserve updater asset names and keep published assets and stable tags intact. Refresh screenshots only when useful.
- Community diagnostics belong in PreySense-Diagnostics; follow docs/diagnostic-distribution.md, preserve existing packages and avoid duplicate comments. Unverified hardware stays gated.
- Do not publish without explicit authorization.
