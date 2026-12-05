# Upcoming

## Published

- [v3.3.6.5 — NVIDIA Telemetry, GPU Power Control & Display Reliability](https://github.com/hammadzaigham/PreySense/releases/tag/v3.3.6.5) is the current published baseline (`8fc1c64544e60f16da6f16879f16daf7ae5e325c`). The release tag and `PreySense.exe` asset remain immutable (`SHA-256` `12907500e97578562018f4f815c7c5a91edc2773e3ab52c8b1760f3722338d1d`). Release verification: **1,621** Release tests passed, **0** failed (`release-tests.trx`).

## Queued for the next functional release

- Dead-code cleanup from `cleanup/dead-code-audit` @ `0eec167` (merged to `main` after verification; **no** interim release):
  - Removed unused DisplayAdapter telemetry chain, dead ViewModel properties (`BatteryStateText`, `SelectedGameEnabled`/`ModeName`, `GpuClockMhz`), unused `NvidiaGpuControl.Metrics.ClockMhz`, and **67** unused RESX keys across all six locales with matching `Strings.Designer.cs` regeneration.
  - Localization audit: **610** keys identical across `en` / `zh-CN` / `hi-IN` / `es-ES` / `fr-FR` / `tr-TR`; Designer matches regenerated output; no remaining references to removed keys; LocalizationTests and runtime language switching covered.
  - Post-cleanup verification: prior cleanup suite **1,619** passed / **0** failed; targeted localization + configuration + telemetry regressions **229** passed / **3** Hardware-gated skipped; non-Hardware regression suite **1,619** passed / **0** failed; elevated live hardware control **4** passed (`IntegratedFanControl` sanity, adapter power limit read/apply/restore, GPU/display smoke, GPU power-state latency) / **2** skipped (scenario-gated); packaged single-file `PreySense.exe` started successfully (`3.3.6.5+0eec167…`).
- Do not run further dead-code cleanup passes before that release.

## Maintenance priorities

- Reproducible bugs, practical usability improvements, evidence-based hardware compatibility and community contributions.
- Keep current fan and power controls simple; do not reopen completed performance or firmware audits without a concrete issue.
- Continue model-specific community validation using the existing diagnostic packages. Keep unverified write capabilities gated.
- Use the verified local release workflow and keep screenshots and documentation current.

For existing research, use [engineering references](../engineering-references.md), [fan maximum evidence](../fan-maximum-evidence.md), [telemetry provider benchmarks](../telemetry-provider-benchmarks-elevated.md) and [diagnostic distribution](../diagnostic-distribution.md). Historical investigations are evidence, not an active task queue.
