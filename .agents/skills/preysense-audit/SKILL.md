---
name: preysense-audit
description: Run a repeatable PreySense native Rust audit combining clippy, isolated tests, selftest, UIA/layout validation, Direct2D debug diagnostics, visual regression checks, coverage, selective mutation testing, and structural checks without touching live hardware.
---

# PreySense Audit Workflow

Never run live hardware writes, PROCHOT MSR writes, or fuzzers against live devices during routine audits. All live hardware tests remain `#[ignore]`d.

## 1. Static & build checks
```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "clippy --workspace --locked --all-targets -- -D warnings"
```

## 2. Fast isolated test execution
```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "nextest run --workspace --locked"
# Fallback if cargo-nextest is unavailable:
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "test --workspace --locked"
```

## 3. Self-test & simulated state/layout checks
```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "run --locked -p preysense-app --bin PreySense -- --selftest --simulate=phn16s-71"
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "run --locked -p preysense-app --bin PreySense -- --validate-layout=all --simulate=phn16s-71 --dpi=96"
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "run --locked -p preysense-app --bin PreySense -- --validate-layout=all --simulate=phn16s-71 --dpi=144"
```
To enable Direct2D debug layer diagnostics in debug or `--features preysense-ui/d2d-debug` builds, set `PREYSENSE_D2D_DEBUG=1` or invoke `--debug-layout=all`.

## 4. Visual regression check (ImageMagick)
```powershell
# Capture/refresh baselines intentionally only after reviewing changes:
powershell -ExecutionPolicy Bypass -File .\scripts\Test-VisualRegression.ps1 -UpdateBaseline
# Compare current build against baselines (outputs diff PNGs under .artifacts/dev/visual-diff):
powershell -ExecutionPolicy Bypass -File .\scripts\Test-VisualRegression.ps1
```

## 5. Coverage & selective mutation testing (pure / mocked modules only)
```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "llvm-cov --locked -p preysense-config -p preysense-defs --summary-only"
powershell -ExecutionPolicy Bypass -File .\scripts\Invoke-Cargo.ps1 -ArgsLine "mutants --file crates/preysense-app/src/tuning_view_state.rs"
```
Only run `cargo-mutants` against pure or mocked modules (never live EC/MSR/WMI/USB writers).

## 6. Runtime profiling & structural checks (on demand)
- Use `ast-grep` (`sg`) for repeated anti-patterns (e.g., silent error drops, duplicate helpers, hardcoded palette colors).
- Use `wpr.exe -start GeneralProfile -filemode` / `wpr.exe -stop .artifacts/dev/preysense.etl` for CPU/wakeup overhead traces.
- Use Sysinternals `procdump64.exe` / `Procmon64.exe` from `%LOCALAPPDATA%\Programs\Sysinternals` for hangs, crashes, and excessive registry/file I/O.

## Reporting contract
For every confirmed finding, record:
- Severity (`P0`..`P3`)
- Reproduction command or steps
- Root cause & affected file/line
- Implemented fix (prefer minimal targeted fixes over reports alone)
- Verification command and outcome
