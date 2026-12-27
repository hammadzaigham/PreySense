# Contributing to PreySense

Thanks for helping improve PreySense. Whether you're reporting a bug, sharing hardware diagnostics, translating strings, or submitting a pull request, this guide covers what you need.

## Reporting issues and requesting laptop support

Check [existing issues](https://github.com/hammadzaigham/PreySense/issues) first so duplicates don't split the discussion.

**Please include the required files and steps.** Just saying something doesn't work isn't enough to diagnose it, and incomplete reports won't receive a reply.

- **App bug** ([use the bug form](https://github.com/hammadzaigham/PreySense/issues/new?template=bug_report.yml)): Include your exact PreySense version, laptop model, Windows version/build, steps to reproduce, and attach `preysense.log` (beside `PreySense.exe`, or in `%LOCALAPPDATA%\PreySense`). If the app won't start at all, attach a screenshot of the error instead.
- **Hardware issue or new laptop support** ([use the hardware form](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml)): Describe what you tried and whether it works in PredatorSense or NitroSense. Attach both:
  1. The ZIP created by [PreySense Probe](https://github.com/hammadzaigham/Acer-Firmware-Archive/releases/latest/download/PreySense-Probe.zip) (extract it, double-click **Create Report**, approve the Windows prompt, and attach the newest `PreySense-HardwareReport-*.zip` from **Reports**; see the [quick start](tools/hardware-research/USER-GUIDE.md#quick-start)).
  2. Your `preysense.log` file.
- **Feature idea** ([use the feature form](https://github.com/hammadzaigham/PreySense/issues/new?template=feature_request.yml)): Explain what you're trying to do and how the change would help. Screenshots are optional.

Review files for personal information before uploading, and attach files instead of pasting large logs inline. **Never upload `preysense.json`, passwords, or API keys.**

## Adding support for a new laptop

PreySense never enables firmware writes or model-specific controls from a model name or chip ID alone. Hardware support must be backed by firmware/ACPI evidence and registered centrally rather than scattered through ViewModels or UI code.

See:
- [Adding Hardware Support](docs/developer/adding-hardware-support.md) for the step-by-step qualification and registration flow.
- [Compatibility Matrix](docs/hardware/compatibility-matrix.md), [compatibility inventory](docs/hardware/compatibility-inventory.json), and [equivalence evidence](docs/hardware/equivalence-evidence.md) for supported firmware families and open blockers.
- [Diagnostic Distribution](docs/diagnostic-distribution.md) for PreySense Probe and issue-specific diagnostic packages.

When improving a shared control, check whether the same fix applies across other compatible firmware families and note the outcome in the relevant hardware docs.

## Local setup, build, and tests

Requirements:
- Windows 10 or 11 (x64)
- PowerShell
- [.NET 10 SDK](https://dotnet.microsoft.com/download/dotnet/10.0)
- Python 3.12+ (for PreySense Probe and collector tests)

```powershell
git clone https://github.com/hammadzaigham/PreySense.git
cd PreySense

# Build the portable single-file executable (outputs dist\PreySense.exe)
powershell -NoProfile -ExecutionPolicy Bypass -File .github\publish.ps1

# Run the .NET test suite (matches CI)
dotnet test PreySense.slnx -c Release --blame-hang-timeout 30s

# Run only non-hardware unit/UI tests locally
dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --filter "TestCategory!=Hardware" --blame-hang-timeout 15s

# Run Python collector / Probe tests
python -m unittest discover -s tools/hardware-research -p "test_*.py"
```

See [Build, Test & Release](docs/developer/build-test-release.md) for packaging and release details.

## Repository layout

- `PreySense.Core/` — hardware backends, telemetry, capability contracts, fan orchestration, and configuration.
- `PreySense.Frontend/` — WPF views, ViewModels, shared controls, themes, and localization (`Localization/`).
- `PreySense.Lighting/` — software lighting engine, effects, audio-reactive logic, and keyboard layouts.
- `PreySense.GpuPower/` — NVIDIA GPU power control transport and runtime checks.
- `PreySense.Overlay/` — native performance overlay rendering.
- `PreySense.Tests/` — MSTest suite (`[TestCategory("UI")]`, `[TestCategory("Hardware")]`).
- `tools/hardware-research/` — PreySense Probe collector, firmware analysis scripts, and Python tests.

For architectural context, read [Developer Documentation](docs/developer/README.md), [Architecture Overview](docs/developer/architecture.md), [Configuration Schema](docs/configuration_json.md), and [AGENTS.md](AGENTS.md).

## Contribution guidelines

- **Keep changes focused.** Solve one problem or add one feature per pull request. Avoid unrelated refactors or cleanup passes.
- **Hardware safety first.** Do not add speculative EC/MMIO writes, bypass ownership or readback checks, or break factory/game-session restoration. Keep unverified write paths gated.
- **Keep the UI responsive.** Move blocking hardware, file, image, discovery, and network work off the UI thread. Follow [DESIGN.md](DESIGN.md) and reuse existing controls, styles, icons, and debounce helpers.
- **Localization.** Put user-facing strings in RESX files (`PreySense.Frontend/Localization/Strings*.resx`) via `LocalizationService` and update all supported languages. See the [Localization Guide](PreySense.Frontend/Localization/README.md).
- **Logging & privacy.** Use `AppLogger` for meaningful events only (no polling/frame-loop spam), and never log credentials, tokens, serial numbers, unique device IDs, or personal paths.
- **Configuration compatibility.** Follow the schema and migration rules in [docs/configuration_json.md](docs/configuration_json.md). Do not commit `preysense.json`, logs, or generated binaries.

## Submitting a pull request

1. Create a branch from `main`.
2. Make your change and add focused regression tests for behavioral changes (tag WPF tests with `[TestCategory("UI")]` and opt-in physical hardware tests with `[TestCategory("Hardware")]`).
3. Run the relevant build and test checks above. For shared hardware definition changes, also run `tools/Generate-HardwareDefinitions.ps1` and the parity tests.
4. Open a pull request against `main` with:
   - What changed and why.
   - What you actually tested (distinguish automated tests from physical hardware testing, and list any gaps or models you couldn't test).
   - Screenshots if you changed UI layout or visuals.

All checks in `.github/workflows/ci.yml` must pass before merging.

## License

PreySense is licensed under the **GNU General Public License v3.0 or later (`GPL-3.0-or-later`)**. By contributing, you agree that your contributions will be licensed under the same terms. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
