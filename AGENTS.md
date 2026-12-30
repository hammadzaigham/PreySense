# PreySense — Agent Instructions

## Baseline & Coordination

- **Current baseline:** **v4.0.0.9** native Rust workspace at repo root (`crates/`; C# v3.4.8.5 is in Git history; Probe **v1.3.4** in [Acer-Firmware-Archive](https://github.com/hammadzaigham/Acer-Firmware-Archive)); see [parity-ledger.md](docs/rust/parity-ledger.md) and [APP MAP.md](APP%20MAP.md).
- **Open issues:** Keep **#184** open unless explicitly resolved and verified. (#93, #94, #95, #99, and #101 are closed on GitHub.)
- Prioritize correctness, reliability, responsiveness, and the approved architecture (unified fan orchestration + thin adapters, centralized hardware profiles, 3-state capabilities: `Available`, `Unavailable`, `TemporarilyInaccessible`, build-time shared definitions with Probe).
- Avoid speculative features, unrequested UI redesigns, micro-optimizations, or broad dead-code passes.
- Consult `docs/engineering-references.md` before repeating prior research. Inspect branch/worktree before editing; keep shared-file ownership single-writer and preserve other agents' work.
- Remove obsolete code and dev-only compatibility. Commit with the owner's Git identity; never add AI branding or `Co-authored-by` trailers.

### Subagent execution policy — Investigate and fix in the same pass

- Do not delegate read-only audits, review-only assignments, or tasks that merely produce lists of potential improvements.
- Every implementation subagent must:
  1. Investigate its assigned scope.
  2. Identify and reproduce bugs, inefficiencies, unnecessary complexity, and UX deficiencies.
  3. Establish the root cause.
  4. Directly implement appropriate fixes and improvements.
  5. Run relevant tests and runtime verification.
  6. Review its own changes and resolve regressions.
  7. Return the implemented changes, evidence, and any remaining blockers.
- Grant subagents write access within disjoint assigned scopes. They should proactively fix additional confirmed issues encountered within those scopes rather than merely reporting them.
- Do not waste quota by assigning one agent to discover an issue and another to implement a straightforward fix the original agent could have completed.
- Use independent review agents for final verification. If a reviewer identifies a confirmed defect, authorize it to fix and verify the defect directly within an isolated scope.
- The orchestrator coordinates file ownership, prevents conflicting edits, integrates changes, and performs final verification.
- Default assignment: `investigate -> implement -> test -> verify -> deliver`.
- Read-only investigation is reserved for genuinely unsafe operations, hardware-sensitive checks, or situations blocked by missing information or authorization.

## Architecture & Performance

- **Layering:** Core owns hardware, telemetry, capability contracts, fan orchestration, and config. App/UI (`preysense-app`, `preysense-ui`) own native Direct2D views, controls, and coordination. Overlay (`preysense-overlay`) owns native click-through metrics rendering. Preserve game-session restoration and capability checks.
- **UI thread:** Never block the UI thread (`Thread.Sleep`, synchronous WMI/driver/file/image/network calls, or waiting on `schtasks.exe`). Move writes onto `runtime.transaction(...)` / background workers, use optimistic updates with revision guards and rollback on error, prevent stale overwrites, and serialize hardware calls via existing coordination.
- **Efficiency & rendering:** Reuse demand-driven telemetry and cached readings; don't add polling loops or wake the dGPU unnecessarily (check passive power state before NVIDIA calls; one-time startup capability wake is gated to non-disabled NVIDIA adapters). Virtualize large lists, decode images at display size, debounce sliders, dispose owners, and avoid hot-path allocations.
- **Hardware safety:** Never write hardware during UI init, rendering, or property getters. Skip redundant writes when the target is already applied. Never trade correctness for speed.

## Cross-Model Hardware Qualification

- Whenever changing hardware control, telemetry, discovery, safety, or recovery for one model, check every compatible firmware family in `docs/hardware/compatibility-inventory.json`, `compatibility-matrix.md`, and `equivalence-evidence.md` in the same pass, and record the outcome.
- Reuse shared code where handler semantics match (not from chip ID or register address alone). Keep distinct protocols separate (e.g., direct EFN vs. native-table Software).
- When firmware evidence fully establishes identity, layout, offsets, encoding, stage semantics, ownership, readback, and safe rollback/restoration, implement full native EC writes in the same pass without requiring a prior live probe.
- Require verified ownership, applied readback, safe ordering, partial-write recovery, and factory restoration for new/changed writers. Never perform speculative EC writes, treat out-of-range ERAM bytes (e.g., Panther Lake `1536/4096`) as valid power readings, add a Keep dGPU Awake toggle, or change NVIDIA/NVAPI/PCF/DDS lifetimes without evidence.

## Configuration & Logging

- **Config:** Use `ConfigurationStore` and one `preysense.json` beside `PreySense.exe` (atomic writes, coalesced updates, DPAPI-protected credentials, no extra DBs/secrets/theme files). Current native schema is **SchemaVersion 5** (reject missing/older/future schemas without modifying them; silently ignore unknown keys).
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

- Use `locales/Strings*.resx` + `preysense-i18n` compile-time tables exclusively across all 7 languages (`en-US`, `zh-CN`, `zh-TW`, `hi-IN`, `es-ES`, `fr-FR`, `tr-TR`). Stable semantic keys, keep technical abbreviations, keep diagnostics in English. See [locales/README.md](locales/README.md).

## Validation, Screenshots & Release

- **Build wrapper & PowerShell:** On Windows PowerShell, run Cargo via `powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "<args>"` (loads MSVC x64 env automatically). PowerShell 5.1 does not support `&&` / `||` (use `;` and check `$LASTEXITCODE`). When launching unsigned local `target\release\PreySense.exe` via `Start-Process` or `Measure-PreySensePerf.ps1`, set `$env:SEE_MASK_NOZONECHECKS = "1"` (and `Unblock-File -Path <exe>`) first so Windows does not stall on the "Open File - Security Warning" dialog.
- **Proportional validation:** Cosmetic → Release build; Functional → targeted crate/test filter; Hardware → hardware validation; Major → `cargo clippy --workspace --locked --all-targets -- -D warnings` + `cargo test --workspace --locked` + `--selftest --simulate=phn16s-71` smoke test; Docs → no rebuild. Never claim unrun tests passed.
- **Artifacts & screenshots:** Put transient work in ignored `.artifacts/dev/`. Screenshots must be genuine PNG captures from the current build using a disposable config (no dummy launches, no personal data/paths, restore original running app). Inspect every PNG before updating READMEs; preserve historical `pics/` and tags.
- **Releases:** Use `preysense-release-writing` skill. Bump `APP_VERSION` / `APP_FILE_VERSION` in `crates/preysense-defs/src/lib.rs` (3-part regular, nonzero 4th part hotfix; 4-part Win32 metadata). Heading `# PreySense v{version} - {Key Improvements}` as release title (omitted from body). Build Release with `PREYSENSE_GIT_SHA=<full-40-char-sha>` and publish `PreySense.exe` only via `tools/Publish-Release.ps1`. Diagnostics/Probe belong in `Acer-Firmware-Archive` (`docs/diagnostic-distribution.md`). Never publish or tag without explicit authorization.
