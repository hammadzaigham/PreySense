// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting;

// More effects for zone keyboards (Nitro 5, Helios Neo, PT314-51s, ENE keyboards). They think in zones and move slowly
// and smoothly: none of them flashes, and the keyboard's brightness changes gently enough to pass the screen flash rule.

// ---- Animated ----

/// <summary>The zones breathe in and out one after another, so the breath travels from left to right.</summary>
public sealed class ZoneBreathingWaveEffect : ZoneEffect
{
    public override string Id => "nitro-breathe-wave";
    public override string Name => "Breathing wave";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        for (int z = 0; z < count; z++)
        {
            double breath = Smooth((1 + Math.Sin(ctx.Time * 1.6 - z * 0.9)) / 2);
            zones[z] = ctx.Primary(U(z, count)).Scale(0.12 + 0.88 * breath);
        }
    }
}

/// <summary>Colour 1 and colour 2 take turns on neighbouring zones and slide across the keyboard, blending as they go.</summary>
public sealed class ColourChaseEffect : ZoneEffect
{
    public override string Id => "nitro-chase";
    public override string Name => "Colour chase";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        for (int z = 0; z < count; z++)
        {
            double mix = (1 + Math.Cos((ctx.Time * 0.8 - z) * Math.PI)) / 2;
            zones[z] = Rgb.Lerp(ctx.Primary(U(z, count)), ctx.Secondary(U(z, count)), Smooth(mix));
        }
    }
}

/// <summary>Soft pastel colours that wander slowly, each zone on its own.</summary>
public sealed class PastelDreamEffect : ZoneEffect
{
    public override string Id => "nitro-pastel";
    public override string Name => "Pastel dream";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        for (int z = 0; z < zones.Length; z++)
            zones[z] = Rgb.FromHsv(720 * EffectMath.Noise(z * 0.4, ctx.Time * 0.08), 0.35);
    }
}

/// <summary>A comet in colour 1 crosses from left to right with a long tail, over a faint glow of colour 2.</summary>
public sealed class ZoneCometEffect : ZoneEffect
{
    public override string Id => "nitro-comet";
    public override string Name => "Comet";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        const double Period = 2.6;
        int count = zones.Length;
        double phase = ctx.Time / Period % 1;
        if (phase < 0) phase += 1;
        double head = phase * (count + 3) - 1;   // from just off the left edge until the tail has left the right one
        for (int z = 0; z < count; z++)
        {
            double behind = head - z;
            double level = behind >= 0 ? Math.Exp(-behind * 1.1) : Math.Max(0, 1 + behind * 3);
            zones[z] = Rgb.Lerp(ctx.Secondary(U(z, count)).Scale(0.12), ctx.Primary(U(z, count)), level);
        }
    }
}

// ---- Nature ----

/// <summary>Green, teal and violet curtains of light drifting over the keyboard.</summary>
public sealed class NorthernLightsEffect : ZoneEffect
{
    static readonly Rgb Green = new(20, 255, 120), Teal = new(0, 190, 200), Violet = new(140, 40, 255);

    public override string Id => "nitro-aurora";
    public override string Name => "Northern lights";
    public override string Category => EffectCategory.Nature;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        for (int z = 0; z < zones.Length; z++)
        {
            var color = Rgb.Lerp(Green, Teal, EffectMath.Noise(z * 0.5, ctx.Time * 0.25));
            color = Rgb.Lerp(color, Violet, Smooth((EffectMath.Noise(z * 0.7 + 11, ctx.Time * 0.18) - 0.55) / 0.35));
            zones[z] = color.Scale(0.35 + 0.65 * EffectMath.Noise(z * 0.9 + 5, ctx.Time * 0.4));
        }
    }
}

/// <summary>Deep green leaves with patches of sunlight moving through them.</summary>
public sealed class ForestLightEffect : ZoneEffect
{
    static readonly Rgb Leaves = new(10, 90, 20), Sunlight = new(190, 230, 60);

    public override string Id => "nitro-forest";
    public override string Name => "Forest light";
    public override string Category => EffectCategory.Nature;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        for (int z = 0; z < zones.Length; z++)
        {
            double sun = Smooth((EffectMath.Noise(z * 0.8, ctx.Time * 0.3) - 0.5) / 0.35);
            zones[z] = Rgb.Lerp(Leaves, Sunlight, sun * 0.8);
        }
    }
}

/// <summary>A dark blue night sky where a zone now and then brightens slowly like a star, and fades again.</summary>
public sealed class StarryNightEffect : ZoneEffect
{
    static readonly Rgb Night = new(5, 10, 60), Star = new(200, 210, 255);

    public override string Id => "nitro-stars";
    public override string Name => "Starry night";
    public override string Category => EffectCategory.Nature;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        for (int z = 0; z < zones.Length; z++)
        {
            double twinkle = Math.Max(0, EffectMath.Noise(z * 3.1 + 2, ctx.Time * 0.6) - 0.6) / 0.4;
            zones[z] = Rgb.Lerp(Night, Star, Smooth(twinkle));
        }
    }
}

/// <summary>A warm, gently wavering glow, like a room lit by candles.</summary>
public sealed class ZoneCandlelightEffect : ZoneEffect
{
    static readonly Rgb Low = new(255, 100, 10), High = new(255, 175, 70);

    public override string Id => "nitro-candle";
    public override string Name => "Candlelight";
    public override string Category => EffectCategory.Nature;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        for (int z = 0; z < zones.Length; z++)
        {
            double flame = 0.7 * EffectMath.Noise(z * 0.5, ctx.Time * 1.4) + 0.3 * EffectMath.Noise(z * 1.7 + 3, ctx.Time * 3.2);
            zones[z] = Rgb.Lerp(Low, High, flame).Scale(0.6 + 0.35 * flame);
        }
    }
}

// ---- Music ----

/// <summary>A level meter: the louder the music, the more zones light, from green on the left to red on the right.</summary>
public sealed class LevelMeterEffect : ZoneEffect
{
    readonly float[] bandScratch = new float[MaxZones];
    double shown;

    public override string Id => "nitro-music-meter";
    public override string Name => "Level meter";
    public override string Category => EffectCategory.Music;
    public override bool UsesAudio => true;

    /// <summary>0 silent .. 1 loud, as shown now.</summary>
    public double Shown => shown;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        if (ctx.Audio is null) return;
        int count = zones.Length;
        ctx.Audio.CopyBands(bandScratch.AsSpan(0, count));   // refreshes Volume
        double level = Math.Clamp(ctx.Audio.Volume, 0, 1);
        double dt = Math.Clamp(ctx.DeltaTime, 0, 0.2);
        // Rises quickly but not at once, and falls slowly: the meter moves, it doesn't flicker.
        shown += level > shown ? Math.Min(level - shown, dt * 4) : Math.Max(level - shown, -dt * 1.2);
        double fill = shown * count;
        for (int z = 0; z < count; z++)
        {
            double hue = count <= 1 ? 120 * (1 - shown) : 120.0 * (count - 1 - z) / (count - 1);
            zones[z] = Rgb.FromHsv(hue).Scale(0.06 + 0.94 * Math.Clamp(fill - z, 0, 1));
        }
    }
}

/// <summary>The colours flow across the keyboard, faster and a little brighter the louder the music plays.</summary>
public sealed class MusicFlowEffect : ZoneEffect
{
    readonly float[] bandScratch = new float[MaxZones];
    double hue, shown;

    public override string Id => "nitro-music-flow";
    public override string Name => "Music flow";
    public override string Category => EffectCategory.Music;
    public override bool UsesAudio => true;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        if (ctx.Audio is null) return;
        ctx.Audio.CopyBands(bandScratch.AsSpan(0, zones.Length));
        double dt = Math.Clamp(ctx.DeltaTime, 0, 0.2);
        double level = Math.Clamp(ctx.Audio.Level * 1.6, 0, 1);
        shown += (level - shown) * Math.Clamp(dt * 2, 0, 1);
        hue = (hue + dt * (10 + 160 * shown)) % 360;
        for (int z = 0; z < zones.Length; z++)
        {
            double h = hue + z * 25;
            var color = ctx.Settings.AutoColor
                ? Rgb.FromHsv(h)
                : Rgb.Lerp(ctx.Settings.Color, ctx.Settings.Color2, (1 + Math.Sin(h * Math.PI / 180)) / 2);
            zones[z] = color.Scale(0.55 + 0.45 * shown);
        }
    }
}

// ---- Typing ----

/// <summary>Every key you press moves the whole keyboard a little further round the rainbow.</summary>
public sealed class TypingRainbowEffect : ZoneEffect
{
    const double DegreesPerKey = 18;

    double target, shown;

    public override string Id => "nitro-type-rainbow";
    public override string Name => "Typing rainbow";
    public override string Category => EffectCategory.Typing;
    public override bool UsesKeys => true;

    /// <summary>The hue shown now, in degrees from where it started (not wrapped).</summary>
    public double Hue => shown;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        foreach (int _ in ctx.Presses) target += DegreesPerKey;
        shown += (target - shown) * Math.Clamp(ctx.DeltaTime * 4, 0, 1);
        for (int z = 0; z < zones.Length; z++) zones[z] = Rgb.FromHsv(shown + z * 12).Scale(0.85);
    }
}
