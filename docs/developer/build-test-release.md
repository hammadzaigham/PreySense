# Build, Test & Release Guide

## Prerequisites

- Windows 10 or 11 (x64)
- [.NET 10 SDK](https://dotnet.microsoft.com/download/dotnet/10.0)
- Python 3.12+ (for Probe collector and definition-parity tests)

---

## Building & Publishing Locally

```powershell
# Build entire solution in Release
dotnet build PreySense.slnx -c Release

# Build standalone portable PreySense.exe under dist/
powershell -NoProfile -ExecutionPolicy Bypass -File .github\publish.ps1

# Or prepare release assets without creating a tag or publishing
powershell -NoProfile -ExecutionPolicy Bypass -File tools\Prepare-ReleaseAssets.ps1
```

> **Note:** On Windows worktrees with deep paths, create a short NTFS junction (e.g., `D:\Development\ps-wt`) before running `dotnet build` / `dotnet test` to stay clear of 260-character MSBuild path limits.

---

## Running Automated Tests

### .NET Test Suite

```powershell
# All non-hardware unit & UI tests (recommended default)
dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --filter "TestCategory!=Hardware" --blame-hang-timeout 15s

# Targeted suite subset
dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --filter "FullyQualifiedName~FanHardwareProfileRegistryTests" --blame-hang-timeout 15s

# Opt-in physical hardware validation tests (requires matching target laptop + admin)
$env:PREYSENSE_RUN_HARDWARE_TESTS = "1"
dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --filter "TestCategory=Hardware"
```

Test conventions:
- `[TestCategory("UI")]` for WPF control/window tests (`WpfTestApplication.Invoke` + `WpfTestApplication.EnsureFrontendResources()`).
- `[TestCategory("Hardware")]` for opt-in physical hardware tests.
- `[DoNotParallelize]` for tests mutating process-wide singletons (`ConfigurationService.Instance`, `TelemetryCoordinator`, `UpdateCheckService`).

### Python Probe & Research Tests

```powershell
python -m unittest discover -s tools/hardware-research -p "test_*.py" -v
```

### Elevated UI Automation

For live window and UI workflow verification on a running build, see [`test_tools/README.md`](../../test_tools/README.md) and `test_tools/UiAutomation.ps1`.

---

## Release Workflow

- Versioning uses three components (`X.Y.Z`) for regular releases and four components (`X.Y.Z.W`) for maintenance hotfixes in `Directory.Build.props`.
- Release notes live in `docs/releases/v{version}.md` and start with `# PreySense v{version} - {Key Improvements}`.
- See [Release Publication Notes](../release-publication.md) (if present) and `.github/workflows/release.yml` / `tools/Publish-Release.ps1` for staging and verifying draft releases.
