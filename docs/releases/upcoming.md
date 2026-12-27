# Upcoming

## Unreleased

## Published

- [v3.4.8.5 — Performance Mode Shortcuts With the Dashboard Open](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.8.5) is the current release baseline.
- [v3.4.8.4 — Performance Mode Shortcuts and Fan Recovery After Sleep](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.8.4) remains published.
- [v3.4.8.3](v3.4.8.3.md) was withdrawn. Its fan recovery changes are included in v3.4.8.4.
- [v3.4.8.2 — PHN16-72 Fan Curves and NVIDIA Power Limit Diagnostics](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.8.2) remains published.
- [v3.4.8.1 — Fan Curve Detection and Lighting Fixes](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.8.1) remains published.
- [v3.4.8 — Custom Fan Curves for More Predator Laptops](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.8) remains published.
- [v3.4.7.1 — More Reliable Settings Updates](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.7.1) remains published.
- [v3.4.7 — Screen Mirror and New Keyboard Lighting Effects](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.7) remains published.
- [v3.4.6.8 — Sleep Recovery, Keyboard Lighting and Smoother Mode Switching](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.6.8) remains published.
- [v3.4.6.7 — Keyboard Lighting Fixes and Game Power Limits](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.6.7) remains published.
- [v3.4.6.6 — Typing Effect Fixes, Adapter Power Restore, and CI Reliability](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.6.6) remains published.
- [v3.4.6.5 — Smoother 60 FPS Lighting, PH16-72 Fixes, and Sleep Recovery](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.6.5) remains published.
- [v3.4.6.4 — PH16-72 Logo Controls, Game Fan Fix, and Sleep Lighting Fix](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.6.4) remains published.
- [v3.4.6.3 — Fan Response, Base Logo Support, Lighting Sync, and Reliability Fixes](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.6.3) remains published.
- [v3.4.6.2 — Top-Down Dynamic Bar Preview, Dissolve Pacing, and Boot GPU Mode Detection](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.6.2) remains published.
- [v3.4.6.1 — Dynamic Bar Frame Pacing, Effect Gallery Filtering, and Colors Layout Fix](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.6.1) remains published.
- [v3.4.6 — Expanded Dynamic Bar, Dedicated Off Toggles, Overlay Controls, and Backlight Hotkey Fixes](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.6) remains published.
- [v3.4.5.1 — Effect Color Customization, Typing Key Fixes, and Telemetry Fallback](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.5.1) remains published.
- [v3.4.5 — Unified Lighting Studio, Custom Animations, and RaptorSense Effects](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.5) remains published.
- [v3.4.3 — Custom Fan Control Fix and PT314-51s Support](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.3) remains published.
- [v3.4.2.3 — Game Card Right-Click Configuration and Per-P-Core Ratio Overrides](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.2.3) remains published.
- [v3.4.2.2 — GPU Tuning, PHN16S-I51 Diagnostics, and Traditional Chinese](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.2.2) remains published.
- [v3.4.2.1 — Advanced Optimus and Game Profile Restoration](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.2.1) remains published.
- [v3.4.2 — PH18-73 Fan Control, PROCHOT and Game Resume](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.2) remains published.
- [v3.4.1 — CPU Thermal Limit Tuning, Predator Shortcuts and Battery Recovery](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.1) remains published (`9c103510f0ba92e7e2d31d7aca3c63f5edae0a32`, SHA-256 `d9a4155992785c90c8e6062e0a11bd560af340796a15fee7207da6f02854a6e6`).
- [v3.4.0.7 — Startup Responsiveness, Glass Accent and Hotkey Customization](https://github.com/hammadzaigham/PreySense/releases/tag/v3.4.0.7) remains published.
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

1. **Completed (Phase B + #104 / #108 / RaptorSense Lighting & Repo Modernization):**
   - Centralized native fan hardware-profile registration (`FanHardwareProfile` / `FanHardwareProfileRegistry`), unified `IFanHardwareAdapter` / `FanControlCoordinator` transaction & restoration machinery, and thin per-family adapters (`Neo16SMacanFanAdapter`, `CompassFanAdapter`, `ZpcFanAdapter`, `DiscoveryFanAdapter`) with all unverified write/restoration gates preserved.
   - Enforced universal 0-RPM and coupled CPU/GPU fan policy; removed redundant 0-RPM capability distinctions, research-only measurements from production capability objects, and WMI fan-percentage fallback.
   - Guarded Panther Lake (`FPACE_PTB`) out-of-range ERAM power readings (`1536.2 / 4096.2 W`, #104), verified `#108` passive dGPU gating with regression tests, and documented production executable footprint (`docs/architecture/production-footprint.md`).
   - Integrated RaptorSense's lighting engine (`PreySense.Lighting`), replaced `CustomLightingEffectsEngine` with `UnifiedLightingEngine` + `ILightingTransportSink` adapters (USB per-key, ENEK, Acer HID, Acer EC, Cover Logo, Mode Key), unified the Graphite `KeyboardWindow` Studio UI, consolidated hardware/test/doc architecture, and transitioned PreySense to `GPL-3.0-or-later` with full upstream attribution (`THIRD_PARTY_NOTICES.md`, `docs/architecture/raptorsense-upstream-integration.md`, `docs/upstream-prs/`).
2. **Queued / In Progress:**
   - Collapse runtime capability states to `Available` / `Unavailable` / `TemporarilyInaccessible` while keeping write-qualification in hardware profiles/evidence.
   - Share build-time hardware definitions between PreySense and PreySense Probe without a runtime dependency.
   - Align ACTP, ERAM discovery, Lighting, and Hotkeys on the capability-first pattern (NBFC-Linux / Linuwu-Sense / CapFrameX as research references; check licenses before any source reuse).
   - Continue physical validation for `#94` (`PH16-73`), `#104` (`PHN16S-I51`), `#106` (`PH16-71`), `#108`, and `#111`.

## Active review branches

Merged and superseded release/swarm/worktree branches were pruned after `v3.4.5` and PR #155; only these unmerged remote review branches remain on `origin`:

- `origin/review/ph16-73-oem-lighting-94` (`6378fa0d`) — Issue `#94`: PH16-73 ENEK5130 OEM lighting tracer and capture fixes (awaiting physical validation).
- `origin/review/windows-temperature-units-113` (`524120de`) — Issue `#113`: Windows temperature unit display support while keeping raw Celsius diagnostics.

For existing research, use [engineering references](../engineering-references.md), [fan maximum evidence](../hardware/fan-maximum-evidence.md), [telemetry provider benchmarks](../developer/telemetry-provider-benchmarks-elevated.md) and [diagnostic distribution](../diagnostic-distribution.md). Historical investigations are evidence, not an active task queue.
