// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting.Layout;

namespace PreySense.Lighting;

/// <summary>Effects the keyboard runs by itself, with their OEM/HID protocol ids.</summary>
public enum BuiltInEffect : byte
{
    Static = 1, Breathing = 2, Wave = 3, Snake = 5, Ripple = 6, Neon = 8, Raindrop = 10,
    Lightning = 18, Spot = 37, Star = 38, Fireball = 39, Snow = 40, Heartbeat = 41,
}

public static class Effects
{
    /// <summary>The one painted layout the UI edits. Declared before <see cref="All"/>, which includes it.</summary>
    public static PaintedEffect Painted { get; } = new();

    /// <summary>Plays the animation from the Animations tab. Declared before <see cref="All"/>, which includes it.</summary>
    public static AnimationEffect Animation { get; } = new();

    /// <summary>One colour everywhere. Shared by per-key and zone lists, so a profile finds the same one on either.</summary>
    public static StaticEffect Static { get; } = new();

    /// <summary>
    /// The hundred effects added in 1.9, by collection. They are listed with <see cref="All"/>, in their categories.
    /// Declared before <see cref="All"/>, which includes them.
    /// </summary>
    public static IReadOnlyList<IEffect> Collections { get; } =
    [
        // Ambient
        new CandlelightEffect(), new TideEffect(), new DriftingCloudsEffect(), new SunsetEffect(), new FirefliesEffect(),
        new BreathingWaveEffect(), new DeepSeaEffect(), new ZenGardenEffect(), new MoonlightEffect(), new LavaBlobsEffect(),
        // Patterns
        new PlasmaEffect(), new KaleidoscopeEffect(), new SpiralEffect(), new TunnelEffect(), new CheckerboardEffect(),
        new StripesEffect(), new MoireEffect(), new LivingCellsEffect(), new ChevronsEffect(), new DiamondsEffect(),
        new InterferenceEffect(), new DissolveEffect(), new TurningGradientEffect(), new RibbonsEffect(),
        // Nature
        new OceanWavesEffect(), new SunriseEffect(), new ForestCanopyEffect(), new WaterfallEffect(), new LavaFlowEffect(),
        new RainstormEffect(), new FallingLeavesEffect(), new BubblesEffect(), new CoralReefEffect(), new VolcanoEffect(),
        new FrostEffect(), new MeadowEffect(),
        // Space
        new WarpSpeedEffect(), new GalaxyEffect(), new NebulaEffect(), new ShootingStarsEffect(), new OrbitsEffect(),
        new BlackHoleEffect(), new PulsarEffect(), new EclipseEffect(), new ConstellationsEffect(), new SolarSurfaceEffect(),
        // Retro
        new GameOfLifeEffect(), new FallingBlocksEffect(), new BouncingBallEffect(), new PaddleRallyEffect(),
        new SnakeHuntEffect(), new SortingEffect(), new LoadingBarEffect(), new EightBitRainbowEffect(),
        // Sci-fi
        new CircuitBoardEffect(), new ScanBeamEffect(), new HologramEffect(), new DataStreamEffect(), new HudRingsEffect(),
        new GlitchEffect(), new ReactorCoreEffect(), new DnaHelixEffect(), new TerminalEffect(), new ChargingEffect(),
        // Celebrations
        new FireworksEffect(), new FestiveLightsEffect(), new DiyasEffect(), new ColourFestivalEffect(), new CandyCaneEffect(),
        new HeartsEffect(),
        // Handy
        new ClockEffect(), new GamingKeysEffect(), new TypingGuideEffect(), new FocusTimerEffect(), new ShortcutKeysEffect(),
        new NightLightEffect(),
        // Music
        new VuMeterEffect(), new MirroredSpectrumEffect(), new SpectrogramEffect(), new BeatRingsEffect(), new MusicFireEffect(),
        new BassWaveEffect(), new TrebleSparkleEffect(), new DiscoFloorEffect(), new MusicAuroraEffect(), new MoodColourEffect(),
        new RowEqualiserEffect(), new CircularSpectrumEffect(),
        // Typing
        new RainbowKeysEffect(), new LightTrailEffect(), new ColumnBeamEffect(), new RowSweepEffect(), new KeyFireworksEffect(),
        new FrostKeysEffect(), new PaintAsYouTypeEffect(), new BloomEffect(), new ElectricArcEffect(), new DroppingKeysEffect(),
        new ShadowKeysEffect(), new ChainReactionEffect(),
    ];

    /// <summary>The effects for per-key keyboards (and laptops without zone-specific lists).</summary>
    public static IReadOnlyList<IEffect> All { get; } =
    [
        // Basic
        Static, Painted, Animation, new GradientEffect(), new BreathingEffect(),
        // Animated
        new RainbowWaveEffect(), new ColorWaveEffect(), new NeonEffect(), new SnakeEffect(),
        new RadarEffect(), new SpotlightEffect(), new HeartbeatEffect(), new AuroraEffect(),
        // Nature
        new RipplesEffect(), new RainEffect(), new MatrixEffect(), new SnowEffect(),
        new StarsEffect(), new LightningEffect(), new FireEffect(), new FireballEffect(),
        // Music
        new SpectrumEffect(), new BassPulseEffect(),
        // Typing
        new ReactiveKeysEffect(), new RippleEffect(), new TypingLightningEffect(), new TypingFireballEffect(),
        new CometEffect(), new BurstEffect(), new SplashEffect(), new CrosshairEffect(),
        new HeatmapEffect(), new ConfettiEffect(), new SparkleEffect(),
        .. Collections,
        new DazzlingEffect(), new BlueMatrixEffect(),
        new ScreenMirrorEffect(), new CollisionEffect(), new MarqueeEffect(), new HourglassEffect(),
        // Run by the keyboard itself; previewed with the closest software effect
        new KeyboardEffect(BuiltInEffect.Static, "static"), new KeyboardEffect(BuiltInEffect.Breathing, "breathing"),
        new KeyboardEffect(BuiltInEffect.Wave, "rainbow"), new KeyboardEffect(BuiltInEffect.Snake, "snake"),
        new KeyboardEffect(BuiltInEffect.Ripple, "ripples"), new KeyboardEffect(BuiltInEffect.Neon, "neon"),
        new KeyboardEffect(BuiltInEffect.Raindrop, "raindrop"), new KeyboardEffect(BuiltInEffect.Lightning, "lightning"),
        new KeyboardEffect(BuiltInEffect.Spot, "spotlight"), new KeyboardEffect(BuiltInEffect.Star, "stars"),
        new KeyboardEffect(BuiltInEffect.Fireball, "fireball"), new KeyboardEffect(BuiltInEffect.Snow, "snow"),
        new KeyboardEffect(BuiltInEffect.Heartbeat, "heartbeat"),
    ];

    /// <summary>
    /// A new copy of an effect with its own state, for drawing it somewhere besides the keyboard (the gallery's
    /// previews) without disturbing the one that plays. Null for the two that are the user's own work (painting
    /// and the animation), which have one shared copy.
    /// </summary>
    public static IEffect? CreateCopy(IEffect effect) => effect switch
    {
        PaintedEffect or AnimationEffect => null,
        KeyboardEffect keyboard => Find(keyboard.PreviewId) is { } preview ? CreateCopy(preview) : null,
        _ => effect.GetType().GetConstructor(Type.EmptyTypes) is { } constructor ? (IEffect)constructor.Invoke(null) : null,
    };

    /// <summary>
    /// Zone-adapted effects for 3-zone and 4-zone keyboards (Nitro 5, Helios Neo, PT314-51s, ENE).
    /// Static colour, painting and the Animations tab's animation are shared.
    /// </summary>
    public static IReadOnlyList<IEffect> Nitro { get; } =
    [
        // Basic
        Static, Painted, Animation,
        // Animated
        new ColourDriftEffect(), new TwoToneSweepEffect(), new ScannerEffect(), new FillEffect(),
        new LavaLampEffect(), new PartyEffect(), new SirenEffect(),
        new ZoneBreathingWaveEffect(), new ColourChaseEffect(), new PastelDreamEffect(), new ZoneCometEffect(),
        // Nature
        new OceanEffect(), new EmbersEffect(), new DayAndNightEffect(),
        new NorthernLightsEffect(), new ForestLightEffect(), new StarryNightEffect(), new ZoneCandlelightEffect(),
        // Music
        new MusicZonesEffect(), new BeatColourEffect(), new LevelMeterEffect(), new MusicFlowEffect(),
        new ZoneScreenMirrorEffect(), new ThundercloudEffect(), new ZoneCollisionEffect(),
        // Typing
        new ZoneFlashEffect(), new TypingRippleEffect(), new ZoneHeatEffect(), new TypingSpeedEffect(), new TypingRainbowEffect(),
    ];

    /// <summary>Alias for <see cref="Nitro"/> for N-zone (3-zone / 4-zone) keyboards.</summary>
    public static IReadOnlyList<IEffect> ZoneEffects => Nitro;

    static readonly IReadOnlyList<IEffect> ThreeZones = Nitro.Where(effect => effect is not ZoneCollisionEffect).ToArray();

    /// <summary>The effects that keyboard can show.</summary>
    public static IReadOnlyList<IEffect> For(LaptopLayout layout) => ForZoneCount(layout.ZoneCount());

    /// <summary>Only offer paired motion where each half has at least two independently lit positions.</summary>
    public static IReadOnlyList<IEffect> ForZoneCount(int zoneCount) => zoneCount switch
    {
        >= 1 and <= 3 => ThreeZones,
        >= 4 and <= 8 => Nitro,
        _ => All
    };

    /// <summary>The effect a list starts on when a profile names one it doesn't have.</summary>
    public static IEffect DefaultFor(LaptopLayout layout) => layout.HasZones() ? Nitro[3] : All[0];

    static readonly Lazy<Dictionary<string, IEffect>> ById = new(() =>
    {
        var map = new Dictionary<string, IEffect>(StringComparer.OrdinalIgnoreCase);
        foreach (var e in All) map.TryAdd(e.Id, e);
        foreach (var e in Nitro) map.TryAdd(e.Id, e);
        return map;
    });

    /// <summary>Finds an effect in either list, so profiles made on one laptop still load on the other.</summary>
    public static IEffect? Find(string id) =>
        string.IsNullOrEmpty(id) ? null : ById.Value.GetValueOrDefault(id);
}

/// <summary>
/// One of the keyboard's own effects. The engine hands the keyboard over to it instead of streaming frames, so it
/// keeps running when PreySense is closed and costs no CPU. The preview shows the closest software effect.
/// </summary>
public sealed class KeyboardEffect(BuiltInEffect effect, string previewId) : IEffect
{
    private IEffect? _previewCopy;
    public BuiltInEffect Effect => effect;

    /// <summary>The software effect the preview shows.</summary>
    public string PreviewId => previewId;
    public string Id => "kb-" + effect.ToString().ToLowerInvariant();
    public string Name => effect == BuiltInEffect.Raindrop ? "Rain drop" : effect.ToString();
    public string Category => EffectCategory.Keyboard;

    /// <summary>Wave and neon pick their own colours.</summary>
    public bool UsesColor => effect is not (BuiltInEffect.Wave or BuiltInEffect.Neon);

    public void Render(Frame frame, in EffectContext ctx)
    {
        var preview = _previewCopy;
        if (preview is null && Effects.Find(previewId) is { } source)
        {
            preview = Effects.CreateCopy(source) ?? source;
            _previewCopy = preview;
        }
        preview?.Render(frame, ctx);
    }
}

public sealed class StaticEffect : IEffect
{
    public string Id => "static";
    public string Name => "Static colour";

    public void Render(Frame frame, in EffectContext ctx)
    {
        foreach (int cell in KeyGeometry.Cells)
            frame[cell] = ctx.Settings.AutoColor ? Rgb.FromHsv(KeyGeometry.U(cell) * 300) : ctx.Settings.Color;
    }
}

/// <summary>A colour per key, painted by the user. Black means off.</summary>
public sealed class PaintedEffect : IEffect
{
    // Written by the UI thread, read by the engine; a torn read only shows for one frame.
    readonly Rgb[] cells = new Rgb[Frame.CellCount];

    public string Id => "custom";
    public string Name => "Custom (paint keys)";

    public Rgb this[int cell]
    {
        get => cells[cell];
        set => cells[cell] = value;
    }

    public void Fill(Rgb color) => Array.Fill(cells, color);

    public void Render(Frame frame, in EffectContext ctx)
    {
        for (int cell = 0; cell < Frame.CellCount; cell++) frame[cell] = cells[cell];
    }
}

public sealed class BreathingEffect : IEffect
{
    public string Id => "breathing";
    public string Name => "Breathing";

    public void Render(Frame frame, in EffectContext ctx)
    {
        double level = 0.5 - 0.5 * Math.Cos(ctx.Time * 2 * Math.PI / 3);   // one breath per 3 s at speed 1
        foreach (int cell in KeyGeometry.Cells) frame[cell] = ctx.Primary(KeyGeometry.U(cell)).Scale(level);
    }
}

public sealed class RainbowWaveEffect : IEffect
{
    public string Id => "rainbow";
    public string Name => "Rainbow wave";
    public string Category => EffectCategory.Animated;

    public void Render(Frame frame, in EffectContext ctx)
    {
        for (int cell = 0; cell < Frame.CellCount; cell++)
        {
            // Physical position makes the sweep even across wide keys; cells without a key fall back to the grid.
            double x = PhysicalLayout.ForCell(cell) is { } rect
                ? rect.CenterX / PhysicalLayout.Width
                : (double)(cell / KeyMap.Rows) / KeyMap.Columns;
            frame[cell] = Rgb.FromHsv(x * 300 - ctx.Time * 120);
        }
    }
}

/// <summary>Music spectrum: one frequency band per column, bars rising from the bottom row.</summary>
public sealed class SpectrumEffect : IEffect
{
    readonly float[] bands = new float[KeyMap.Columns];

    public string Id => "spectrum";
    public string Name => "Music spectrum";
    public string Category => EffectCategory.Music;
    public bool UsesAudio => true;

    public void Render(Frame frame, in EffectContext ctx)
    {
        if (ctx.Audio is null) return;
        ctx.Audio.CopyBands(bands);
        for (int column = 0; column < KeyMap.Columns; column++)
        {
            double height = bands[column] * KeyMap.Rows;
            for (int row = 0; row < KeyMap.Rows; row++)
            {
                int cell = column * KeyMap.Rows + row;
                if (cell >= Frame.CellCount) break;
                double lit = Math.Clamp(height - row, 0, 1);   // the top segment fades in
                if (lit <= 0) continue;
                var color = ctx.Palette(row / (double)(KeyMap.Rows - 1));
                frame[cell] = color.Scale(lit);
            }
        }
    }
}

/// <summary>Pressed keys flash colour 2 and fade back to colour 1.</summary>
public sealed class ReactiveKeysEffect : IEffect
{
    const double FadeSeconds = 0.8;

    readonly double[] heat = new double[Frame.CellCount];
    readonly double[] hues = new double[Frame.CellCount];
    readonly Random random = new();

    public string Id => "reactive";
    public string Name => "Reactive keys";
    public string Category => EffectCategory.Typing;
    public bool UsesKeys => true;

    public void Render(Frame frame, in EffectContext ctx)
    {
        foreach (int cell in ctx.Presses)
        {
            heat[cell] = 1;
            hues[cell] = random.NextDouble() * 360;
        }
        double cooling = ctx.DeltaTime * ctx.Settings.Speed / FadeSeconds;
        for (int cell = 0; cell < Frame.CellCount; cell++)
        {
            heat[cell] = Math.Max(0, heat[cell] - cooling);
            var flash = ctx.Settings.AutoColor ? Rgb.FromHsv(hues[cell]) : ctx.Settings.Color2;
            var resting = ctx.Settings.AutoColor ? Rgb.Black : ctx.Settings.Color;
            frame[cell] = Rgb.Lerp(resting, flash, heat[cell]);
        }
    }
}

/// <summary>Each press sends a ring of colour 2 across dark keys, spreading in real key distances.</summary>
public sealed class RippleEffect : IEffect
{
    // Distances are in key pitches.
    const double KeysPerSecond = 12, LifetimeSeconds = 1.2, RingWidth = 1.0;
    const int MaxRipples = 32;

    readonly List<(double X, double Y, double Start, double Hue)> ripples = [];
    readonly Random random = new();

    public string Id => "ripple";
    public string Name => "Typing ripple";
    public string Category => EffectCategory.Typing;
    public bool UsesKeys => true;
    public bool WorksAsOverlay => true;

    public void Render(Frame frame, in EffectContext ctx)
    {
        foreach (int cell in ctx.Presses)
        {
            if (PhysicalLayout.ForCell(cell) is { } origin)
                ripples.Add((origin.CenterX / PhysicalLayout.Pitch, origin.CenterY / PhysicalLayout.Pitch, ctx.Time, random.NextDouble() * 360));
        }
        double now = ctx.Time;
        ripples.RemoveAll(r => now - r.Start > LifetimeSeconds);
        if (ripples.Count > MaxRipples) ripples.RemoveRange(0, ripples.Count - MaxRipples);

        for (int cell = 0; cell < Frame.CellCount; cell++)
        {
            if (PhysicalLayout.ForCell(cell) is not { } rect) continue;   // no key there
            double x = rect.CenterX / PhysicalLayout.Pitch, y = rect.CenterY / PhysicalLayout.Pitch;
            var best = Rgb.Black;
            foreach (var r in ripples)
            {
                double age = now - r.Start;
                double distance = Math.Sqrt((x - r.X) * (x - r.X) + (y - r.Y) * (y - r.Y));
                double ring = 1 - Math.Abs(distance - age * KeysPerSecond) / RingWidth;
                if (ring > 0)
                {
                    double intensity = ring * (1 - age / LifetimeSeconds);
                    var color = ctx.Settings.AutoColor ? Rgb.FromHsv(r.Hue) : ctx.Settings.Color2;
                    best = EffectMath.Max(best, color.Scale(intensity));
                }
            }
            frame[cell] = best;
        }
    }
}

/// <summary>Whole keyboard pulses with the bass, shifting from colour 1 to colour 2 on hits.</summary>
public sealed class BassPulseEffect : IEffect
{
    const int BandCount = 16;
    readonly float[] bands = new float[BandCount];

    public string Id => "pulse";
    public string Name => "Bass pulse";
    public string Category => EffectCategory.Music;
    public bool UsesAudio => true;

    public void Render(Frame frame, in EffectContext ctx)
    {
        ctx.Audio?.CopyBands(bands);   // Bass comes from the latest analysis, so ask for one
        double bass = ctx.Audio?.Bass ?? 0;
        var color = ctx.Palette(bass);
        frame.Fill(color.Scale(0.12 + 0.88 * bass));
    }
}
