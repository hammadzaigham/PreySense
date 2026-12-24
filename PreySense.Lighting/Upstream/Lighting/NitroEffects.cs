// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting.Audio;
using PreySense.Lighting.Layout;

namespace PreySense.Lighting;

// Effects made for zone keyboards (3-zone, 4-zone, etc.), updated a few times a second.
// Per-key effects shrink to a blur of averages there, so these think in zones instead: each picks one colour per zone,
// and every key in a zone gets it (which is also exactly what the zone averages back to). They move slowly and
// smoothly, because EC/WMI keyboards take about ten updates a second.

/// <summary>An effect that sets one colour for each lighting zone (3, 4, or N zones via <see cref="EffectSettings.ZoneCount"/>).</summary>
public abstract class ZoneEffect : IEffect
{
    protected const int Zones = 4;
    protected const int MaxZones = ZoneLayout.MaxCachedZones;

    Rgb[] zones = new Rgb[Zones];

    public abstract string Id { get; }
    public abstract string Name { get; }
    public virtual string Category => EffectCategory.Animated;
    public virtual bool UsesAudio => false;
    public virtual bool UsesKeys => false;
    public virtual bool WorksAsOverlay => false;

    /// <summary>Fills <paramref name="zones"/> (left to right), which start black.</summary>
    protected abstract void RenderZones(Rgb[] zones, in EffectContext ctx);

    public void Render(Frame frame, in EffectContext ctx)
    {
        int zoneCount = Math.Clamp(ctx.Settings.ZoneCount, 1, MaxZones);
        if (zones.Length != zoneCount) zones = new Rgb[zoneCount];
        Array.Fill(zones, Rgb.Black);
        RenderZones(zones, ctx);
        ZoneLayout.Spread(zones, frame.MutableCells, zoneCount);
    }

    /// <summary>The zone's centre, 0 at the left edge to 1 at the right.</summary>
    protected static double U(int zone) => (zone + 0.5) / Zones;

    /// <summary>The zone's centre across <paramref name="zoneCount"/> zones, 0 at the left edge to 1 at the right.</summary>
    protected static double U(int zone, int zoneCount) => (zone + 0.5) / Math.Max(1, zoneCount);

    protected static double Smooth(double t)
    {
        t = Math.Clamp(t, 0, 1);
        return t * t * (3 - 2 * t);
    }
}

// ---- Animated ----

/// <summary>Each zone drifts slowly through the rainbow, a little ahead of its neighbour on the right.</summary>
public sealed class ColourDriftEffect : ZoneEffect
{
    public override string Id => "nitro-drift";
    public override string Name => "Colour drift";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        for (int z = 0; z < zones.Length; z++) zones[z] = Rgb.FromHsv(ctx.Time * 24 - z * 35);
    }
}

/// <summary>Colour 1 and colour 2 slide across the keyboard and back, with a soft edge between them.</summary>
public sealed class TwoToneSweepEffect : ZoneEffect
{
    public override string Id => "nitro-sweep";
    public override string Name => "Two-tone sweep";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        double edge = (Math.Sin(ctx.Time * 0.9) + 1) / 2 * (count + 1) - 0.5;   // -0.5 .. count+0.5: all one colour at each end
        for (int z = 0; z < count; z++)
            zones[z] = !ctx.Settings.AutoColor
                ? ctx.Palette(1 - Smooth(edge - z))
                : Rgb.Lerp(ctx.Settings.Color2, ctx.Primary(U(z, count)), Smooth(edge - z));
    }
}

/// <summary>One bright zone runs left and right with a fading tail, like a scanner.</summary>
public sealed class ScannerEffect : ZoneEffect
{
    public override string Id => "nitro-scanner";
    public override string Name => "Scanner";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        const double Period = 2.4;
        int count = zones.Length;
        double phase = ctx.Time / Period % 1;
        double position = (phase < 0.5 ? phase * 2 : 2 - phase * 2) * Math.Max(1, count - 1);   // 0 → count-1 → 0
        bool goingRight = phase < 0.5;
        for (int z = 0; z < count; z++)
        {
            double behind = goingRight ? position - z : z - position;   // > 0: the scanner has passed this zone
            double level = behind >= 0 ? Math.Exp(-behind * 1.6) : Math.Max(0, 1 + behind * 2.5);
            zones[z] = ctx.Primary(U(z, count)).Scale(Math.Max(0.04, level));
        }
    }
}

/// <summary>The zones fill up one by one, then empty, alternating colour 1 and colour 2.</summary>
public sealed class FillEffect : ZoneEffect
{
    public override string Id => "nitro-fill";
    public override string Name => "Fill and empty";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        double step = ctx.Time * 1.6;
        int cycle = (int)Math.Floor(step / (2 * count));
        double phase = step - cycle * 2 * count;   // 0..2*count: filling for the first half, emptying for the second
        var color = ctx.Palette((cycle % 4) / 3.0);
        for (int z = 0; z < count; z++)
        {
            double level = phase < count ? Smooth(phase - z) : 1 - Smooth(phase - count - z);
            zones[z] = (ctx.Settings.AutoColor ? Rgb.FromHsv(cycle * 70 + z * 20) : color).Scale(level);
        }
    }
}

/// <summary>Deep blue water swelling into teal and, now and then, foam.</summary>
public sealed class OceanEffect : ZoneEffect
{
    static readonly Rgb Deep = new(0, 20, 110), Teal = new(0, 170, 190), Foam = new(190, 255, 255);

    public override string Id => "nitro-ocean";
    public override string Name => "Ocean swell";
    public override string Category => EffectCategory.Nature;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        for (int z = 0; z < zones.Length; z++)
        {
            double swell = EffectMath.Noise(z * 0.55, ctx.Time * 0.35);
            double crest = Math.Max(0, EffectMath.Noise(z * 0.9 + 20, ctx.Time * 0.7) - 0.72) / 0.28;
            zones[z] = Rgb.Lerp(Rgb.Lerp(Deep, Teal, swell), Foam, crest * 0.7);
        }
    }
}

/// <summary>A bed of embers: each zone glows and flickers on its own.</summary>
public sealed class EmbersEffect : ZoneEffect
{
    public override string Id => "nitro-embers";
    public override string Name => "Embers";
    public override string Category => EffectCategory.Nature;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        for (int z = 0; z < zones.Length; z++)
        {
            double heat = 0.42 + 0.38 * EffectMath.Noise(z * 1.3, ctx.Time * 1.1) + 0.18 * EffectMath.Noise(z * 2.7 + 9, ctx.Time * 4.5);
            zones[z] = EffectMath.Fire(heat);
        }
    }
}

/// <summary>Colour 1 and colour 2 blend into each other like wax in a lava lamp.</summary>
public sealed class LavaLampEffect : ZoneEffect
{
    public override string Id => "nitro-lava";
    public override string Name => "Lava lamp";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        for (int z = 0; z < count; z++)
        {
            double mix = Smooth((EffectMath.Noise(z * 0.6 + 4, ctx.Time * 0.22) - 0.2) / 0.6);
            double glow = 0.55 + 0.45 * EffectMath.Noise(z * 0.8 + 30, ctx.Time * 0.3);
            zones[z] = (!ctx.Settings.AutoColor
                ? ctx.Palette(mix) : Rgb.Lerp(ctx.Primary(U(z, count)), ctx.Settings.Color2, mix)).Scale(glow);
        }
    }
}

/// <summary>Zones pop into random bright colours, one after another, and fade.</summary>
public sealed class PartyEffect : ZoneEffect
{
    const double StepSeconds = 0.45;

    readonly Rgb[] colors = new Rgb[MaxZones];
    readonly double[] litAt = new double[MaxZones];
    readonly Random random = new();
    long lastStep = -1;
    double lastTime;

    public override string Id => "nitro-party";
    public override string Name => "Party";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        if (ctx.Time < lastTime) { lastStep = -1; Array.Clear(litAt); }
        lastTime = ctx.Time;
        long step = (long)Math.Floor(ctx.Time / StepSeconds);
        if (step != lastStep)
        {
            lastStep = step;
            int zone = random.Next(count);
            colors[zone] = ctx.Settings.AutoColor
                ? Rgb.FromHsv(random.NextDouble() * 360)
                : ctx.Palette(random.NextDouble());
            litAt[zone] = ctx.Time;
        }
        for (int z = 0; z < count; z++)
        {
            double age = ctx.Time - litAt[z];
            zones[z] = colors[z].Scale(0.18 + 0.82 * Math.Exp(-age * 2.2));
        }
    }
}

/// <summary>A day in a minute: night, sunrise, daylight and sunset, moving from left to right.</summary>
public sealed class DayAndNightEffect : ZoneEffect
{
    static readonly (double At, Rgb Color)[] Sky =
    [
        (0.00, new Rgb(8, 8, 50)),       // night
        (0.20, new Rgb(40, 10, 90)),
        (0.30, new Rgb(255, 80, 20)),    // sunrise
        (0.40, new Rgb(255, 190, 90)),
        (0.55, new Rgb(120, 200, 255)),  // day
        (0.70, new Rgb(255, 150, 60)),
        (0.80, new Rgb(200, 30, 110)),   // sunset
        (0.90, new Rgb(30, 10, 80)),
        (1.00, new Rgb(8, 8, 50)),
    ];

    public override string Id => "nitro-day";
    public override string Name => "Day and night";
    public override string Category => EffectCategory.Nature;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        const double DaySeconds = 60;
        for (int z = 0; z < zones.Length; z++)
        {
            double t = (ctx.Time / DaySeconds - z * 0.03) % 1;   // the left of the keyboard sees the sun first
            if (t < 0) t += 1;
            zones[z] = SkyAt(t);
        }
    }

    public static Rgb SkyAt(double t)
    {
        for (int i = 1; i < Sky.Length; i++)
        {
            if (t > Sky[i].At) continue;
            var (fromAt, from) = Sky[i - 1];
            return Rgb.Lerp(from, Sky[i].Color, (t - fromAt) / (Sky[i].At - fromAt));
        }
        return Sky[^1].Color;
    }
}

/// <summary>Colour 1 on the left, colour 2 on the right, flashing in turn like a siren.</summary>
public sealed class SirenEffect : ZoneEffect
{
    public override string Id => "nitro-siren";
    public override string Name => "Siren";

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        const double Period = 1.0;
        double phase = ctx.Time / Period % 1;
        // Each side flashes twice in its half of the period.
        static double Flashes(double p) => p < 0.5 && (p % 0.25) < 0.14 ? 1 : 0.06;
        double left = Flashes(phase), right = Flashes((phase + 0.5) % 1);
        int count = zones.Length;
        int midLeft = count / 2;
        int midRight = (count + 1) / 2;
        for (int z = 0; z < count; z++)
        {
            double u = U(z, count);
            if (z < midLeft) zones[z] = ctx.Primary(u).Scale(left);
            else if (z >= midRight) zones[z] = ctx.Secondary(u).Scale(right);
            else zones[z] = EffectMath.Max(ctx.Primary(u).Scale(left * 0.45), ctx.Secondary(u).Scale(right * 0.45));
        }
    }
}

// ---- Music ----

/// <summary>Bass on the left, treble on the right: each zone lights with its part of the music.</summary>
public sealed class MusicZonesEffect : ZoneEffect
{
    readonly double[] shown = new double[MaxZones];
    readonly float[] bandScratch = new float[MaxZones];

    public override string Id => "nitro-music-zones";
    public override string Name => "Music zones";
    public override string Category => EffectCategory.Music;
    public override bool UsesAudio => true;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        if (ctx.Audio is null) return;
        int count = zones.Length;
        var bands = bandScratch.AsSpan(0, count);
        ctx.Audio.CopyBands(bands);
        double fall = Math.Clamp(ctx.DeltaTime * 3, 0, 1);   // rises at once, falls over about a third of a second
        for (int z = 0; z < count; z++)
        {
            double level = Math.Clamp(bands[z], 0, 1);
            shown[z] = level >= shown[z] ? level : shown[z] + (level - shown[z]) * fall;
            zones[z] = (!ctx.Settings.AutoColor
                ? ctx.Palette(shown[z]) : Rgb.Lerp(ctx.Primary(U(z, count)), ctx.Settings.Color2, shown[z])).Scale(0.08 + 0.92 * shown[z]);
        }
    }
}

/// <summary>The whole keyboard flashes on every beat and steps to a new colour.</summary>
public sealed class BeatColourEffect : ZoneEffect
{
    readonly BeatDetector beats = new();
    readonly float[] bandScratch = new float[MaxZones];
    double hue, flash;

    public override string Id => "nitro-beat";
    public override string Name => "Beat colour";
    public override string Category => EffectCategory.Music;
    public override bool UsesAudio => true;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        if (ctx.Audio is null) return;
        ctx.Audio.CopyBands(bandScratch.AsSpan(0, zones.Length));   // refreshes Bass
        if (beats.Update(ctx.Audio.Bass, ctx.DeltaTime))
        {
            hue = (hue + 67) % 360;
            flash = 1;
        }
        flash = Math.Max(0, flash - ctx.DeltaTime * 2.5);
        double level = 0.15 + 0.85 * flash;
        for (int z = 0; z < zones.Length; z++)
            zones[z] = (ctx.Settings.AutoColor ? Rgb.FromHsv(hue + z * 12) : ctx.Palette(hue / 360)).Scale(level);
    }
}

// ---- Typing ----

/// <summary>The zone you type in flashes, and fades back to dark. Also works as an overlay.</summary>
public sealed class ZoneFlashEffect : ZoneEffect
{
    const double FadeSeconds = 0.6;

    readonly double[] level = new double[MaxZones];
    readonly double[] hues = new double[MaxZones];
    readonly Random random = new();

    public override string Id => "nitro-type-flash";
    public override string Name => "Zone flash";
    public override string Category => EffectCategory.Typing;
    public override bool UsesKeys => true;
    public override bool WorksAsOverlay => true;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        foreach (int cell in ctx.Presses)
        {
            int zone = ZoneLayout.ZoneOf(cell, count);
            if (zone < 0) continue;
            level[zone] = 1;
            hues[zone] = random.NextDouble() * 360;
        }
        double fade = ctx.DeltaTime / FadeSeconds;
        for (int z = 0; z < count; z++)
        {
            level[z] = Math.Max(0, level[z] - fade);
            zones[z] = (ctx.Settings.AutoColor ? Rgb.FromHsv(hues[z]) : ctx.Settings.Color).Scale(level[z]);
        }
    }
}

/// <summary>A key press sends a wave from its zone out to the others. Also works as an overlay.</summary>
public sealed class TypingRippleEffect : ZoneEffect
{
    const double ZoneDelay = 0.12, Width = 0.18, Lifetime = 1.0;
    const int MaxActive = 16;

    readonly List<(int Zone, double Start, double Hue)> active = [];
    readonly Random random = new();
    double lastTime;

    public override string Id => "nitro-type-ripple";
    public override string Name => "Ripple across";
    public override string Category => EffectCategory.Typing;
    public override bool UsesKeys => true;
    public override bool WorksAsOverlay => true;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        if (ctx.RealTime < lastTime) active.Clear();
        lastTime = ctx.RealTime;
        foreach (int cell in ctx.Presses)
        {
            int zone = ZoneLayout.ZoneOf(cell, count);
            if (zone >= 0) active.Add((zone, ctx.RealTime, random.NextDouble() * 360));
        }
        double now = ctx.RealTime;
        active.RemoveAll(a => now - a.Start > Lifetime);
        if (active.Count > MaxActive) active.RemoveRange(0, active.Count - MaxActive);

        foreach (var (origin, start, hue) in active)
        {
            double age = ctx.RealTime - start;
            var color = ctx.Settings.AutoColor ? Rgb.FromHsv(hue) : ctx.Settings.Color;
            for (int z = 0; z < count; z++)
            {
                double arrival = Math.Abs(z - origin) * ZoneDelay;
                double d = (age - arrival) / Width;
                double level = Math.Exp(-d * d) * (1 - age / Lifetime);
                if (level > 0) zones[z] = EffectMath.Max(zones[z], color.Scale(Math.Min(1, level)));
            }
        }
    }
}

/// <summary>Each zone warms up as you type in it and cools down when you stop. Also works as an overlay.</summary>
public sealed class ZoneHeatEffect : ZoneEffect
{
    const double PerPress = 0.09, RiseSeconds = 0.08, GlowSeconds = 0.8;
    const double CoolingRate = 0.24, CoolingOffset = 0.25;

    struct Zone
    {
        public double Heat;
        public double Rising;
        public double Glow;
    }

    readonly Zone[] warmth = new Zone[MaxZones];
    double lastTime;
    int lastCount;

    public override string Id => "nitro-type-heat";
    public override string Name => "Zone heat";
    public override string Category => EffectCategory.Typing;
    public override bool UsesKeys => true;
    public override bool WorksAsOverlay => true;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        int count = zones.Length;
        if (count != lastCount || ctx.RealTime < lastTime)
            Array.Clear(warmth);

        // Cool the previous frame first, including time spent dimmed or between slow device frames.
        // The offset lets a single tap die out in 1.3 s and a fully hot zone in 6.7 s.
        double elapsed = Math.Max(0, ctx.RealTime - lastTime);
        lastTime = ctx.RealTime;
        lastCount = count;
        double cooling = Math.Exp(-CoolingRate * elapsed);
        double rise = Math.Exp(-elapsed / RiseSeconds);
        for (int z = 0; z < count; z++)
        {
            ref var zone = ref warmth[z];
            zone.Heat = Math.Max(0, (zone.Heat + CoolingOffset) * cooling - CoolingOffset);
            zone.Rising *= rise;
            zone.Glow = Math.Max(0, zone.Glow - elapsed / GlowSeconds);
        }

        for (int i = 0; i < ctx.Presses.Count; i++)
        {
            int index = ZoneLayout.ZoneOf(ctx.Presses[i], count);
            if (index < 0) continue;
            ref var zone = ref warmth[index];
            // Each tap is visible immediately. Ease in most of the new heat, with
            // diminishing gains so a short burst still has room to change colour.
            double added = Math.Min(1 - zone.Heat, PerPress * (1 - 0.7 * zone.Heat));
            zone.Heat += added;
            zone.Rising += added * 0.75;
            zone.Glow = 1;
        }

        for (int z = 0; z < count; z++)
        {
            ref var zone = ref warmth[z];
            if (zone.Heat <= 0) continue;
            double shown = Math.Max(0, zone.Heat - zone.Rising);
            // Keep the hottest fire golden. In rainbow mode only sustained heat moves the hue.
            double level = 0.87 * shown + (0.17 - 0.11 * shown) * Smooth(zone.Glow);
            zones[z] = ctx.Settings.AutoColor
                ? Rgb.FromHsv(240 * (1 - shown), value: Math.Min(1, level * 2))
                : EffectMath.Fire(level);
        }
    }
}

/// <summary>The faster you type, the hotter the whole keyboard: calm colour 1 when idle, colour 2 at full speed.</summary>
public sealed class TypingSpeedEffect : ZoneEffect
{
    /// <summary>Keys a second that count as full speed (about 100 words a minute).</summary>
    public const double FullSpeed = 8;

    const double WindowSeconds = 2.5;

    readonly Queue<double> presses = new();
    double shown;

    public override string Id => "nitro-type-speed";
    public override string Name => "Typing speed";
    public override string Category => EffectCategory.Typing;
    public override bool UsesKeys => true;

    /// <summary>0 idle .. 1 at <see cref="FullSpeed"/>, as shown now.</summary>
    public double Intensity => shown;

    protected override void RenderZones(Rgb[] zones, in EffectContext ctx)
    {
        double now = ctx.RealTime;
        foreach (int _ in ctx.Presses) presses.Enqueue(now);
        while (presses.Count > 0 && now - presses.Peek() > WindowSeconds) presses.Dequeue();
        double target = Math.Min(1, presses.Count / WindowSeconds / FullSpeed);
        shown += (target - shown) * Math.Clamp(ctx.DeltaTime * 3, 0, 1);

        var color = ctx.Settings.AutoColor ? Rgb.FromHsv(200 - 200 * shown) : ctx.Palette(shown);
        double level = 0.3 + 0.7 * shown;
        for (int z = 0; z < zones.Length; z++) zones[z] = color.Scale(level);
    }
}
