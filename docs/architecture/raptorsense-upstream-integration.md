# RaptorSense Upstream Evaluation, GPL-3.0-or-later Licensing Audit & Integration Architecture

- **Upstream Baseline:** [`aaronparayil/RaptorSense`](https://github.com/aaronparayil/RaptorSense) commit `5fa59de` (v1.9.1+)
- **PreySense Target Release:** v3.4.3 (`GPL-3.0-or-later`; prior public releases through v3.3.6.7 remain MIT)
- **Scope:** Technical audit of `RaptorSense.Core` (`Lighting`, `Audio`, `Input`, `Layout`, `Profiles`, `Localization`, `Hardware`) and `RaptorSense.Tests`; dependency-boundary and shared-library feasibility analysis across Avalonia RaptorSense and WPF PreySense; full NuGet and binary license compatibility audit for `GPL-3.0-or-later`; and actionable upstream contribution proposals (`docs/upstream-prs/`).

---

## 1. Executive Summary

Incorporating RaptorSense's software lighting engine, WASAPI loopback spectrum analyzer, cell-only reactive typing hook, physical layout geometry, and JSON animation/profile ecosystem gives PreySense 120+ effects, custom timeline animations, music reactivity, and community animation sharing without duplicating effect math. Because RaptorSense is licensed under `GPL-3.0-or-later`, PreySense transitions from `MIT` to `GPL-3.0-or-later` starting with v3.4.3 while keeping prior v3.3.6.7 and earlier releases under MIT.

Key findings from auditing both codebases:

1. **Clean shared-library boundary:** `RaptorSense.Core` (`Lighting`, `Audio`, `Input`, `Layout`, `Profiles`) has zero UI framework dependencies and only one lighting-specific NuGet dependency (`NAudio.Wasapi 2.2.1` on Windows). Decoupling `EffectEngine` from `Ph16Keyboard` via an `ILightingTransportSink` interface and making storage roots injectable enables a single `PreySense.Lighting` (or upstream `RaptorSense.Lighting`) library usable by both Avalonia RaptorSense and WPF PreySense.
2. **Concrete bugs and hot-path allocations identified in upstream `5fa59de`:**
   - `EffectEngine` runs a 60 FPS `PreciseTimer` render/compare loop even when rendering `StaticEffect`, `PaintedEffect`, or hardware-driven `KeyboardEffect`.
   - `ZoneEffect` and `FourZoneLayout` hardcode 4 zones (`FourZoneProtocol.Zones = 4`, `ZoneStarts = [315, 630, 950]`), preventing native 3-zone keyboards (e.g., `PT314-51s`) and N-zone lightbars/logos from using zone effects (`SirenEffect` and `LevelMeterEffect` assume `Zones == 4` and would throw `IndexOutOfRangeException` on other counts).
   - `SpectrumAnalyzer.GetBands(int count)` crashes on `count <= 0` (`raw.Max()`), allocates `new double[count]` and `smoothed.Clone()` every frame, and `LoopbackSpectrum.OnData` assumes any 4-byte `WaveFormatEncoding.Extensible` stream is IEEE float while omitting 24-bit / 32-bit integer PCM support.
   - `AnimationEffect.UsesAudio` ignores `PinnedFrame >= 0` (leaving capture active while editing a still frame if `MainWindow` didn't work around it via `EnsureAudio()`).
   - `ProfileStore.Save`, `SaveLast`, and `SaveSwatches` use non-atomic `File.WriteAllText`, hardcode `%APPDATA%\RaptorSense`, and `PathFor` does not guard Windows reserved device names (`CON`, `NUL`, etc.).
3. **License compatibility audit (`GPL-3.0-or-later`):**
   - Every runtime NuGet dependency across `PreySense.slnx` and `PreySense.Lighting` is **compatible** (`MIT` or `LGPL-3.0` for `NvAPIWrapper.Net 0.8.1.101`).
   - One test-only transitive package (`Microsoft.Testing.Extensions.CodeCoverage 18.1.0`) carries proprietary Microsoft .NET Library terms, which is acceptable only because it is excluded from distributed builds.
   - **Open compliance action:** `PreySense.Core/Resources/PreySenseDriver.sys` (TechPowerUp-signed `Low-Level Driver` v3.0.0.0, `Copyright 2004-2020`) is embedded as a binary resource without source code or an OSI-approved license; it must be replaced with a `GPL-3.0-or-later`-compatible open-source driver or externalized before claiming full Corresponding Source compliance.

---

## 2. Evaluation of `RaptorSense.Core` (`5fa59de`)

### 2.1 `Lighting/`

- **Core primitives (`Rgb.cs`, `Frame.cs`, `IEffect.cs`, `EffectMath.cs`, `EffectKit.cs`, `LedCurve.cs`):**
  - `Frame` fixes cell capacity at `Frame.CellCount = 128` (`22 × 6` grid, 4 cells unused). `Rgb` is an immutable `readonly record struct` with HSV conversion, `Lerp`, and `Scale`.
  - `LedCurve` applies a floored `x^2.2` gamma table (`LedCurve.Apply`) so dark preview tails (`<= 20/255`) turn completely off on physical LEDs instead of glowing dimly.
  - `EffectKit` provides `KeyShader` (stateless per-key shader), `SteppedEffect` (delta-clamped `dt <= 0.1 s`, automatic `Reset()` on clock rewind), `KeyGrid` (`19 × 6` coarse grid), and `Shaping` (`Smooth`, `Glow`, `Cloud`, `ToSegment`, `Palette`, `Cycle`).
- **Effect catalog (`Effects.cs`, `AnimatedEffects.cs`, `TypingEffects.cs`, `NitroEffects.cs`, `MoreZoneEffects.cs`, `Collections/*.cs`):**
  - 100 effects in `Effects.Collections` across `Ambient`, `Patterns`, `Nature`, `Space`, `Retro`, `SciFi`, `Celebrations`, and `Handy`, plus core `Basic`/`Animated`/`Nature`/`Music`/`Typing` effects, 13 `KeyboardEffect` entries (hardware built-ins), and 27 `Nitro` 4-zone effects (`ZoneEffect`).
  - `StartupShow` provides a 6.6 s boot sequence supporting both per-key and 4-zone paths.
  - `KeyAnimation` / `CompiledAnimation` / `AnimationEffect` / `KeyShift` support up to `MaxFrames = 500`, per-frame `Hold` (`<= 60 s`) and `Fade` (`<= 30 s`), `MusicReaction` (`None`, `Beat`, `Speed`, `Pulse`), and untrusted-input sanitization (`Cleaned()`).
- **Bugs, inefficiencies, and boundaries observed:**
  1. **Continuous 60 FPS loop on static/hardware effects (`EffectEngine.cs`):** `Run()` renders into `working`, compares `working.SameAs(lastSent)`, and sleeps via `PreciseTimer` at `TargetFps` (60 FPS) even when `effect` is `StaticEffect`, `PaintedEffect` (no dirty change), or `KeyboardEffect` (where the hardware controller executes the effect autonomously).
  2. **Single-device coupling (`EffectEngine.cs`):** Hardcodes `Func<Ph16Keyboard?> openKeyboard` and `Ph16Keyboard.MaxBrightness` (`50`), forcing `RaptorSense.App/ZoneStreamer.cs` to spawn a second `PeriodicTimer` polling loop (`CopyLatestFrame`) to stream 4-zone devices at 10–15 FPS.
  3. **`KeyboardEffect` + `Overlay` inconsistency (`EffectEngine.cs:37,113-122`):** `EffectEngine.NeedsKeys` returns `effect.UsesKeys || overlay is not null` even when `effect is KeyboardEffect` (where the doc comment states overlays are ignored for keyboard-run effects) or if an overlay doesn't use keys; `Run()` still renders the overlay into `overlayFrame` before ignoring `working` in the `KeyboardEffect` branch.
  4. **4-zone lock-in (`NitroEffects.cs`, `MoreZoneEffects.cs`):** `ZoneEffect` hardcodes `protected const int Zones = FourZoneProtocol.Zones` (`4`) and calls `FourZoneLayout.ZoneOf(cell)`. `SirenEffect` directly indexes `zones[0..3]`, and `LevelMeterEffect` indexes a 4-element `MeterHues = [120, 80, 40, 0]`. Neither works for 3-zone (`PT314-51s`) or N-zone bars without generalization.
  5. **Hot-path allocations:**
     - `KeyShader.Render` iterates `KeyGeometry.Cells` typed as `IReadOnlyList<int>` (boxing `List<int>.Enumerator` every frame).
     - `Shaping.Palette` / `Cycle` use `params Rgb[] stops`, allocating an array per key inside `Shade()` calls (`VuMeterEffect`, etc.) unless converted to `params ReadOnlySpan<Rgb>`.
     - `Effects.All` eagerly instantiates ~120 effect objects (and `SteppedEffect` state arrays) statically; `Effects.CreateCopy` uses `Type.GetConstructor(Type.EmptyTypes).Invoke(null)` reflection.
     - `Rgb.Lerp` / `Rgb.Scale` divide by `255` and call `ToByte(unit)` which multiplies by `255` and calls `Math.Round`.

### 2.2 `Audio/`

- **`SpectrumAnalyzer.cs`:** 2048-sample Hann-windowed radix-2 FFT, 40–16000 Hz log-spaced bands with treble tilt (`1 + 1.5 * band / count`), 0.997 decay AGC, and independent bass tracking (`40–150 Hz`, `BassFloor = 0.1`).
- **`LoopbackSpectrum.cs`:** Wraps `NAudio` `WasapiCapture` in loopback mode with a 30 ms buffer (`QuickLoopbackCapture`) vs NAudio's default 100 ms (`16 Hz`), plus 200 ms silence fallback.
- **`BeatDetector.cs` / `DemoAudio.cs` / `OutputMeter.cs`:** Clean hysteresis beat detector (`MinGapSeconds = 0.2`, `Rise = 0.1`, `Rearm = 0.03`, `Floor = 0.2`) and synthetic 120 BPM `DemoAudio` for gallery/tests.
- **Bugs & optimization opportunities found:**
  1. **`count <= 0` exception (`SpectrumAnalyzer.cs:58,92`):** Calling `GetBands(0)` allocates an empty `raw` array and throws `InvalidOperationException` on `raw.Max()`; negative `count` throws `OverflowException`.
  2. **Per-frame heap allocations (`SpectrumAnalyzer.cs:72,110`):** Allocates `new double[count]` and `(float[])smoothed.Clone()` on every `GetBands` call (60+ times/second). Providing a reusable `raw` scratch array and a `CopyBands(Span<float>)` overload eliminates GC pressure.
  3. **Sample-format coverage & endpoint resilience (`LoopbackSpectrum.cs:42-53`):** `isFloat` treats any 4-byte `WaveFormatEncoding.Extensible` format as IEEE float, misdecoding 32-bit integer PCM (`KSDATAFORMAT_SUBTYPE_PCM`) and failing to handle 24-bit integer PCM (`bytesPerSample == 3`) or 8-bit PCM. Constructing `LoopbackSpectrum()` also throws unhandled `COMException` on systems with no active audio output endpoint and does not rebind if the Windows default audio device changes.
  4. **Ring-buffer copy (`SpectrumAnalyzer.cs:47-51`):** Element-wise `% FftSize` loop instead of `Span.CopyTo` wrap slices (and processes excess samples if `samples.Length > FftSize`).
  5. **`AnimationEffect.UsesAudio` (`KeyAnimation.cs:233`):** Returns `true` even when `PinnedFrame >= 0` (still frame editing), forcing `MainWindow` to implement `AnimationsPanel.EnsureAudio()` as a manual workaround.

### 2.3 `Input/`

- **`IKeyPressSource.cs`:** Privacy-by-design contract exposing only `event Action<int>? CellPressed` (lighting cell index, never characters or keystrokes).
- **`WindowsKeyHook.cs`:** Installs `WH_KEYBOARD_LL` on a dedicated background thread with `GetMessage`/`DispatchMessage` loop, filters out `AltGrFakeCtrl = 0x21D`, tracks held cells to suppress auto-repeat, and translates `(scanCode & 0xFF, LLKHF_EXTENDED)` via `ScanCodes.CellFor`.
- **`SpecialKeys.cs`:** HID collection `0x0088` report ID `4` (`04 81 FF` Predator, `04 7D/7C FF` Fn+F11/F12) + `BrightnessSteps` (`0, 12, 25, 37, 50`).
- **PreySense integration boundary:** PreySense already owns global Predator/Nitro/Mode hotkeys (`KeyboardHook` and `HidModeKeyWatcher` with `DashboardActivationDeduplicator`). `PreySense.Lighting` should import **only** `IKeyPressSource` and `WindowsKeyHook` (reactive typing effects), leaving `SpecialKeyWatcher` out of PreySense's runtime path to avoid competing HID readers on `UsagePage 0x0088`.

### 2.4 `Layout/`

- **`KeyMap.cs` (TrueSense MIT):** Maps Chicony `04F2:0117` cell IDs (`0..127`, `22 × 6`) to canonical key labels (`"Ctrl"`, `"Predator"`, `"NumEnt"`, etc.).
- **`PhysicalLayout.cs` & `ScanCodes.cs`:** Real staggered key rectangles (`Pitch = 64.3`) and layout-independent Set 1 scan-code mapping.
- **`LaptopLayouts.cs` & `FourZoneLayout`:** Hardcoded 3-enum `LaptopLayout` (`Helios`, `Nitro`, `FourZones`) and 4-zone boundaries (`ZoneStarts = [315, 630, 950]`).
- **Extension needed for PreySense:** Generalize to `ZoneLayout` supporting arbitrary zone counts (notably **3-zone** layouts such as `PT314-51s` Clubman and **4-zone** layouts, plus multi-zone lightbars) and add a key-label/cell bridge to `OemUsbLightingProtocol` (`OemUsbKeyboardLayouts.json` for Acer/Darfon/Sunrex per-key USB keyboards whose hardware slot tables differ from Chicony `04F2:0117` cell IDs).

### 2.5 `Profiles/`

- **`Profile.cs`:** JSON record capturing effect ID, colors, speed, auto-color, overlay, brightness, painted keys, animation name, and lightbar state.
- **`ProfileStore.cs`, `AnimationStore.cs`, `SharedAnimations.cs`:**
  - `AnimationStore` already accepts `string? folder = null` and uses `.tmp` + `File.Move(..., overwrite: true)` atomic writes plus `MaxImportBytes = 5 MB` and `Cleaned()` clamping.
  - **Gaps observed:**
    1. `ProfileStore` hardcodes `Root = %APPDATA%\RaptorSense` with no injectable folder parameter, and `ProfileStore.Save`, `SaveLast`, and `SaveSwatches` use non-atomic `File.WriteAllText`.
    2. `Profile.ApplyTo(EffectEngine)` calls `AnimationStore.Load(Animation)` without passing a custom animations folder and writes directly to the static `Effects.Painted` singleton.
    3. `PathFor(name)` in both stores strips `Path.GetInvalidFileNameChars()` but does not sanitize Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`), `.` / `..`, or handle names that collide after character replacement.
    4. `SharedAnimations.GetTextAsync` allocates a new `MemoryStream` and `80 KB` buffer without `using` disposal on the `MemoryStream`.

### 2.6 `RaptorSense.Tests` Review

RaptorSense's test suite (`tests/RaptorSense.Tests/`) uses xUnit and contains strong behavioral and safety invariants directly reusable in `PreySense.Tests/LightingEngine/` (adapted to MSTest):
- `EffectTests.cs`: Verifies all effects render 10 s across speed/auto-color modes without exceptions, overlays remain dark without key presses and respond within 0.1 s, HSV round-trips, unique IDs, and `KeyboardEffect` preview coverage.
- `CollectionTests.cs`: Enforces 100 collection effects, unique names, **WCAG 2.3.1 flash-safety gate** (`MostSwingsInASecond <= 6` swings / 3 flashes per second), and **performance gate** (`< 2 ms/frame`).
- `NitroEffectTests.cs`: Verifies zone uniformity, overlay darkness, WCAG flash rule on zone brightness, beat/level/speed/heat/comet behaviors.
- `MusicAnimationTests.cs`: Synthetic kick/snare/hi-hat beat-detection accuracy (`90–174 BPM`), silence/drone rejection, and `Beat`/`Speed`/`Pulse` playback.
- `AnimationTests.cs`, `AnimationSharingTests.cs`, `SharedAnimationTests.cs`, `LaptopLayoutTests.cs`, `LedCurveTests.cs`: Serialization, clamping, sharing sanitization, zone averaging/spreading, and gamma curve monotonicity.

---

## 3. Shared-Library Feasibility Analysis (Avalonia RaptorSense & WPF PreySense)

### 3.1 Why a Single Shared Core Works

Neither `RaptorSense.Core` (`Lighting`, `Audio`, `Input`, `Layout`, `Profiles`) nor `PreySense.Lighting` needs any UI framework (`Avalonia` or `WPF`). Keeping `PreySense.Lighting` completely free of `PreySense.Core`, `PreySense.Frontend`, Avalonia, and WPF allows **one canonical lighting engine library** to power:
- **PreySense** (WPF `.NET 10` on Windows)
- **RaptorSense** (Avalonia `.NET 10` on Windows, with Linux thermal/UI layers remaining in `RaptorSense.Core`)

### 3.2 Recommended Dependency & Abstraction Boundaries

| Layer | Responsibility | Dependencies | Notes |
| --- | --- | --- | --- |
| **`PreySense.Lighting`** (or upstream `RaptorSense.Lighting`) | `Rgb`, `Frame`, `IEffect`, 120+ effects, `LedCurve`, `SpectrumAnalyzer`, `LoopbackSpectrum`, `BeatDetector`, `DemoAudio`, `IKeyPressSource`, `WindowsKeyHook`, `KeyMap`, `PhysicalLayout`, `ScanCodes`, `ZoneLayout`, `KeyAnimation`, `UnifiedLightingEngine`, `ILightingTransportSink` | `NAudio.Wasapi 2.2.1` (Windows WASAPI) | **Zero** references to `PreySense.Core`, `PreySense.Frontend`, Avalonia, or WPF. Storage paths injected via options/constructor instead of `%APPDATA%\RaptorSense`. |
| **`PreySense.Core` (Hardware Adapters)** | Thin `ILightingTransportSink` implementations wrapping `OemUsbLightingDevice` (Chicony/Darfon/Sunrex), `AcerEcLightingDevice` (3-zone/4-zone EC, lightbar, cover logo), `AcerWmiLightingDevice`, and `OemLightingController` | `PreySense.Lighting`, `System.Management` | Owns USB/HID/EC/WMI protocols, hardware safety gates, `HardwareDefinitions.json`, and mode-key hooks. |
| **`PreySense.Frontend` (WPF UI)** | Unified `KeyboardWindow`, `EffectGalleryPanel`, `AnimationEditorPanel`, `LightingProfilesPanel`, live preview via `CopyLatestFrame(Frame)` | `PreySense.Lighting`, `PreySense.Core`, `CommunityToolkit.Mvvm` | Throttles/pauses preview timers when tab or window is hidden; no direct hardware writes from UI controls. |
| **`RaptorSense.App` (Avalonia UI)** | Avalonia `EffectGallery`, `AnimationsPanel`, `MainWindow`, Linux/Windows thermal UI | Upstream `RaptorSense.Lighting` (same core), `Avalonia` | Eliminates `ZoneStreamer` duplication by registering `EneSink` / `FourZoneHelperSink` / `LightBarSink` into `UnifiedLightingEngine`. |

### 3.3 Key Design Decisions for Shared Engine Adoption

1. **Replace `Func<Ph16Keyboard?>` with `ILightingTransportSink`:** `UnifiedLightingEngine` renders one `Frame` per tick and dispatches to N registered sinks (keyboard, lightbar, cover logo, mode key), each enforcing its own `MaxTargetFps` (e.g., 60 FPS USB per-key, 15 FPS ENE, 10 FPS EC/WMI, 30 FPS HID lightbar), unchanged-frame suppression, outdated-frame coalescing, and hardware-effect pass-through (`SupportsHardwareEffects`).
2. **Idle / Static Loop Suppression:** When all active sinks are running `Static` (already applied), `KeyboardEffect` (hardware-managed), or `OutputEnabled == false` with no active UI preview subscribers, the render thread sleeps/parks cleanly instead of spinning at 60 FPS.
3. **Engine-Owned Lazy Audio & Key Hook:** `UnifiedLightingEngine` starts `LoopbackSpectrum` only when `Effect.UsesAudio` (respecting `AnimationEffect.PinnedFrame < 0`) and starts `IKeyPressSource` only when `Effect.UsesKeys || Overlay?.UsesKeys == true`. Disposal happens immediately when switching away.
4. **Decouple Localization & App Metadata:** Move `RaptorSense.Localization.Text.L(...)` calls out of `EffectEngine` status strings and `AnimationStore` exceptions (use structured status codes/events or plain English messages formatted by the host UI).

---

## 4. Full NuGet Dependency & Bundled Binary License Audit (`GPL-3.0-or-later`)

Audited across every project in `PreySense.slnx` (`PreySense.Core`, `PreySense.Frontend`, `PreySense.GpuPower`, `PreySense.Overlay`, `PreySense.Tests`) plus `PreySense.Lighting` (`NAudio.Wasapi`), verified from `dotnet list package --include-transitive`, NuGet `.nuspec` metadata, and repository files.

### 4.1 Runtime-Distributed NuGet Packages

| Package | Version | Projects Using (Direct / Transitive) | License | GPL-3.0-or-later Verdict | Required Action |
| --- | --- | --- | --- | --- | --- |
| **`NvAPIWrapper.Net`** | `0.8.1.101` | `PreySense.GpuPower`, `PreySense.Core` (transitively `Overlay`, `Frontend`) | **LGPL-3.0** (`falahati/NvAPIWrapper`) | **Compatible** (LGPL-3.0 §§ 2(b), 3 permit combination/conveyance under GPL-3.0) | Include LGPL-3.0 notice, copyright (`Soroush Falahati`), and repo URL in `THIRD_PARTY_NOTICES.md`. |
| **`NAudio.Wasapi`** | `2.2.1` | `PreySense.Lighting` | **MIT** | **Compatible** | Notice in `THIRD_PARTY_NOTICES.md`. |
| **`NAudio.Core`** | `2.2.1` | Transitive via `NAudio.Wasapi` | **MIT** | **Compatible** | Covered under NAudio notice in `THIRD_PARTY_NOTICES.md`. |
| **`CommunityToolkit.Mvvm`** | `8.4.2` | `PreySense.Frontend` | **MIT** | **Compatible** | Notice in `THIRD_PARTY_NOTICES.md`. |
| **`System.Management`** | `10.0.2` | `PreySense.Core` (transitively `Overlay`, `Frontend`) | **MIT** | **Compatible** | Notice in `THIRD_PARTY_NOTICES.md`. |
| **`System.Security.Cryptography.ProtectedData`** | `10.0.0` | `PreySense.Core` | **MIT** | **Compatible** | Notice in `THIRD_PARTY_NOTICES.md`. |
| **`System.ServiceProcess.ServiceController`** | `10.0.0` | `PreySense.Core` (transitively `Overlay`, `Frontend`) | **MIT** | **Compatible** | Notice in `THIRD_PARTY_NOTICES.md`. |
| **`System.CodeDom`** | `10.0.2` | Transitive via `System.Management` | **MIT** | **Compatible** | Covered under .NET Extensions notice. |
| **`System.Diagnostics.EventLog`** | `10.0.0` | Transitive via `System.ServiceProcess.ServiceController` | **MIT** | **Compatible** | Covered under .NET Extensions notice. |

### 4.2 Test-Only & Build-Tool NuGet Packages (`PreySense.Tests`, Not Shipped in `PreySense.exe`)

| Package | Version | License | Verdict |
| --- | --- | --- | --- |
| `MSTest`, `MSTest.TestFramework`, `MSTest.TestAdapter`, `MSTest.Analyzers` | `4.0.2` | **MIT** | Compatible (test-only) |
| `Microsoft.NET.Test.Sdk`, `Microsoft.TestPlatform.AdapterUtilities`, `ObjectModel`, `TestHost` | `18.0.1` | **MIT** | Compatible (test-only) |
| `Microsoft.Testing.Platform`, `MSBuild`, `Telemetry`, `TrxReport`, `TrxReport.Abstractions`, `VSTestBridge` | `2.0.2` | **MIT** | Compatible (test-only) |
| `Microsoft.CodeCoverage` | `18.0.1` | **MIT** | Compatible (test-only) |
| `Microsoft.ApplicationInsights` | `2.23.0` | **MIT** | Compatible (test-only) |
| `Microsoft.DiaSymReader` | `2.0.0` | **MIT** | Compatible (test-only) |
| `Microsoft.Extensions.DependencyModel` | `6.0.2` | **MIT** | Compatible (test-only) |
| `Newtonsoft.Json` | `13.0.3` | **MIT** | Compatible (test-only) |
| `Microsoft.Testing.Extensions.CodeCoverage` | `18.1.0` | **Microsoft Software License Terms** (`.NET Library`) | **Not GPL-compatible if distributed**, **safe as test-only** dev dependency (excluded from `PreySense.exe` / publish output). |

### 4.3 Source-Incorporated Third-Party Works, Bundled Binaries & System Libraries Audit

| Component / Artifact | Origin & Details | License | GPL-3.0-or-later Verdict & Notes |
| --- | --- | --- | --- |
| **RaptorSense Lighting/Audio/Input/Layout/Profiles** | `aaronparayil/RaptorSense` (`5fa59de`, v1.9.1+) | **GPL-3.0-or-later** | Primary reason for PreySense's v3.4.3 license transition; retain original copyright/GPL headers. |
| **`KeyMap.cs`** | `Order52/truesense` (via RaptorSense) | **MIT** | Compatible; retain TrueSense MIT notice in file header and `THIRD_PARTY_NOTICES.md`. |
| **Lucide Icons** | `PreySense.Frontend/Styles/LucideIcons.xaml`, `tools/lucide-svg/` | **ISC** + **MIT** (Feather subset) | Compatible; retain existing notice in `THIRD_PARTY_NOTICES.md`. |
| **`OemUsbKeyboardLayouts.json(.gz)`** | `PreySense.Core/Resources/Rgb/` — USB HID slot tables for Acer/Darfon/Sunrex keyboards | PreySense project work | Compatible. |
| **`PreySenseDriver.sys`** | `PreySense.Core/Resources/PreySenseDriver.sys` (`50,216` bytes, `Low-Level Driver` v3.0.0.0, SHA-256 `16f83f056177c4ec24c7e99d01ca9d9d6713bd0497eeedb777a3ffefa99c97f0`, signed by **TechPowerUp LLC**, `Copyright 2004-2020 (c). All rights reserved.`) | **Proprietary / No source or OSI license** | **ACTION REQUIRED (Compliance Gap):** Embedded via `<EmbeddedResource>` in `PreySense.Core.csproj` and invoked via custom IOCTLs (`0x80006430`–`0x8000649C`). Does not qualify as a GPLv3 § 1 System Library or § 5 aggregate while bundled inside `PreySense.exe`. **Remediation:** Replace with an open-source signed driver (e.g., GPL-compatible WDK driver / PawnIO with source) or remove embedded binary and support an externally installed driver interface. |
| **`test_tools/fixtures/DevGame.exe`** | 258-byte dummy `MZ` stub in `test_tools/fixtures/` | PreySense test fixture | Test-only; not distributed. |
| **Windows OS & NVIDIA Driver DLLs (P/Invoke)** | `user32.dll`, `kernel32.dll`, `advapi32.dll`, `setupapi.dll`, `shell32.dll`, `gdi32.dll`, `cfgmgr32.dll`, `PowrProf.dll`, `nvapi64.dll`, `nvml.dll` | OS / Driver System Libraries | Excluded from Corresponding Source under GPLv3 § 1 ("System Libraries"). |

---

## 5. Upstream Contribution Proposals (`aaronparayil/RaptorSense`)

Cleanly scoped, self-contained PR proposals for upstream `RaptorSense` are documented in [`docs/upstream-prs/`](../upstream-prs/README.md):

1. **[PR 01 — N-Zone `ZoneLayout` & Generalized `ZoneEffect` (3-Zone, 4-Zone, N-Zone)](../upstream-prs/01-n-zone-layout-and-zone-effects.md):** Replaces hardcoded 4-zone assumptions in `FourZoneLayout`, `ZoneEffect`, `SirenEffect`, `LevelMeterEffect`, and `StartupShow` with `ZoneLayout.Average`/`Spread`, adding zero-allocation span overloads and supporting 3-zone laptops (`PT314-51s`) cleanly.
2. **[PR 02 — `ILightingTransportSink` & Idle/Static Loop Suppression](../upstream-prs/02-transport-sink-and-idle-suppression.md):** Decouples `EffectEngine` from `Ph16Keyboard` so per-key USB, ENE, WMI 4-zone (`ZoneStreamer`), and lightbars share one rendering loop with per-sink rate limits and zero CPU wakeups on `Static` or `KeyboardEffect`.
3. **[PR 03 — `SpectrumAnalyzer` Zero-Alloc & Bounds Fixes, PCM Loopback Fix, and `AnimationEffect.UsesAudio` Gating](../upstream-prs/03-audio-spectrum-and-lazy-gating-fixes.md):** Fixes `GetBands(0)` crash, eliminates per-frame `double[]`/`float[]` allocations, adds 24/32-bit integer PCM & `Extensible` subformat decoding in `LoopbackSpectrum`, and fixes `AnimationEffect.UsesAudio` when `PinnedFrame >= 0`.
4. **[PR 04 — `ProfileStore` Atomic Writes, Injectable Root & Reserved Filename Hardening](../upstream-prs/04-profile-and-animation-store-hardening.md):** Brings `.tmp` + `File.Move` atomic persistence to `ProfileStore`, allows injectable storage roots in `ProfileStore` and `Profile.ApplyTo`, sanitizes Windows reserved names (`CON`, `NUL`, etc.), and disposes `MemoryStream` in `SharedAnimations`.
