# PreySense Developer Documentation

Guides for anyone building, testing, or adding laptop support to PreySense.

| Document | What's inside |
| --- | --- |
| [Architecture Overview](architecture.md) | Rust workspace crates, hardware profiles, fan control, lighting, and sensor readings |
| [Adding Hardware Support](adding-hardware-support.md) | Step-by-step guide to adding a new Predator or Nitro model |
| [Build, Test & Release](build-test-release.md) | Building locally, running tests, and preparing releases |
| [App Map](../../APP%20MAP.md) | Quick screen-to-file index for the Rust app |
| [Rust Source Map](../rust/app-map.md) | Detailed crate, service, view, and `app_host.rs` anchor index |
| [Parity Ledger](../rust/parity-ledger.md) | Feature parity and live hardware validation status vs. C# v3.4.8.5 |
| [Settings File Format](../configuration_json.md) | How `preysense.json` is structured and saved |
| [Engineering References](../engineering-references.md) | Past research, prior art, and design decisions |
| [Consolidation Status](../architecture/consolidation-ledger.md) | Cleanup status across the main subsystems |
| [Executable Size](../architecture/production-footprint.md) | Breakdown of what's inside the single-file `PreySense.exe` |
| [Telemetry](telemetry.md) | Shared sensor polling, clocks, graphs, and stale-value handling |
| [Telemetry Benchmarks](telemetry-provider-benchmarks-elevated.md) | Latency tests comparing sensor sources |
| [Performance Benchmarks](performance.md) | Startup, memory, and UI responsiveness measurements |
| [Localization Guide](../../locales/README.md) | Adding and updating translations across all 7 languages |
