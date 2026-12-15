# PR 02: Decouple `EffectEngine` via `ILightingTransportSink` & Suppress Idle Loops

- **Target upstream baseline:** `aaronparayil/RaptorSense@5fa59de`
- **Files touched:**
  - `src/RaptorSense.Core/Lighting/EffectEngine.cs` (and new `ILightingTransportSink.cs`)
  - `src/RaptorSense.Core/Hardware/Ph16Keyboard.cs` (adapter implementing `ILightingTransportSink`)
  - `src/RaptorSense.App/ZoneStreamer.cs` (replaced by a zone sink registered on the engine)

## Motivation

In `5fa59de`:
1. `EffectEngine` is coupled directly to `Func<Ph16Keyboard?> openKeyboard` (`EffectEngine.cs:13`) and `Ph16Keyboard.MaxBrightness`. Consequently, 4-zone keyboards require a separate `ZoneStreamer` background `PeriodicTimer` loop polling `engine.CopyLatestFrame(frame)`, and lightbars/cover logos cannot participate in synchronized rendering.
2. `EffectEngine.Run()` renders and diffs frames at `TargetFps` (60 Hz) continuously even when displaying `StaticEffect`, `PaintedEffect` (unchanged), or `KeyboardEffect` (hardware-autonomous effect).
3. `EffectEngine.NeedsKeys` (`EffectEngine.cs:37`) returns `true` whenever `overlay is not null`, even if `effect is KeyboardEffect` (where overlays are ignored) or if `overlay.UsesKeys == false`.

## Proposed Design

Define a minimal, UI- and platform-agnostic transport contract in `RaptorSense.Lighting`:

```csharp
namespace RaptorSense.Lighting;

public enum LightingSinkKind { PerKeyKeyboard, ZoneKeyboard, LightBar, CoverLogo, ModeKey }

public interface ILightingTransportSink : IDisposable
{
    string DeviceId { get; }
    LightingSinkKind Kind { get; }
    int LedCount { get; }
    int MaxTargetFps { get; }
    bool SupportsHardwareEffects { get; }

    bool ApplyFrame(ReadOnlySpan<Rgb> frameCells, int brightnessPercent);
    bool ApplyStatic(IReadOnlyList<Rgb> ledColors, int brightnessPercent);
    bool ApplyHardwareEffect(int modeId, Rgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors);
}
```

### Engine Behavior Improvements

1. **Multi-sink dispatch with per-sink rate limiting:** One render thread evaluates the active effect once per tick and dispatches to registered sinks only when `now >= sinkNextDueMs` (respecting `sink.MaxTargetFps`, e.g., 60 FPS for `Ph16Keyboard`, 15 FPS for `EneKeyboard`, 10 FPS for WMI 4-zone, 30 FPS for HID lightbars), coalescing outdated frames.
2. **Idle & hardware-effect loop suppression:**
   - When `effect is KeyboardEffect` and active sinks support hardware effects, send `ApplyHardwareEffect` once (and only resend when settings/effect change), then park on an `AutoResetEvent` / `ManualResetEventSlim` until woken by a settings/effect change or `Stop()`.
   - When `effect` is static (`StaticEffect`, or `PaintedEffect` when not actively dirty) and the frame + brightness have already been sent to all sinks (with optional keep-alive timer where needed), avoid 60 FPS spin-rendering.
3. **Fix `NeedsKeys` and `Overlay` handling:**
   ```csharp
   public bool NeedsKeys => effect is not KeyboardEffect && (effect.UsesKeys || overlay is { UsesKeys: true });
   public bool NeedsAudio => effect is not KeyboardEffect && effect.UsesAudio;
   ```
   And skip rendering `overlay` inside `Run()` when `current is KeyboardEffect`.

## Upstream Benefits

- Eliminates `RaptorSense.App/ZoneStreamer.cs` as a duplicate timer loop.
- Cuts idle CPU usage to ~0% when users select `Static`, `Painted`, or built-in hardware effects.
- Enables synchronized multi-device effects (keyboard + rear lightbar) cleanly in both Avalonia `RaptorSense` and WPF `PreySense`.
