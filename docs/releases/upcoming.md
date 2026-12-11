# Upcoming

## Published

- [v3.4.0.7 — Startup Responsiveness, Glass Accent and Hotkey Customization](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.0.7) is the comparison baseline for v3.4.0.8 (`8b888496d59a0613c284a75a1335257125f101df`, SHA-256 `76642e23ab775dcb28350c92e6c53ef22dfdb370fdf4acfc62ec1c6c164fce79`).
- [v3.3.6.7 — Game Launcher, ACTP & Lighting Improvements](https://github.com/hammadzaigham/PreySense/releases/tag/v3.3.6.7) remains published (`77fe17e532addb3cb22bd218623f8e3aff3c45a5`, SHA-256 `cd5288cdb5fd1e99fff4ee166f69bd087ec9590ddc2abdae5e7798492c168cca`). PH16-73 physical WAVE acceptance remains reporter-side confirmation.
- [v3.3.6.6 — Maintenance Cleanup & Localization Reliability](https://github.com/hammadzaigham/PreySense/releases/tag/v3.3.6.6) remains published and unmodified (`229afaf901d59297b807c650d0de8358abd68c43`, `SHA-256` `f8477f046f7bd5c8b6ec28c4026584cdf8d7970e42a9997323e8257796969368`).

## Maintenance priorities

- Reproducible bugs, practical usability improvements, evidence-based hardware compatibility and community contributions.
- Keep current fan and power controls simple; do not reopen completed performance or firmware audits without a concrete issue.
- Do not perform additional dead-code cleanup passes without a concrete defect.
- Continue model-specific community validation using the existing diagnostic packages. Keep unverified write capabilities gated.
- Use the verified local release workflow and keep screenshots and documentation current.

## Architecture consolidation status (after PR #109 / #110)

Goal: model-specific hardware differences only—not model-specific product policy.

1. **Completed (Phase B + #104 / #108 / Tests & Docs):**
   - Centralized native fan hardware-profile registration (`FanHardwareProfile` / `FanHardwareProfileRegistry`), unified `IFanHardwareAdapter` / `FanControlCoordinator` transaction & restoration machinery, and thin per-family adapters (`Neo16SMacanFanAdapter`, `CompassFanAdapter`, `ZpcFanAdapter`, `DiscoveryFanAdapter`) with all unverified write/restoration gates preserved.
   - Enforced universal 0-RPM and coupled CPU/GPU fan policy; removed redundant 0-RPM capability distinctions, research-only measurements from production capability objects, and WMI fan-percentage fallback.
   - Guarded Panther Lake (`FPACE_PTB`) out-of-range ERAM power readings (`1536.2 / 4096.2 W`, #104), verified `#108` passive dGPU gating with regression tests, and documented production executable footprint (`docs/architecture/production-footprint.md`).
2. **Queued / In Progress:**
   - Collapse runtime capability states to `Available` / `Unavailable` / `TemporarilyInaccessible` while keeping write-qualification in hardware profiles/evidence.
   - Share build-time hardware definitions between PreySense and PreySense Probe without a runtime dependency.
   - Align ACTP, ERAM discovery, Lighting, and Hotkeys on the capability-first pattern (NBFC-Linux / Linuwu-Sense / CapFrameX as research references; check licenses before any source reuse).
   - Continue physical validation for `#94` (`PH16-73`), `#104` (`PHN16S-I51`), `#106` (`PH16-71`), `#108`, and `#111`.

For existing research, use [engineering references](../engineering-references.md), [fan maximum evidence](../fan-maximum-evidence.md), [telemetry provider benchmarks](../telemetry-provider-benchmarks-elevated.md) and [diagnostic distribution](../diagnostic-distribution.md). Historical investigations are evidence, not an active task queue.
