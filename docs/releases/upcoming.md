# Upcoming

## Published

- [v3.3.6.6 — Maintenance Cleanup & Localization Reliability](https://github.com/hammadzaigham/PreySense/releases/tag/v3.3.6.6) is the current published baseline (`229afaf901d59297b807c650d0de8358abd68c43`). The release tag and `PreySense.exe` asset remain immutable (`SHA-256` `f8477f046f7bd5c8b6ec28c4026584cdf8d7970e42a9997323e8257796969368`). Local validation reused the completed dead-code cleanup evidence (**1,619** non-Hardware tests passed / **0** failed; **4** live hardware validations passed / **2** scenario-gated skipped) plus packaged smoke and updater compatibility tests. GitHub-hosted CI was **not** claimed as passing: its two ACL descriptor test failures reproduce on the published v3.3.6.5 baseline.
- [v3.3.6.5](https://github.com/hammadzaigham/PreySense/releases/tag/v3.3.6.5) remains published and unmodified.

## Maintenance priorities

- Reproducible bugs, practical usability improvements, evidence-based hardware compatibility and community contributions.
- Keep current fan and power controls simple; do not reopen completed performance or firmware audits without a concrete issue.
- Do not perform additional dead-code cleanup passes without a concrete defect.
- Continue model-specific community validation using the existing diagnostic packages. Keep unverified write capabilities gated.
- Use the verified local release workflow and keep screenshots and documentation current.

For existing research, use [engineering references](../engineering-references.md), [fan maximum evidence](../fan-maximum-evidence.md), [telemetry provider benchmarks](../telemetry-provider-benchmarks-elevated.md) and [diagnostic distribution](../diagnostic-distribution.md). Historical investigations are evidence, not an active task queue.
