// Copyright (C) 2026 PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting;

/// <summary>A bank of violet clouds with a soft sheet of light rolling out from each strike.</summary>
public sealed class ThundercloudEffect : ZoneEffect
{
    public override string Id => "nitro-thundercloud";
    public override string Name => "Thundercloud";
    public override string Category => EffectCategory.Nature;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        double cycle = Math.Floor(ctx.Time / 5);
        double origin = (cycle * 0.618 + 0.15) % 1;
        double age = ctx.Time % 5 - 0.8 - EffectMath.Noise(cycle, 3) * 1.6;
        for (int z = 0; z < zones.Length; z++)
        {
            double u = U(z, zones.Length);
            double distance = Math.Abs(u - origin);
            double t = age - 0.95 * distance;
            double light = Smooth(t / 0.18) * Math.Exp(-Math.Max(0, t - 0.18) * 2.6) * (1 - 0.75 * distance);
            var cloud = Rgb.Lerp(new(7, 9, 38), new(74, 36, 130), EffectMath.Noise(u * 3 - ctx.Time * 0.4, 7));
            zones[z] = Rgb.Lerp(cloud, new(182, 212, 255), light);
        }
    }
}

/// <summary>Two distinct fronts meet, flare and recede. Each side needs an inner and an outer light.</summary>
public sealed class ZoneCollisionEffect : ZoneEffect
{
    public override string Id => "nitro-collision";
    public override string Name => "Collision";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        for (int z = 0; z < zones.Length; z++)
            zones[z] = CollisionEffect.Sample(z / (double)Math.Max(1, zones.Length - 1), 0, 0.38, ctx);
    }
}

public sealed class CollisionEffect : KeyShader
{
    public override string Id => "collision";
    public override string Name => "Collision";
    public override string Category => EffectCategory.Animated;

    protected override Rgb Shade(int cell, double x, double y, in EffectContext ctx) =>
        Sample(KeyGeometry.U(cell), Math.Abs(KeyGeometry.V(cell) - 0.5), 0.15, ctx);

    internal static Rgb Sample(double u, double rowDistance, double width, in EffectContext ctx)
    {
        double phase = ctx.Time % 3.6;
        double distance = Math.Abs(2 * u - 1);
        double front = Math.Abs(phase - 1.8) / 1.8;
        double offset = (distance - front + 0.32 * rowDistance) / width;
        double glow = Math.Exp(-offset * offset);
        double impact = Math.Exp(-Math.Pow((phase - 1.8) / 0.32, 2) - 4 * distance - rowDistance);
        var color = u < 0.5 ? ctx.Primary(0) : ctx.Secondary(0);
        return Rgb.Lerp(color.Scale(0.035 + 0.96 * glow), Rgb.White, impact);
    }
}

/// <summary>Chasing bulbs around the outside of the physical keyboard, leaving the middle dark.</summary>
public sealed class MarqueeEffect : KeyShader
{
    public override string Id => "marquee";
    public override string Name => "Marquee";
    public override string Category => EffectCategory.Patterns;

    protected override Rgb Shade(int cell, double x, double y, in EffectContext ctx)
    {
        double u = KeyGeometry.U(cell), v = KeyGeometry.V(cell);
        double along;
        if (v < 0.15) along = 18 * u;
        else if (v > 0.84) along = 23 + 18 * (1 - u);
        else if (u > 0.95) along = 18 + 5 * v;
        else if (u < 0.065) along = 41 + 5 * (1 - v);
        else return Rgb.Black;

        double pulse = (1 + Math.Cos(Math.Tau * (along / 4.6 - ctx.Time * 0.85))) / 2;
        return ctx.Primary(along / 46).Scale(0.06 + 0.94 * pulse * pulse);
    }
}

/// <summary>Sand drains through the waist, then gravity reverses for the next cycle.</summary>
public sealed class HourglassEffect : KeyShader
{
    public override string Id => "hourglass";
    public override string Name => "Hourglass";
    public override string Category => EffectCategory.Retro;

    protected override Rgb Shade(int cell, double x, double y, in EffectContext ctx)
    {
        double progress = ctx.Time % 8 / 8;
        int row = KeyGrid.Row(cell);
        if (ctx.Time % 16 >= 8) row = 5 - row;
        double radius = Math.Abs(x - KeyGeometry.Width / 2);
        double wall = 1.25 + 2.8 * (Math.Abs(row - 2.5) - 0.5);
        if (Math.Abs(radius - wall) < 0.56) return ctx.Secondary(0.5).Scale(0.55);
        if (radius > wall) return Rgb.Black;

        double depth = row < 3 ? row + 0.5 - 3 * progress : row - 5.5 + 3 * progress;
        double stream = radius < 0.8 && progress is > 0.02 and < 0.98
            ? 0.6 + 0.4 * Math.Cos(ctx.Time * 14 - row * 2) : 0;
        return ctx.Primary(0.5).Scale(Math.Max(stream, Math.Clamp(depth + 0.5, 0, 1)));
    }
}
