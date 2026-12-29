# Build, Test & Release Guide

## Prerequisites

- Windows 10 or 11 (x64)
- Rust `1.100.0` (`x86_64-pc-windows-msvc`, `clippy`) + MSVC x64 Build Tools
- Windows PowerShell (use `scripts/Invoke-Cargo.ps1` to auto-load `vcvars64.bat`)
- Python 3.12+ (for PreySense Probe and collector tests)

---

## Building Locally

```powershell
# Recommended wrapper on Windows PowerShell (loads MSVC x64 env if link.exe is missing)
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "build --release --locked --bin PreySense"

# Or run Cargo directly from a Developer PowerShell / bash shell with MSVC in PATH
cargo build --release --locked --bin PreySense
```

The single-file portable binary is emitted at `target\release\PreySense.exe`.

---

## Running Automated Tests

Matches `.github/workflows/ci.yml`:

```powershell
# Strict workspace lint (all targets)
cargo clippy --workspace --locked --all-targets -- -D warnings

# Full workspace test suite
cargo test --workspace --locked

# Targeted crate or filter (faster during iteration)
cargo test -p preysense-core --locked --test runtime_integration
cargo test -p preysense-app --locked --bin PreySense -- lighting_restore

# Simulated startup self-test (uses an isolated copy/directory so live config is untouched)
.\target\release\PreySense.exe --selftest --simulate=phn16s-71

# Python Probe / collector tests
python -m unittest discover -s tools/hardware-research -p "test_*.py"
```

---

## Release Workflow

- Bump `APP_VERSION` and `APP_FILE_VERSION` in `crates/preysense-defs/src/lib.rs` (3-part `X.Y.Z` for regular releases, nonzero 4th part `X.Y.Z.W` for hotfixes; `crates/preysense-app/build.rs` embeds `APP_FILE_VERSION` into Win32 version resources). `Cargo.toml` stays `4.0.0`.
- Write `docs/releases/v{version}.md` starting with `# PreySense v{version} - {Key Improvements}`.
- Commit and push to `main`, then build `PreySense.exe` with `PREYSENSE_GIT_SHA=<full-40-char-commit-sha>` set in the environment (required by `tools/Publish-Release.ps1`).
- Run the self-test against an isolated copy of the packaged `.exe` and write `smoke-report.json` (`{ "passed": true, ... }`).
- Preflight without remote changes, then add `-Publish` only when explicitly authorized:

```powershell
powershell -ExecutionPolicy Bypass -File .\tools\Publish-Release.ps1 -Version X.Y.Z.W -SourceCommit <full-sha> -ArtifactDirectory <dir> -SmokeTestReport smoke-report.json
```

See [Publishing PreySense](../release-publication.md) and `.github/workflows/release.yml` for full details.
