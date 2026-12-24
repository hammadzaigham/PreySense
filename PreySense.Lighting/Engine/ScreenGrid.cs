// Copyright (C) 2026 PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting.Engine;

namespace PreySense.Lighting;

/// <summary>Render-thread state shared by all outputs. Only reduced colors cross from GPU to CPU.</summary>
internal sealed class ScreenGrid : IDisposable
{
    internal static readonly ScreenGrid Dark = new();
    internal const int Width = 48, Height = 24, MaxFps = 15, StillFps = 5;
    readonly int[] _samples = new int[Width * Height];
    readonly Rgb[] _colors = new Rgb[Width * Height];
    IScreenCapture? _capture;
    double _nextSample;
    bool _initialized;
    bool _settling;
    double _lastChange;
    public bool IsStill { get; private set; }

    public void Update(double now, int fps, Func<IScreenCapture> factory)
    {
        if (now + 0.001 < _nextSample) return;
        try
        {
            _capture ??= factory();
            bool fresh = _capture.TrySample(_samples);
            if (fresh) _lastChange = now;
            IsStill = !fresh && now - _lastChange >= 0.6;
            _nextSample = now + 1.0 / (IsStill ? Math.Min(StillFps, fps) : fps);
            // Settle the last blend once when motion stops, then keep the cached colors.
            if (!fresh && !_settling) return;
            _settling = fresh && _initialized;

            for (int i = 0; i < _samples.Length; i++)
            {
                int c = _samples[i];
                Rgb target = new((byte)(c >> 16), (byte)(c >> 8), (byte)c);
                _colors[i] = _initialized && fresh ? Rgb.Lerp(_colors[i], target, 0.72) : target;
            }
            _initialized = true;
        }
        catch
        {
            // Display switches, locking and driver resets invalidate duplication. Reopen on demand.
            Dispose();
            _nextSample = now + 3;
            throw;
        }
    }

    internal Rgb Average(int left, int top, int right, int bottom)
    {
        int r = 0, g = 0, b = 0;
        for (int y = top; y < bottom; y++)
        for (int x = left; x < right; x++)
        {
            var c = _colors[y * Width + x];
            r += c.R;
            g += c.G;
            b += c.B;
        }
        int n = (right - left) * (bottom - top);
        return new((byte)(r / n), (byte)(g / n), (byte)(b / n));
    }

    public void Dispose()
    {
        _capture?.Dispose();
        _capture = null;
        _initialized = false;
        _settling = false;
        IsStill = false;
        _lastChange = 0;
        _nextSample = 0;
        Array.Clear(_samples);
        Array.Clear(_colors);
    }
}
