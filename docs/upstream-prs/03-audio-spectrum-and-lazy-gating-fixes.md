# PR 03: `SpectrumAnalyzer` Zero-Alloc & Bounds Fixes, PCM Loopback Fix, and Lazy Audio Gating

- **Target upstream baseline:** `aaronparayil/RaptorSense@5fa59de`
- **Files touched:**
  - `src/RaptorSense.Core/Audio/SpectrumAnalyzer.cs`
  - `src/RaptorSense.Core/Audio/LoopbackSpectrum.cs`
  - `src/RaptorSense.Core/Lighting/KeyAnimation.cs`
  - `src/RaptorSense.App/AnimationsPanel.cs`

## Issues Found in `5fa59de`

1. **`SpectrumAnalyzer.GetBands(int count)` crashes on `count <= 0`:**
   `var raw = new double[count]; ... double loudest = raw.Max();` (`SpectrumAnalyzer.cs:72,92`) throws `InvalidOperationException` when `count == 0` and `OverflowException` when `count < 0`.
2. **Per-frame heap allocations in `SpectrumAnalyzer`:**
   At 60 FPS, `GetBands` allocates a new `double[count]` (`raw`) and a new `float[count]` (`(float[])smoothed.Clone()`) every frame (`SpectrumAnalyzer.cs:72,110`). Also `Add(ReadOnlySpan<float>)` loops element-by-element with `% FftSize` instead of slicing into `ring`.
3. **`LoopbackSpectrum.OnData` sample-format gap (`LoopbackSpectrum.cs:42-55`):**
   `bool isFloat = format.Encoding == WaveFormatEncoding.IeeeFloat || (format.Encoding == WaveFormatEncoding.Extensible && bytesPerSample == 4);` treats **all** 32-bit `WaveFormatExtensible` streams as IEEE float (breaking 32-bit integer PCM endpoints) and lacks 24-bit integer PCM (`bytesPerSample == 3`) decoding, silently misreading samples.
4. **`AnimationEffect.UsesAudio` ignores `PinnedFrame` (`KeyAnimation.cs:233`):**
   `UsesAudio => animation is { Music: not MusicReaction.None };` returns `true` even while a still frame is pinned (`pinned >= 0`) in the editor, even though `Render()` returns early at line 269 without touching `ctx.Audio` (verified by `MusicAnimationTests.A_frame_being_edited_stays_still_and_asks_for_no_audio`).

## Proposed Fixes

### 1. `SpectrumAnalyzer.cs`: Reusable scratch buffers, span `CopyBands`, and `count <= 0` guard

```csharp
double[] rawScratch = [];

public float[] GetBands(int count, bool silent = false)
{
    if (count <= 0) return [];
    var result = new float[count];
    CopyBands(result, silent);
    return result;
}

public void CopyBands(Span<float> destination, bool silent = false)
{
    int count = destination.Length;
    if (count == 0) return;
    if (smoothed.Length != count) smoothed = new float[count];
    if (rawScratch.Length < count) rawScratch = new double[count];
    var raw = rawScratch.AsSpan(0, count);
    raw.Clear();
    ...
    double loudest = 0;
    for (int i = 0; i < count; i++)
        if (raw[i] > loudest) loudest = raw[i];
    ...
    smoothed.CopyTo(destination);
}
```

And in `Add(ReadOnlySpan<float> samples)`:

```csharp
if (samples.Length >= FftSize)
{
    samples[^FftSize..].CopyTo(ring);
    ringPos = 0;
    return;
}
int tail = Math.Min(samples.Length, FftSize - ringPos);
samples[..tail].CopyTo(ring.AsSpan(ringPos));
if (tail < samples.Length) samples[tail..].CopyTo(ring);
ringPos = (ringPos + samples.Length) % FftSize;
```

### 2. `LoopbackSpectrum.cs`: Accurate `WaveFormatExtensible` subformat & 24/32-bit PCM support

```csharp
static readonly Guid SubtypeIeeeFloat = new("00000003-0000-0010-8000-00aa00389b71");

bool isFloat = format.Encoding == WaveFormatEncoding.IeeeFloat
    || (format is WaveFormatExtensible ext && ext.SubFormat == SubtypeIeeeFloat);
```

And decode by `bytesPerSample`:
- `isFloat && bytesPerSample == 4`: `BitConverter.ToSingle(e.Buffer, at)`
- `!isFloat && bytesPerSample == 2`: `BitConverter.ToInt16(e.Buffer, at) / 32768f`
- `!isFloat && bytesPerSample == 3`: `(sbyte)e.Buffer[at + 2] * (1f / 128f) + ((e.Buffer[at + 1] << 8 | e.Buffer[at]) / 8388608f)` (or `((e.Buffer[at] | (e.Buffer[at + 1] << 8) | ((sbyte)e.Buffer[at + 2] << 16)) / 8388608f)`)
- `!isFloat && bytesPerSample == 4`: `BitConverter.ToInt32(e.Buffer, at) / 2147483648f`

### 3. `KeyAnimation.cs`: `AnimationEffect.UsesAudio`

```csharp
public bool UsesAudio => pinned < 0 && animation is { Music: not MusicReaction.None };
```

This keeps audio capture completely disposed while editing a pinned still frame, removing the need for special-case workarounds in `AnimationsPanel.EnsureAudio()`.
