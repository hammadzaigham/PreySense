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

For existing research, use [engineering references](../engineering-references.md), [fan maximum evidence](../fan-maximum-evidence.md), [telemetry provider benchmarks](../telemetry-provider-benchmarks-elevated.md) and [diagnostic distribution](../diagnostic-distribution.md). Historical investigations are evidence, not an active task queue.
