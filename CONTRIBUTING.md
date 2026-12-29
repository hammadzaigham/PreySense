# Contributing to PreySense

Thanks for helping improve PreySense. Whether you're reporting a bug, sharing hardware diagnostics, translating strings, or submitting a pull request, this guide covers what you need.

## Reporting issues and requesting laptop support

Check [existing issues](https://github.com/hammadzaigham/PreySense/issues) first so duplicates don't split the discussion.

**Please include the required files and steps.** Incomplete reports won't receive a reply.

- **App bug** ([bug form](https://github.com/hammadzaigham/PreySense/issues/new?template=bug_report.yml)): Include your exact PreySense version, laptop model, Windows version/build, steps to reproduce, and attach both:
  1. Your in-app **Hardware Diagnostics** report (`preysense-diagnostics.md`, from **Settings → Hardware Diagnostics → Generate Report**).
  2. `preysense.log` (beside `PreySense.exe`, or in `%LOCALAPPDATA%\PreySense`).
  If the app won't start at all, attach a screenshot of the error instead.
- **Hardware issue or new laptop support** ([hardware form](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml)): Describe what you tried and whether it works in PredatorSense or NitroSense. Attach all three:
  1. The ZIP created by [PreySense Probe](https://github.com/hammadzaigham/Acer-Firmware-Archive/releases/latest/download/PreySense-Probe.zip) (extract it, double-click **Create Report**, approve the Windows prompt, and attach the newest `PreySense-HardwareReport-*.zip` from **Reports**; see the [quick start](tools/hardware-research/USER-GUIDE.md#quick-start)).
  2. Your in-app **Hardware Diagnostics** report (`preysense-diagnostics.md`).
  3. Your `preysense.log` file.
- **Feature idea** ([feature form](https://github.com/hammadzaigham/PreySense/issues/new?template=feature_request.yml)): Explain what you're trying to do and how the change would help. Screenshots are optional.

Review files for personal information before uploading. **Never upload `preysense.json`, passwords, or API keys.**

## Adding support for a new laptop

PreySense never enables firmware writes or model-specific controls from a model name or chip ID alone. Hardware support must be backed by firmware/ACPI evidence and registered centrally.

See:
- [Adding Hardware Support](docs/developer/adding-hardware-support.md)
- [Compatibility Matrix](docs/hardware/compatibility-matrix.md), [compatibility inventory](docs/hardware/compatibility-inventory.json), and [equivalence evidence](docs/hardware/equivalence-evidence.md)
- [Diagnostic Distribution](docs/diagnostic-distribution.md)

When improving a shared control, check whether the same fix applies across other compatible firmware families and note the outcome in the relevant hardware docs.

## Local setup, build, and tests

Requirements:
- Windows 10 or 11 (x64)
- Rust `1.100.0` (`x86_64-pc-windows-msvc`, `clippy`) + MSVC x64 Build Tools
- Windows PowerShell (use `scripts/Invoke-Cargo.ps1` to auto-load `vcvars64.bat`)
- Python 3.12+ (for PreySense Probe and collector tests)

```powershell
git clone https://github.com/hammadzaigham/PreySense.git
cd PreySense

# Build the portable single-file executable (outputs target\release\PreySense.exe)
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "build --release --locked --bin PreySense"

# Lint and test the Rust workspace (matches CI)
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "clippy --workspace --locked --all-targets -- -D warnings"
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "test --workspace --locked"

# Run Python collector / Probe tests
python -m unittest discover -s tools/hardware-research -p "test_*.py"
```

See [Build, Test & Release](docs/developer/build-test-release.md) for packaging and release details.

## Repository layout

- `crates/preysense-app/` — native Win32/Direct2D composition root, tray/hotkeys, all 23 windows, and CLI entry point (`PreySense.exe`).
- `crates/preysense-core/` — `HardwareRuntime`, fan orchestration, CPU/battery/display services, game tracking, telemetry, diagnostics, and updater.
- `crates/preysense-ui/` — retained Direct2D/DirectWrite toolkit, themes, motion, and shared controls.
- `crates/preysense-lighting/` — 128-cell RGB engine, effects, audio/screen mirror, and OEM transports.
- `crates/preysense-overlay/` — click-through performance overlay and ETW FPS monitor.
- `crates/preysense-driver/`, `crates/preysense-gpu/`, `crates/preysense-platform/`, `crates/preysense-contracts/`, `crates/preysense-config/`, `crates/preysense-defs/`, `crates/preysense-i18n/` — supporting workspace crates.
- `locales/` — RESX localization files for all 7 supported languages.
- `resources/` — canonical `HardwareDefinitions.json` and OEM USB keyboard layouts.
- `tools/hardware-research/` — PreySense Probe collector, firmware analysis scripts, and Python tests.

For architectural context, read [AGENTS.md](AGENTS.md), [APP MAP.md](APP%20MAP.md), [Developer Documentation](docs/developer/README.md), [Architecture Overview](docs/developer/architecture.md), and [Configuration Schema](docs/configuration_json.md).

## Contribution guidelines

- **Keep changes focused.** Solve one problem or add one feature per pull request.
- **Hardware safety first.** Do not add speculative EC/MMIO writes, bypass ownership or readback checks, or break factory/game-session restoration.
- **Keep the UI responsive.** Never block the UI thread; use `runtime.transaction(...)` / background workers with optimistic state and revision guards. Follow [DESIGN.md](DESIGN.md) and reuse shared controls, icons, and themes.
- **Localization.** Put user-facing strings in `locales/Strings*.resx` across all 7 languages via `preysense-i18n`. See [locales/README.md](locales/README.md).
- **Logging & privacy.** Log meaningful events only (no polling/frame spam), and never log credentials, tokens, serials, device IDs, or personal paths.
- **Configuration compatibility.** Follow [docs/configuration_json.md](docs/configuration_json.md). Do not commit `preysense.json`, logs, or generated binaries.

## Submitting a pull request

1. Create a branch from `main`.
2. Add focused regression tests for behavioral changes.
3. Run the relevant build, clippy, and test checks above (and Python tests if `resources/HardwareDefinitions.json` or `tools/hardware-research/` changed).
4. Open a pull request against `main` describing what changed, what you actually tested (distinguishing automated tests from physical hardware), any gaps, and screenshots for UI changes.

All checks in `.github/workflows/ci.yml` must pass before merging.

## License

PreySense is licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)**. By contributing, you agree that your contributions will be licensed under the same terms. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
