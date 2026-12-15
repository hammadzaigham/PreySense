// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting.Engine;

/// <summary>
/// Faithful software previews for built-in zone hardware effects that do not have an upstream
/// equivalent (<c>kb-zoom</c> / HW:5 and <c>kb-disco</c> / HW:7).
/// </summary>
public sealed class HardwareZoomPreviewEffect : ZoneEffect
{
    private const double PeriodSeconds = 2.0;

    public override string Id => "kb-zoom";
    public override string Name => "Zoom (Hardware)";
    public override string Category => EffectCategory.Keyboard;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        double t = Math.Max(0.0, ctx.Time);
        int cycle = (int)Math.Floor(t / PeriodSeconds);
        double phase = (t / PeriodSeconds) - cycle;
        double envelope = phase < 0.5 ? phase * 2.0 : (1.0 - phase) * 2.0;
        double reach = envelope * 1.25;

        // Every cycle switches to a distinct vibrant color, expanding from middle to edges and back.
        var color = Rgb.FromHsv((cycle * 137.508 + 185.0) % 360.0);
        int count = zones.Length;
        double mid = (count - 1) * 0.5;
        for (int z = 0; z < count; z++)
        {
            double dist = mid <= 0.0 ? 0.0 : Math.Abs(z - mid) / mid;
            double level = Smooth((reach - dist * 0.72) / 0.42);
            zones[z] = color.Scale(level);
        }
    }
}

/// <summary>
/// Faithful software preview for built-in zone Disco (<c>kb-disco</c> / HW:7):
/// two random zones lit up at once in contrasting random vibrant colors.
/// </summary>
public sealed class HardwareDiscoPreviewEffect : ZoneEffect
{
    private const double StepSeconds = 0.34;

    public override string Id => "kb-disco";
    public override string Name => "Disco (Hardware)";
    public override string Category => EffectCategory.Keyboard;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        if (count <= 0)
            return;

        double stepPos = Math.Max(0.0, ctx.Time) / StepSeconds;
        int tick = (int)Math.Floor(stepPos);
        double phase = stepPos - tick;
        double pulse = 1.0 - 0.16 * phase;

        uint hZ0 = Hash((uint)tick, 11u);
        uint hZ1 = Hash((uint)tick, 37u);
        uint hC0 = Hash((uint)tick, 73u);
        uint hC1 = Hash((uint)tick, 139u);

        int z0 = (int)(hZ0 % (uint)count);
        double hue0 = (hC0 / (double)uint.MaxValue) * 360.0;
        zones[z0] = Rgb.FromHsv(hue0).Scale(pulse);

        if (count >= 2)
        {
            int z1 = (z0 + 1 + (int)(hZ1 % (uint)(count - 1))) % count;
            double hue1 = (hue0 + 70.0 + (hC1 / (double)uint.MaxValue) * 220.0) % 360.0;
            zones[z1] = Rgb.FromHsv(hue1).Scale(pulse);
        }
    }

    private static uint Hash(uint a, uint b)
    {
        unchecked
        {
            uint x = a * 0x9E3779B1u + b * 0x85EBCA77u + 0xC2B2AE3Du;
            x ^= x >> 16;
            x *= 0x7FEB352Du;
            x ^= x >> 15;
            x *= 0x846CA68Bu;
            x ^= x >> 16;
            return x;
        }
    }
}
