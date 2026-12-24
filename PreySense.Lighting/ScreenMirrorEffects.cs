// Copyright (C) 2026 PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting.Layout;

namespace PreySense.Lighting;

public sealed class ScreenMirrorEffect : KeyShader
{
    public override string Id => "screen-mirror";
    public override string Name => "Screen Mirror";
    public override string Category => EffectCategory.Screen;

    protected override Rgb Shade(int cell, double x, double y, in EffectContext ctx)
    {
        if (PhysicalLayout.ForCell(cell) is not { } rect) return Rgb.Black;
        double u = rect.CenterX / PhysicalLayout.Width, v = rect.CenterY / PhysicalLayout.Height;
        if (ctx.Screen == null) return Demo(u, v, ctx.RealTime);

        // Cover the key's footprint, including wide modifiers and the space bar.
        const double w = ScreenGrid.Width, h = ScreenGrid.Height;
        return ctx.Screen.Average((int)(rect.X * w / PhysicalLayout.Width), (int)(rect.Y * h / PhysicalLayout.Height),
            (int)Math.Ceiling((rect.X + rect.Width) * w / PhysicalLayout.Width),
            (int)Math.Ceiling((rect.Y + rect.Height) * h / PhysicalLayout.Height));
    }

    // Gallery thumbnails and offline previews have no access to desktop capture.
    internal static Rgb Demo(double u, double v, double time) =>
        Rgb.FromHsv(212 + 155 * u + 38 * Math.Sin(time * 1.4 + v * 3 + u * 4), 0.84, 1 - v * 0.45);
}

public sealed class ZoneScreenMirrorEffect : ZoneEffect
{
    public override string Id => "nitro-screen-mirror";
    public override string Name => "Screen Mirror";
    public override string Category => EffectCategory.Screen;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        for (int i = 0; i < zones.Length; i++)
            zones[i] = ctx.Screen?.Average(i * ScreenGrid.Width / zones.Length, 0,
                (i + 1) * ScreenGrid.Width / zones.Length, ScreenGrid.Height)
                ?? ScreenMirrorEffect.Demo(U(i, zones.Length), 0.5, ctx.RealTime);
    }
}
