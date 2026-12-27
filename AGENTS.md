# PreySense — Agent Instructions

## Baseline & Coordination

- **Current baseline:** **v3.4.8.4** (Probe **v1.3.4** in [Acer-Firmware-Archive](https://github.com/hammadzaigham/Acer-Firmware-Archive)); see `docs/releases/upcoming.md`.
- **Open issues:** Keep #93, #94, #95, and #101 open unless explicitly resolved and verified. (#99 is closed.)
- Prioritize correctness, reliability, responsiveness, and the approved architecture (unified fan orchestration + thin adapters, centralized hardware profiles, 3-state capabilities: `Available`, `Unavailable`, `TemporarilyInaccessible`, build-time shared definitions with Probe).
- Avoid speculative features, unrequested UI redesigns, micro-optimizations, or broad dead-code passes.
- Consult `docs/engineering-references.md` before repeating prior research. Inspect branch/worktree before editing; keep shared-file ownership single-writer and preserve other agents' work.
- Remove obsolete code and dev-only compatibility. Commit with the owner's Git identity; never add AI branding or `Co-authored-by` trailers.

## Architecture & Performance

- **Layering:** Core owns hardware, telemetry, capability contracts, fan orchestration, and config. Frontend owns WPF views/ViewModels/controls. Overlay owns native metrics rendering. Preserve game-session restoration and capability checks.
- **UI thread:** Never block the UI thread (`Thread.Sleep`, `.Wait()`, `.Result`). Move blocking hardware/file/image/network work off it; marshal minimal `Dispatcher` updates, support cancellation, prevent stale overwrites, and serialize hardware calls via existing coordination.
- **Efficiency & rendering:** Reuse demand-driven telemetry and cached readings; don't add polling loops or wake the dGPU unnecessarily (check passive power state before NVIDIA calls). Virtualize large lists, decode images at display size, debounce inputs (`UiDebouncer`), dispose owners, and avoid hot-path allocations.
- **Hardware safety:** Never write hardware during UI init, rendering, or property getters. Skip redundant writes when the target is already applied. Never trade correctness for speed.

## Cross-Model Hardware Qualification

- Whenever changing hardware control, telemetry, discovery, safety, or recovery for one model, check every compatible firmware family in `docs/hardware/compatibility-inventory.json`, `compatibility-matrix.md`, and `equivalence-evidence.md` in the same pass, and record the outcome.
- Reuse shared code where handler semantics match (not from chip ID or register address alone). Keep distinct protocols separate (e.g., direct EFN vs. native-table Software).
- When firmware evidence fully establishes identity, layout, offsets, encoding, stage semantics, ownership, readback, and safe rollback/restoration, implement native support in the same pass.
- Require verified ownership, applied readback, safe ordering, partial-write recovery, and factory restoration for new/changed writers. Never perform speculative EC writes, treat out-of-range ERAM bytes (e.g., Panther Lake `1536/4096`) as valid power readings, add a Keep dGPU Awake toggle, or change NVIDIA/NVAPI/PCF/DDS lifetimes without evidence.

## Configuration & Logging

- **Config:** Use `ConfigurationService` and one `preysense.json` beside `PreySense.exe` (atomic writes, coalesced updates, DPAPI-protected credentials, no extra DBs/secrets/theme files). Minimum baseline is **SchemaVersion 4 / v3.3.3**; reject missing/older/future schemas without modifying them.
- **Limits:** User PL1/PL2 are independently configurable 5–250 W (normalize >250 W on load; never clamp measured/factory values). Unknown overlay themes fall back to `MatchApplication`. Editable app palette lives in `General.CustomTheme`. See `docs/configuration_json.md`.
- **Battery Calibration:** `SetBatteryHealthControl(1, 2, 1/0, [0,0,0,0,0])`, gated by `uFunctionList & 0x02` and AC power, serialized with `BatteryControl`, without mutating `Battery.ChargeLimitEnabled`.
- **Logging:** Single bounded `preysense.log` beside `PreySense.exe` (LocalAppData fallback only if unwritable; 20 MB cap trimmed to ~10 MB, no rotations or `logs/` dir). Use `AppLogger` for meaningful events only—never polls/ticks/raw input/frames. Gate `Debug` formatting behind `IsDebugEnabled` or `Func<string>`. Never log secrets, tokens, serials, device IDs, or personal paths.

## UI & Cooling Contracts

- Read `DESIGN.md` before UI changes. Reuse shared controls, semantic theme resources, Lucide icons, Motion, and `WindowTitleBar` top-right `X` (no standalone footer `Close` buttons). Keep at most one primary feature subwindow open at a time, synchronized with Dashboard visibility via `MainWindow`.
- **Display targeting:** Manual refresh rate works on active internal/external displays (default to built-in panel; revalidate identity/CCD before writes; disable ambiguous/shared-source writes). Auto AC/battery refresh and DDS restoration target only the verified built-in panel. External support is manual refresh rate only.
- **Tray:** Exactly two menu items (**PreySense** shows/activates Dashboard; **Quit** exits cleanly). Clicking the tray icon always shows/activates (never hides). No Xbox Game Bar widgets or IPC.
- **Sliders & shared UI:** Reuse `SettingSliderRow` + `SliderDebounce` (`DraftValueChanged` for UI, `ValueChanged` for hardware/persistence) with regression tests. Keep Games / Game Launcher / Game Configuration / Game Tuning aligned via shared components and the 2:3 portrait artwork pipeline.
- **Cooling:** Every fan accepts 0 RPM requests (no artificial min RPM clamps). CPU/GPU fans stay coupled through shared thermal stages (no independent curves/fan-stop). No WMI fan-percentage fallback. Software curves allow distinct non-zero-anchored points with linear interpolation, hysteresis, and decrease delay. On verified PHN16S-71 EC 1.08, Firmware has Stage 0 lead-in, Stages 1–10 editable, and Stage 11 terminal (0-to-factory independent CPU/GPU ceilings in Advanced Stage Editor only on qualified firmware; structural terminal fields protected). Preserve Hybrid factory terminal record, OEM Max ownership/restoration, and zero-speculation safeguards.

## Localization

- Use RESX + `LocalizationService` exclusively across all 7 languages (`en-US`, `zh-CN`, `zh-TW`, `hi-IN`, `es-ES`, `fr-FR`, `tr-TR`). Stable semantic keys, keep technical abbreviations, keep diagnostics in English. See `PreySense.Frontend/Localization/README.md`.

## Validation, Screenshots & Release

- **Proportional validation:** Cosmetic → Release build; Functional → targeted `--filter` tests; Hardware → hardware validation; Major → `dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --blame-hang-timeout 15s` + smoke test; Docs → no rebuild. Use `[TestCategory("UI")]`, `[TestCategory("Hardware")]`, `[DoNotParallelize]` for singleton tests, `WpfTestApplication.Invoke`, and isolate full `App` tests in child `dotnet vstest`. Use `tools/ui/UiAutomation.ps1` for live UI checks. Never claim unrun tests passed.
- **Artifacts & screenshots:** Put transient work in ignored `.artifacts/dev/`. Screenshots must be genuine PNG captures from the current build using a disposable config (no dummy launches, no personal data/paths, restore original running app). Inspect every PNG before updating READMEs; preserve historical `pics/` and tags.
- **Releases:** Use `preysense-release-writing` skill. 3-part versions for regular releases, nonzero 4th part for hotfixes; 4-part assembly/file metadata. Heading `# PreySense v{version} - {Key Improvements}` as release title (omitted from body). Prefer local publication of `PreySense.exe` only; verify SHA, version, metadata, and checksums. Diagnostics/Probe belong in `Acer-Firmware-Archive` (`docs/diagnostic-distribution.md`). Never publish or tag without explicit authorization.
