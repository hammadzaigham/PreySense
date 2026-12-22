// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting.Layout;

namespace PreySense.Lighting.Engine;

/// <summary>Physical lighting target category for multi-device orchestration and sync.</summary>
public enum LightingSinkKind
{
    PerKeyKeyboard,
    ZoneKeyboard,
    LightBar,
    CoverLogo,
    ModeKey,
}

/// <summary>Determines whether a sink follows the engine's active effect or holds its own independent state.</summary>
public enum LightingSinkSyncMode
{
    SyncWithKeyboard,
    IndependentStatic,
    IndependentHardwareEffect,
    IndependentSoftwareEffect,
    Off,
    /// <summary>Device is managed independently outside the unified keyboard render loop.</summary>
    External,
}

/// <summary>Per-sink synchronization and independent fallback configuration.</summary>
public sealed record LightingSinkConfig
{
    public LightingSinkSyncMode SyncMode { get; init; } = LightingSinkSyncMode.SyncWithKeyboard;

    /// <summary>Optional per-sink brightness override (0..100). Null inherits the engine's global brightness.</summary>
    public int? BrightnessPercent { get; init; }

    public Rgb StaticColor { get; init; } = Rgb.PredatorTeal;

    /// <summary>Optional per-LED colors for independent static mode (for multi-zone bars or zone keyboards).</summary>
    public IReadOnlyList<Rgb>? StaticLedColors { get; init; }

    public int HardwareModeId { get; init; }

    public Rgb HardwareColor { get; init; } = Rgb.PredatorTeal;

    public int HardwareSpeedPercent { get; init; } = 50;

    public int HardwareDirection { get; init; }

    public bool HardwareRandomColors { get; set; }

    /// <summary>Independent software effect instance for <see cref="LightingSinkSyncMode.IndependentSoftwareEffect"/>.</summary>
    public IEffect? SoftwareEffect { get; init; }

    /// <summary>Effect parameters for <see cref="SoftwareEffect"/>.</summary>
    public EffectSettings? SoftwareEffectSettings { get; init; }
}

/// <summary>
/// Transport-agnostic lighting output target implemented by PreySense.Core adapters
/// (USB per-key, ENE 4-zone, EC/WMI 3/4-zone, HID lightbars, cover logos, Turbo/Mode key).
/// </summary>
public interface ILightingTransportSink
{
    string DeviceId { get; }

    LightingSinkKind Kind { get; }

    int LedCount { get; }

    /// <summary>Upper bound on software-streamed frame rate (e.g., 60 USB per-key, 15 ENE, 10 EC/WMI, 30 HID bars/logos).</summary>
    int MaxTargetFps { get; }

    bool SupportsHardwareEffects { get; }

    /// <summary>Applies a 128-cell rendered <see cref="Frame"/> at <paramref name="brightnessPercent"/> (0..100).</summary>
    bool ApplyFrame(ReadOnlySpan<Rgb> frameCells, int brightnessPercent);

    /// <summary>Applies static per-LED colors (length matching <see cref="LedCount"/> or 1) at <paramref name="brightnessPercent"/> (0..100).</summary>
    bool ApplyStatic(IReadOnlyList<Rgb> ledColors, int brightnessPercent);

    /// <summary>Activates a built-in hardware effect on the target device using a device-native mode ID.</summary>
    bool ApplyHardwareEffect(int modeId, Rgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors);

    /// <summary>Activates a built-in <see cref="BuiltInEffect"/> when syncing with a keyboard hardware effect.</summary>
    bool ApplyBuiltInHardwareEffect(BuiltInEffect effect, Rgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors) =>
        ApplyHardwareEffect((int)effect, color, speedPercent, brightnessPercent, direction, randomColors);
}

/// <summary>Zero-allocation projection helpers from 128-cell <see cref="Frame"/> to sink LED buffers.</summary>
public static class FrameProjection
{
    /// <summary>
    /// Projects 128-cell <paramref name="frameCells"/> into <paramref name="destination"/> according to <paramref name="kind"/>.
    /// </summary>
    public static void ProjectToLeds(ReadOnlySpan<Rgb> frameCells, LightingSinkKind kind, Span<Rgb> destination)
    {
        if (destination.IsEmpty) return;

        switch (kind)
        {
            case LightingSinkKind.PerKeyKeyboard:
                int copy = Math.Min(frameCells.Length, destination.Length);
                frameCells[..copy].CopyTo(destination);
                if (copy < destination.Length) destination[copy..].Clear();
                break;

            case LightingSinkKind.ZoneKeyboard:
            case LightingSinkKind.LightBar:
                ZoneLayout.Average(frameCells, destination.Length, destination);
                break;

            case LightingSinkKind.CoverLogo:
            case LightingSinkKind.ModeKey:
            default:
                var single = AverageActiveColor(frameCells);
                destination.Fill(single);
                break;
        }
    }

    /// <summary>Computes a representative single-LED colour from lit key cells in <paramref name="frameCells"/>.</summary>
    public static Rgb AverageActiveColor(ReadOnlySpan<Rgb> frameCells)
    {
        long r = 0, g = 0, b = 0, lit = 0;
        var cells = KeyGeometry.Cells;
        for (int i = 0; i < cells.Count; i++)
        {
            int cell = cells[i];
            if ((uint)cell >= (uint)frameCells.Length) continue;
            var c = frameCells[cell];
            if (c == Rgb.Black) continue;
            r += c.R;
            g += c.G;
            b += c.B;
            lit++;
        }

        if (lit == 0) return Rgb.Black;
        return new Rgb((byte)(r / lit), (byte)(g / lit), (byte)(b / lit));
    }
}
