# PreySense — Agent Instructions

## Engineering

- Follow reference-driven-development for substantial changes. Consult docs/engineering-references.md before researching again.
- Prefer simple native implementations, existing services and proven upstream techniques.
- Use relevant skills and subagents selectively.
- Preserve other agents' work and coordinate shared-file ownership.
- Remove obsolete code and development-only compatibility. Base migration requirements on publicly released versions.

## Architecture

- Core owns hardware, telemetry and configuration.
- Frontend owns WPF views, view models and shared controls.
- Overlay owns native performance rendering.
- Keep hardware operations outside rendering and property getters.
- Use demand-driven telemetry, deterministic cleanup and existing hardware services.
- Preserve game-session restoration and hardware capability checks.

## Configuration

- Use ConfigurationService and one preysense.json beside the executable.
- Preserve atomic persistence, coalesced writes and DPAPI-protected credentials.
- No separate databases, secrets files, custom themes or redundant configuration systems.
- See docs/configuration_json.md for the current schema and supported upgrade baseline.

## UI

- Read DESIGN.md before UI changes.
- Reuse shared controls, semantic theme resources, Lucide icons and Motion.
- Preserve native window lifecycle, dynamic sizing and keyboard/controller accessibility.
- Use existing UiDebouncer for hardware writes.
- Keep the approved Games, Game Launcher and Game Tuning behavior.
- Do not reintroduce Xbox Game Bar widgets or IPC.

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
- Batch edits. Run targeted tests as needed and the full Release suite after integration.
- Use test_tools/UiAutomation.ps1 for elevated runtime verification.
- Distinguish fixture, automated and live hardware results.
- Never claim unperformed tests passed.
- Preserve production configuration when publishing validation builds.

## Release

- Use the preysense-release-writing skill.
- Describe changes relative to the last public release, not intermediate development work.
- Do not publish without explicit authorization.
