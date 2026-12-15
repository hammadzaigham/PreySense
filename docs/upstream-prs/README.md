# Upstream PR Proposals for `aaronparayil/RaptorSense`

These proposals were prepared during PreySense's `v3.4.3` evaluation of [`aaronparayil/RaptorSense`](https://github.com/aaronparayil/RaptorSense) at commit **`5fa59de`** (v1.9.1+). Each proposal is scoped as an independent, non-breaking upstream pull request with zero PreySense-specific dependencies.

## Index

| Proposal | Target Files in `RaptorSense` (`5fa59de`) | Problem Solved |
| --- | --- | --- |
| [01 — N-Zone `ZoneLayout` & Generalized `ZoneEffect`](01-n-zone-layout-and-zone-effects.md) | `Layout/LaptopLayouts.cs`, `Lighting/NitroEffects.cs`, `Lighting/MoreZoneEffects.cs`, `Lighting/StartupShow.cs` | Replaces hardcoded 4-zone assumptions (`Zones = 4`, `SirenEffect`, `LevelMeterEffect`) with parameterized `ZoneLayout` (3-zone, 4-zone, N-zone) and zero-alloc `Span<Rgb>` averaging. |
| [02 — `ILightingTransportSink` & Idle Loop Suppression](02-transport-sink-and-idle-suppression.md) | `Lighting/EffectEngine.cs`, `Hardware/Ph16Keyboard.cs`, `App/ZoneStreamer.cs` | Decouples `EffectEngine` from `Ph16Keyboard`, eliminates duplicate `ZoneStreamer` timer loop, and stops 60 FPS CPU wakeups when `Static` or `KeyboardEffect` is active. |
| [03 — `SpectrumAnalyzer` Zero-Alloc & PCM Loopback Fixes](03-audio-spectrum-and-lazy-gating-fixes.md) | `Audio/SpectrumAnalyzer.cs`, `Audio/LoopbackSpectrum.cs`, `Lighting/KeyAnimation.cs`, `App/AnimationsPanel.cs` | Fixes `GetBands(<= 0)` crash, removes per-frame `double[]`/`float[]` allocations, handles 24/32-bit integer PCM in WASAPI loopback, and makes `AnimationEffect.UsesAudio` respect `PinnedFrame >= 0`. |
| [04 — `ProfileStore` Atomic Writes & Injectable Storage](04-profile-and-animation-store-hardening.md) | `Profiles/ProfileStore.cs`, `Profiles/AnimationStore.cs`, `Profiles/Profile.cs`, `Profiles/SharedAnimations.cs` | Adds atomic `.tmp` + `File.Move` writes to `ProfileStore`, supports custom storage roots without `%APPDATA%\RaptorSense` collisions, sanitizes Windows reserved filenames, and disposes `MemoryStream`. |
