// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting.Audio;

/// <summary>Live analysis of the audio the computer is playing.</summary>
public interface IAudioSpectrum : IDisposable
{
    /// <summary>Levels 0..1 for <paramref name="count"/> log-spaced bands from low to high frequency.</summary>
    float[] GetBands(int count);

    /// <summary>
    /// Writes levels 0..1 for <paramref name="destination"/>.Length log-spaced bands without allocating when implemented.
    /// </summary>
    void CopyBands(Span<float> destination)
    {
        if (destination.IsEmpty) return;
        GetBands(destination.Length).AsSpan(0, destination.Length).CopyTo(destination);
    }

    /// <summary>Bass level 0..1, from the most recent <see cref="GetBands"/> call.</summary>
    float Bass { get; }

    /// <summary>Overall level 0..1, from the most recent <see cref="GetBands"/> call.</summary>
    float Level { get; }

    /// <summary>Absolute output volume 0..1, from the most recent <see cref="GetBands"/> call.</summary>
    float Volume { get; }
}
