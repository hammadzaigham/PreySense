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
/// independent zones lighting up randomly with different vibrant colors.
/// </summary>
public sealed class HardwareDiscoPreviewEffect : ZoneEffect
{
    private const double StepSeconds = 0.26;

    public override string Id => "kb-disco";
    public override string Name => "Disco (Hardware)";
    public override string Category => EffectCategory.Keyboard;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int tick = (int)Math.Floor(Math.Max(0.0, ctx.Time) / StepSeconds);
        for (int z = 0; z < zones.Length; z++)
        {
            uint h = Hash((uint)(tick + 17), (uint)(z + 31));
            uint gate = (h >> 16) & 0xFFu;
            if (gate < 55)
            {
                zones[z] = Rgb.Black;
                continue;
            }
            double hue = ((h & 0xFFFFu) / 65535.0) * 360.0;
            double level = 0.6 + 0.4 * (((h >> 24) & 0xFFu) / 255.0);
            zones[z] = Rgb.FromHsv(hue).Scale(level);
        }
    }

    private static uint Hash(uint a, uint b)
    {
        unchecked
        {
            uint h = a * 374761393u + b * 668265263u + 0x9E3779B9u;
            h = (h ^ (h >> 13)) * 1274126177u;
            return h ^ (h >> 16);
        }
    }
}
