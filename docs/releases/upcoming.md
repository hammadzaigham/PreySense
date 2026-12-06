# Upcoming

## Published

- [v3.3.6.7 — Game Launcher, ACTP & Lighting Improvements](https://github.com/hammadzaigham/PreySense/releases/tag/v3.3.6.7) is the current published baseline (`77fe17e532addb3cb22bd218623f8e3aff3c45a5`, `SHA-256` `cd5288cdb5fd1e99fff4ee166f69bd087ec9590ddc2abdae5e7798492c168cca`). It includes the full-card Game Launcher hit target, ACTP diagnostics-first probing with retryable soft failures, PH16-73 WAVE->ROWWAVE routing with legacy ROWWAVE restore, AC Adapter status text contrast, semantic updater DACL test comparisons, and related regression coverage. PH16-73 physical WAVE acceptance remains reporter-side confirmation and is not claimed as verified here.
- [v3.3.6.6 — Maintenance Cleanup & Localization Reliability](https://github.com/hammadzaigham/PreySense/releases/tag/v3.3.6.6) remains published and unmodified (`229afaf901d59297b807c650d0de8358abd68c43`, `SHA-256` `f8477f046f7bd5c8b6ec28c4026584cdf8d7970e42a9997323e8257796969368`).

## Maintenance priorities

- Reproducible bugs, practical usability improvements, evidence-based hardware compatibility and community contributions.
- Keep current fan and power controls simple; do not reopen completed performance or firmware audits without a concrete issue.
- Do not perform additional dead-code cleanup passes without a concrete defect.
- Continue model-specific community validation using the existing diagnostic packages. Keep unverified write capabilities gated.
- Use the verified local release workflow and keep screenshots and documentation current.

## Architecture backlog (after PR #109 / #110)

Deferred until current hardware PR integration and Probe 1.3.1 publication finish. Goal: model-specific hardware differences only—not model-specific product policy.

1. Finish redundant fan-capability policy removal (research measurements out of production objects; lead-in zero from factory tables).
2. Centralize native fan hardware-profile registration so a new laptop is mostly a profile, not ViewModel/UI edits.
3. Unify native fan table transaction machinery (snapshot / ownership / restore) across Neo16S, Compass, ZPC and Discovery encodings.
4. Collapse runtime capability states to available / unavailable / temporarily inaccessible; keep research qualification in docs.
5. Share build-time hardware definitions between PreySense and the Probe without a runtime dependency.
6. Audit ACTP, ERAM discovery, lighting and hotkeys for the same capability-first pattern (NBFC-Linux / Linuwu-Sense / CapFrameX as research references; check licenses before any source reuse).

For existing research, use [engineering references](../engineering-references.md), [fan maximum evidence](../fan-maximum-evidence.md), [telemetry provider benchmarks](../telemetry-provider-benchmarks-elevated.md) and [diagnostic distribution](../diagnostic-distribution.md). Historical investigations are evidence, not an active task queue.
