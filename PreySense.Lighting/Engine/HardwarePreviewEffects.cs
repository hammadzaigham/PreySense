// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting.Engine;

/// <summary>
/// Faithful software previews for built-in zone hardware effects that do not have an upstream
/// equivalent (<c>kb-breathing</c> / HW:1, <c>kb-ripple</c> / HW:4, <c>kb-zoom</c> / HW:5,
/// <c>kb-snake</c> / HW:6, and <c>kb-disco</c> / HW:7).
/// </summary>
internal static class HardwarePreviewHash
{
    public static uint Mix(uint a, uint b)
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

public sealed class HardwareBreathingPreviewEffect : ZoneEffect
{
    private const double PeriodSeconds = 3.0;

    public override string Id => "kb-breathing";
    public override string Name => "Breathing (Hardware)";
    public override string Category => EffectCategory.Keyboard;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        double t = Math.Max(0.0, ctx.Time);
        int cycle = (int)Math.Floor(t / PeriodSeconds);
        double phase = (t / PeriodSeconds) - cycle;
        double level = 0.5 - 0.5 * Math.Cos(phase * 2.0 * Math.PI);

        // Hardware breathing cycles to a distinct vibrant color on each breath.
        var color = Rgb.FromHsv((185.0 + cycle * 137.508) % 360.0).Scale(level);
        Array.Fill(zones, color);
    }
}

/// <summary>
/// Faithful software preview for built-in zone Ripple (<c>kb-ripple</c> / HW:4):
/// starts in a random zone, spreads outward to every other zone in a color wave, then restarts in another random zone.
/// </summary>
public sealed class HardwareRipplePreviewEffect : ZoneEffect
{
    private const double CycleSeconds = 1.65;

    public override string Id => "kb-ripple";
    public override string Name => "Ripple (Hardware)";
    public override string Category => EffectCategory.Keyboard;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        if (count <= 0)
            return;

        double t = Math.Max(0.0, ctx.Time);
        int cycle = (int)Math.Floor(t / CycleSeconds);
        double phase = (t / CycleSeconds) - cycle;

        int origin = (int)(HardwarePreviewHash.Mix((uint)cycle, 29u) % (uint)count);
        if (cycle > 0 && count >= 2)
        {
            int prevOrigin = (int)(HardwarePreviewHash.Mix((uint)(cycle - 1), 29u) % (uint)count);
            if (origin == prevOrigin)
                origin = (origin + 1 + (int)(HardwarePreviewHash.Mix((uint)cycle, 53u) % (uint)(count - 1))) % count;
        }

        double baseHue = (185.0 + cycle * 137.508 + (HardwarePreviewHash.Mix((uint)cycle, 73u) % 60u)) % 360.0;
        double maxDist = Math.Max(1.0, Math.Max(origin, count - 1 - origin));
        double front = (phase / 0.68) * (maxDist + 0.6);
        double cycleFade = phase > 0.72 ? Smooth(1.0 - (phase - 0.72) / 0.28) : 1.0;

        for (int z = 0; z < count; z++)
        {
            double dist = Math.Abs(z - origin);
            double behind = front - dist;
            if (behind <= 0.0)
                continue;

            double attack = behind < 0.45 ? Smooth(behind / 0.45) : 1.0;
            double decay = Math.Exp(-Math.Pow(Math.Max(0.0, behind - 0.45) / 2.1, 2.0));
            double level = attack * decay * cycleFade;
            if (level <= 0.01)
                continue;

            double hue = (baseHue + dist * 48.0 + phase * 60.0) % 360.0;
            zones[z] = Rgb.FromHsv(hue).Scale(level);
        }
    }
}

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
/// Faithful software preview for built-in zone Snake/Meteor (<c>kb-snake</c> / HW:6):
/// sweeps back and forth across the zones with a fading tail, changing to a different color every round-trip (every other end).
/// </summary>
public sealed class HardwareSnakePreviewEffect : ZoneEffect
{
    private const double LegSeconds = 1.05;
    private const double TailSpan = 1.65;

    public override string Id => "kb-snake";
    public override string Name => "Snake (Hardware)";
    public override string Category => EffectCategory.Keyboard;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        if (count <= 0)
            return;

        double t = Math.Max(0.0, ctx.Time);
        int leg = (int)Math.Floor(t / LegSeconds);
        double phase = (t / LegSeconds) - leg;
        bool reverse = (leg & 1) == 1;

        double span = Math.Max(1.0, count - 1) + TailSpan * 0.6;
        double head = reverse
            ? (count - 1) - phase * span + TailSpan * 0.3
            : phase * span - TailSpan * 0.3;
        int colorCycle = leg / 2;
        var color = Rgb.FromHsv((185.0 + colorCycle * 137.508) % 360.0);

        for (int z = 0; z < count; z++)
        {
            double behind = reverse ? (z - head) : (head - z);
            if (behind < -0.55 || behind > TailSpan)
                continue;

            double level = behind < 0.0
                ? Smooth(1.0 + behind / 0.55)
                : Math.Pow(Math.Max(0.0, 1.0 - behind / TailSpan), 1.6);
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

        uint hZ0 = HardwarePreviewHash.Mix((uint)tick, 11u);
        uint hZ1 = HardwarePreviewHash.Mix((uint)tick, 37u);
        uint hC0 = HardwarePreviewHash.Mix((uint)tick, 73u);
        uint hC1 = HardwarePreviewHash.Mix((uint)tick, 139u);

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
}
