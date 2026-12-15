using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;
using PreySense.Lighting;
using PreySense.Lighting.Audio;
using PreySense.Lighting.Engine;
using PreySense.Lighting.Layout;
using PreySense.Lighting.Profiles;
using EngineRgb = PreySense.Lighting.Rgb;
using EngineFrame = PreySense.Lighting.Frame;

namespace PreySense.Frontend.Controls.Lighting;

/// <summary>
/// Unified <see cref="ILightingEditorHost"/> backed directly by <c>PreySense.Lighting</c>
/// (<see cref="Effects"/>, <see cref="UnifiedLightingEngine"/>, <see cref="ProfileStore"/>,
/// <see cref="AnimationStore"/>, <see cref="AnimationStarters"/>, and <see cref="DemoAudio"/>).
/// </summary>
public sealed class LocalLightingEditorHost : ILightingEditorHost
{
    private static readonly JsonSerializerOptions JsonOptions = new() { WriteIndented = true };

    // Capabilities reflect the parameters actually read by the integrated effect renderers.
    // Fixed-palette effects must not expose a color picker that cannot affect their output.
    private static readonly HashSet<string> TwoColorIds = new(StringComparer.Ordinal)
    {
        "gradient", "wave", "radar", "spotlight", "aurora", "stars", "lightning",
        "spectrum", "pulse", "reactive",
        "amb-tide", "amb-clouds", "amb-breath-wave", "amb-moonlight", "amb-lava",
        "pat-plasma", "pat-kaleido", "pat-spiral", "pat-tunnel", "pat-checker",
        "pat-stripes", "pat-moire", "pat-cells", "pat-chevrons", "pat-diamonds",
        "pat-interference", "pat-dissolve", "pat-turning-gradient", "pat-ribbons",
        "nat-bubbles", "ret-life", "ret-blocks", "ret-bounce", "ret-rally",
        "ret-snake-hunt", "ret-sort", "ret-loading",
        "sci-circuit", "sci-scan-beam", "sci-data-stream", "sci-hud", "sci-glitch",
        "sci-dna", "sci-charging", "hnd-clock", "hnd-gaming", "hnd-shortcuts",
        "mus-mirror", "mus-beat-rings", "mus-bass-wave", "mus-treble-sparkle",
        "mus-disco", "mus-aurora", "mus-row-eq", "mus-circle", "typ-paint", "typ-shadow",
        "nitro-sweep", "nitro-fill", "nitro-lava", "nitro-music-zones", "nitro-beat",
        "nitro-type-speed", "nitro-chase", "nitro-comet", "nitro-music-flow",
    };

    // Effects that actually interpolate an ordered palette (or cycle its four stops).
    private static readonly HashSet<string> FourColorIds = new(StringComparer.Ordinal)
    {
        "gradient", "wave", "aurora", "spectrum", "pulse",
        "amb-breath-wave", "pat-plasma", "pat-kaleido", "pat-spiral", "pat-tunnel",
        "pat-checker", "pat-stripes", "pat-moire", "pat-cells", "pat-chevrons",
        "pat-diamonds", "pat-dissolve", "pat-turning-gradient", "pat-ribbons",
        "ret-blocks", "ret-sort", "ret-loading", "sci-glitch", "sci-charging",
        "mus-mirror", "mus-bass-wave", "mus-aurora", "mus-row-eq", "mus-circle",
        "typ-paint", "nitro-sweep", "nitro-fill", "nitro-lava", "nitro-music-zones",
        "nitro-beat", "nitro-type-speed", "nitro-chase", "nitro-music-flow",
    };

    private static readonly HashSet<string> PrimaryColorIds = new(StringComparer.Ordinal)
    {
        "static", "custom", "breathing", "snake", "heartbeat", "ripples", "raindrop", "snow",
        "ripple", // PreySense maps this effect's single accent to the primary color.
        "amb-zen", "spc-warp", "spc-shooting-stars", "spc-pulsar", "spc-constellations",
        "sci-hologram", "sci-reactor", "hnd-focus",
        "nitro-scanner", "nitro-type-flash", "nitro-type-ripple", "nitro-breathe-wave",
    };

    private static readonly HashSet<string> SecondaryColorIds = new(StringComparer.Ordinal)
    {
        "typing-lightning", "typing-comet", "typing-burst", "typing-splash", "typing-cross",
        "typing-sparkle", "typ-trail", "typ-column", "typ-row-sweep", "typ-fireworks",
        "typ-bloom", "typ-arc", "typ-gravity", "typ-chain",
    };

    private static readonly HashSet<string> AutoOnlyIds = new(StringComparer.Ordinal)
    {
        "matrix", "fire", "fireball", "sci-terminal", "cel-colour-festival",
        "mus-vu", "mus-spectrogram", "mus-fire", "typing-fireball", "typing-heatmap",
        "typ-frost", "nitro-type-heat",
    };

    private static readonly HashSet<string> NoAutoColorIds = new(StringComparer.Ordinal)
    {
        "static", "custom", "spectrum", "pulse",
    };

    private static readonly HashSet<string> NoSpeedIds = new(StringComparer.OrdinalIgnoreCase)
    {
        "static", "custom", "gradient", "hnd-nightlight", "kb-static",
    };

    private readonly string _rootFolder;
    private readonly HashSet<string> _favorites = new(StringComparer.OrdinalIgnoreCase);
    private readonly object _gate = new();
    private UnifiedLightingEngine? _engine;
    private LightingKeyboardTopology _topology = LightingKeyboardTopology.PerKey;

    public event EventHandler? FavoritesChanged;
    public event EventHandler? AnimationsChanged;

    public LightingStudioSettings Settings { get; } = new();
    public IReadOnlyList<string> StarterNames => AnimationStarters.Names;

    private string AnimationsFolder => Path.Combine(_rootFolder, "animations");
    private string FavoritesPath => Path.Combine(_rootFolder, "favorites.json");

    public LocalLightingEditorHost(string? rootFolderOverride = null)
        : this(engine: null, rootFolderOverride: rootFolderOverride)
    {
    }

    public LocalLightingEditorHost(UnifiedLightingEngine? engine, string? rootFolderOverride = null)
    {
        _engine = engine;
        _rootFolder = string.IsNullOrWhiteSpace(rootFolderOverride)
            ? ResolveDefaultLightingFolder()
            : rootFolderOverride;
        LoadFavoritesFromDisk();
    }

    public void AttachEngine(UnifiedLightingEngine? engine)
    {
        lock (_gate) _engine = engine;
    }

    private static string ResolveDefaultLightingFolder()
    {
        try
        {
            string? configDir = Path.GetDirectoryName(ConfigurationService.Instance.ConfigPath);
            if (!string.IsNullOrWhiteSpace(configDir))
                return Path.Combine(configDir, "lighting");
        }
        catch { }

        return Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "PreySense", "lighting");
    }

    public IReadOnlyList<LightingEffectDescriptor> GetEffects(LightingKeyboardTopology topology)
    {
        _topology = topology;
        return topology == LightingKeyboardTopology.PerKey ? PerKeyCatalog.Value : ZoneCatalog.Value;
    }

    public IReadOnlyList<LightingEffectDescriptor> GetOverlayEffects(LightingKeyboardTopology topology) =>
        GetEffects(topology).Where(e => e.WorksAsOverlay).ToList();

    public void SelectEffect(string effectId)
    {
        Settings.ActiveEffectId = string.IsNullOrWhiteSpace(effectId) ? "mode" : effectId;
    }

    public void SetOverlayEffect(string? overlayEffectId)
    {
        Settings.OverlayEffectId = string.IsNullOrWhiteSpace(overlayEffectId) ? null : overlayEffectId;
    }

    public void SetDemoAudio(bool enabled) => Settings.DemoAudioEnabled = enabled;

    public void NotifyKeyPress(int cell)
    {
        if (cell is < 0 or >= LightingCellGeometry.CellCount) return;
        UnifiedLightingEngine? engine;
        lock (_gate) engine = _engine;
        engine?.NotifyKeyPress(cell);
    }

    public void SetPaintedCell(int cell, LightingRgb color)
    {
        if (cell is < 0 or >= LightingCellGeometry.CellCount) return;
        Effects.Painted[cell] = color.ToEngineRgb();
        UnifiedLightingEngine? engine;
        lock (_gate) engine = _engine;
        engine?.NotifyEffectContentChanged();
    }

    public void FillPainted(LightingRgb color)
    {
        Effects.Painted.Fill(color.ToEngineRgb());
        UnifiedLightingEngine? engine;
        lock (_gate) engine = _engine;
        engine?.NotifyEffectContentChanged();
    }

    public void CopyLatestFrame(Span<LightingRgb> destination)
    {
        int count = Math.Min(destination.Length, EngineFrame.CellCount);
        UnifiedLightingEngine? engine;
        lock (_gate) engine = _engine;

        if (engine is not null)
        {
            Span<EngineRgb> buf = stackalloc EngineRgb[count];
            engine.CopyLatestFrame(buf);
            for (int i = 0; i < count; i++)
                destination[i] = LightingRgb.FromEngineRgb(buf[i]);
            return;
        }

        for (int i = 0; i < count; i++)
            destination[i] = LightingRgb.FromEngineRgb(Effects.Painted[i]);
    }

    public object? CreatePreviewState(string effectId)
    {
        if (effectId is "custom" or "animation" or "mode")
            return new PreviewState(null);
        var source = ResolveEngineEffect(effectId);
        var copy = source is null ? null : (Effects.CreateCopy(source) ?? source);
        return new PreviewState(copy);
    }

    private sealed class PreviewState(IEffect? effect)
    {
        public readonly IEffect? Effect = effect;
        public readonly EngineFrame Frame = new();
        public readonly EngineRgb[] CopyBuffer = new EngineRgb[EngineFrame.CellCount];
        public DemoAudio? Audio;
    }

    public void RenderEffectPreview(
        string effectId,
        double timeSeconds,
        double deltaSeconds,
        LightingStudioSettings settings,
        bool demoAudio,
        IReadOnlyList<int> keyPresses,
        Span<LightingRgb> destination,
        object? state = null)
    {
        int len = Math.Min(destination.Length, LightingCellGeometry.CellCount);
        var cells = destination[..len];
        cells.Clear();

        var pState = state as PreviewState;
        IEffect? effect = pState?.Effect ?? ResolveEngineEffect(effectId);
        if (effect is null)
            return;

        double speed = Math.Clamp(settings.Speed, 0.1, 4.0);
        var engineSettings = new EffectSettings
        {
            Color = settings.Color.ToEngineRgb(),
            Color2 = string.Equals(effect.Id, "ripple", StringComparison.OrdinalIgnoreCase)
                ? settings.Color.ToEngineRgb()
                : settings.Color2.ToEngineRgb(),
            Color3 = settings.Color3.ToEngineRgb(),
            Color4 = settings.Color4.ToEngineRgb(),
            UseFourColors = settings.UseFourColors,
            Speed = speed,
            AutoColor = settings.AutoColor,
            ZoneCount = _topology == LightingKeyboardTopology.ThreeZone ? 3 : 4,
        };

        IAudioSpectrum? audio = null;
        if (demoAudio && effect.UsesAudio)
        {
            if (pState is not null)
                audio = pState.Audio ??= new DemoAudio();
            else
                audio = new DemoAudio();
        }

        var frame = pState?.Frame ?? new EngineFrame();
        frame.Fill(EngineRgb.Black);
        var ctx = new EffectContext(timeSeconds * speed, timeSeconds, deltaSeconds, engineSettings, audio, keyPresses);
        effect.Render(frame, ctx);

        var src = frame.Cells;
        for (int i = 0; i < len; i++)
            cells[i] = LightingRgb.FromEngineRgb(src[i]);
    }

    private static IEffect? ResolveEngineEffect(string effectId)
    {
        if (string.IsNullOrWhiteSpace(effectId)) return Effects.Static;
        if (effectId.Equals("mode", StringComparison.OrdinalIgnoreCase)
            || effectId.Equals("hw:0", StringComparison.OrdinalIgnoreCase))
            return Effects.Static;

        if (effectId.StartsWith("hw:", StringComparison.OrdinalIgnoreCase)
            && int.TryParse(effectId.AsSpan(3), out int hwMode))
        {
            return hwMode switch
            {
                0 => Effects.Find("kb-static") ?? Effects.Static,
                1 => BreathingPreviewEffect,
                2 => Effects.Find("kb-neon"),
                3 => Effects.Find("kb-wave"),
                4 => RipplePreviewEffect,
                5 => ZoomPreviewEffect,
                6 => SnakePreviewEffect,
                7 => DiscoPreviewEffect,
                _ => Effects.Find("kb-static") ?? Effects.Static,
            };
        }

        if (effectId.Equals("kb-breathing", StringComparison.OrdinalIgnoreCase))
            return BreathingPreviewEffect;
        if (effectId.Equals("kb-ripple", StringComparison.OrdinalIgnoreCase))
            return RipplePreviewEffect;
        if (effectId.Equals("kb-zoom", StringComparison.OrdinalIgnoreCase))
            return ZoomPreviewEffect;
        if (effectId.Equals("kb-snake", StringComparison.OrdinalIgnoreCase))
            return SnakePreviewEffect;
        if (effectId.Equals("kb-disco", StringComparison.OrdinalIgnoreCase))
            return DiscoPreviewEffect;

        return Effects.Find(effectId);
    }

    private static readonly IEffect BreathingPreviewEffect = new HardwareBreathingPreviewEffect();
    private static readonly IEffect RipplePreviewEffect = new HardwareRipplePreviewEffect();
    private static readonly IEffect ZoomPreviewEffect = new HardwareZoomPreviewEffect();
    private static readonly IEffect SnakePreviewEffect = new HardwareSnakePreviewEffect();
    private static readonly IEffect DiscoPreviewEffect = new HardwareDiscoPreviewEffect();

    // ---- Favorites ----

    public IReadOnlySet<string> GetFavorites()
    {
        lock (_gate)
            return new HashSet<string>(_favorites, StringComparer.OrdinalIgnoreCase);
    }

    public void SetFavorite(string effectId, bool favorite)
    {
        if (string.IsNullOrWhiteSpace(effectId)) return;
        bool changed;
        lock (_gate)
        {
            changed = favorite ? _favorites.Add(effectId) : _favorites.Remove(effectId);
            if (changed) SaveFavoritesToDisk();
        }
        if (changed) FavoritesChanged?.Invoke(this, EventArgs.Empty);
    }

    private void LoadFavoritesFromDisk()
    {
        try
        {
            if (!File.Exists(FavoritesPath)) return;
            var items = JsonSerializer.Deserialize<List<string>>(File.ReadAllText(FavoritesPath));
            if (items == null) return;
            lock (_gate)
            {
                _favorites.Clear();
                foreach (var id in items.Where(s => !string.IsNullOrWhiteSpace(s)))
                    _favorites.Add(id);
            }
        }
        catch { }
    }

    private void SaveFavoritesToDisk()
    {
        try
        {
            Directory.CreateDirectory(_rootFolder);
            string tmp = FavoritesPath + ".tmp";
            File.WriteAllText(tmp, JsonSerializer.Serialize(_favorites.Order(StringComparer.OrdinalIgnoreCase).ToList(), JsonOptions));
            File.Move(tmp, FavoritesPath, overwrite: true);
        }
        catch { }
    }

    // ---- Swatches (delegated to PreySense.Lighting.Profiles.ProfileStore) ----

    public IReadOnlyList<LightingRgb> LoadCustomSwatches() =>
        ProfileStore.LoadSwatches(_rootFolder)
            .Select(s => LightingRgb.TryParse(s, out var c) ? (LightingRgb?)c : null)
            .OfType<LightingRgb>()
            .ToList();

    public void SaveCustomSwatches(IEnumerable<LightingRgb> swatches) =>
        ProfileStore.SaveSwatches(swatches.Select(c => c.ToBareHex()), _rootFolder);

    // ---- Animations (delegated to PreySense.Lighting.Profiles.AnimationStore & AnimationStarters) ----

    public IReadOnlyList<string> ListAnimations() => AnimationStore.List(AnimationsFolder);

    public LightingAnimationData? LoadAnimation(string name)
    {
        if (string.IsNullOrWhiteSpace(name)) return null;
        var anim = AnimationStore.Load(name, AnimationsFolder);
        return anim is null ? null : FromEngineAnimation(anim);
    }

    public bool AnimationExists(string name) =>
        !string.IsNullOrWhiteSpace(name) && AnimationStore.Exists(name, AnimationsFolder);

    public void SaveAnimation(LightingAnimationData animation)
    {
        if (string.IsNullOrWhiteSpace(animation.Name))
            throw new ArgumentException("Animation name cannot be empty.", nameof(animation));
        AnimationStore.Save(ToEngineAnimation(animation), AnimationsFolder);
        AnimationsChanged?.Invoke(this, EventArgs.Empty);
    }

    public void DeleteAnimation(string name)
    {
        if (string.IsNullOrWhiteSpace(name)) return;
        AnimationStore.Delete(name, AnimationsFolder);
        AnimationsChanged?.Invoke(this, EventArgs.Empty);
    }

    public string UniqueAnimationName(string stem) =>
        AnimationStore.UniqueName(string.IsNullOrWhiteSpace(stem) ? "Animation" : stem, AnimationsFolder);

    public LightingAnimationData ImportAnimation(string filePath)
    {
        var imported = AnimationStore.Import(filePath, AnimationsFolder);
        AnimationsChanged?.Invoke(this, EventArgs.Empty);
        return FromEngineAnimation(imported);
    }

    public void ExportAnimation(LightingAnimationData animation, string filePath) =>
        AnimationStore.Export(ToEngineAnimation(animation), filePath);

    public LightingAnimationData? CreateEffectAnimation(string effectId, LightingKeyboardTopology topology,
        LightingStudioSettings settings, double durationSeconds)
    {
        var catalog = topology == LightingKeyboardTopology.PerKey ? PerKeyCatalog.Value : ZoneCatalog.Value;
        if (catalog.FirstOrDefault(e => e.Id == effectId) is not { CanEditAsAnimation: true })
            return null;

        // Never fall back to the shared effect instance: stateful effects must not disturb live lighting.
        var source = ResolveEngineEffect(effectId);
        if (source is null || Effects.CreateCopy(source) is not { } effect || effect.UsesAudio || effect.UsesKeys)
            return null;

        double duration = Math.Clamp(double.IsFinite(durationSeconds) ? durationSeconds : 10.0, 0.5, 30.0);
        const int simulationRate = 60;
        const int sampleEvery = 6; // 10 editable frames per second, simulating at 60 Hz.
        double delta = 1.0 / simulationRate;
        int sampleCount = Math.Min(LightingAnimationData.MaxFrames, Math.Max(1, (int)Math.Round(duration * simulationRate / sampleEvery)));
        double sampleSeconds = delta * sampleEvery;
        double speed = Math.Clamp(double.IsFinite(settings.Speed) ? settings.Speed : 1.0, 0.2, 3.0);
        // Animation playback already scales its timeline by the global effect speed.
        // Store samples in animation-clock units to avoid applying the speed twice.
        double frameSeconds = sampleSeconds * speed;
        int zones = topology == LightingKeyboardTopology.ThreeZone ? 3 : 4;
        var engineSettings = new EffectSettings
        {
            Color = settings.Color.ToEngineRgb(),
            Color2 = settings.Color2.ToEngineRgb(),
            Color3 = settings.Color3.ToEngineRgb(),
            Color4 = settings.Color4.ToEngineRgb(),
            UseFourColors = settings.UseFourColors,
            AutoColor = settings.AutoColor,
            Speed = speed,
            ZoneCount = zones
        };
        var frame = new EngineFrame();
        var cells = new LightingRgb[LightingCellGeometry.CellCount];
        var previousCells = new LightingRgb[LightingCellGeometry.CellCount];
        var zoneColors = new LightingRgb[zones];
        var frames = new List<LightingAnimationFrameData>(sampleCount);
        // Store unscaled colors: the animation player applies the existing brightness setting.
        for (int step = 0; step < sampleCount * sampleEvery; step++)
        {
            double time = step * delta;
            frame.Fill(EngineRgb.Black);
            effect.Render(frame, new EffectContext(time * speed, time, delta, engineSettings, null, Array.Empty<int>()));
            if (step % sampleEvery != 0) continue;
            for (int cell = 0; cell < cells.Length; cell++)
                cells[cell] = LightingRgb.FromEngineRgb(frame.Cells[cell]);

            if (topology != LightingKeyboardTopology.PerKey)
            {
                LightingCellGeometry.AverageIntoZones(cells, zoneColors);
                LightingCellGeometry.SpreadZones(zoneColors, cells);
            }

            // Collapse identical consecutive samples without shortening the captured period.
            if (frames.Count > 0 && cells.AsSpan().SequenceEqual(previousCells)
                && frames[^1].Hold + frameSeconds <= LightingAnimationFrameData.MaxHold)
            {
                frames[^1] = frames[^1] with { Hold = frames[^1].Hold + frameSeconds };
            }
            else
            {
                frames.Add(LightingAnimationFrameData.FromCells(cells, 0, frameSeconds));
                cells.CopyTo(previousCells, 0);
            }
        }

        return new LightingAnimationData { Frames = frames };
    }

    public LightingAnimationData? CreateStarterAnimation(string starterKey, LightingRgb brushColor)
    {
        var created = AnimationStarters.Create(starterKey, brushColor.ToEngineRgb());
        return created is null ? null : FromEngineAnimation(created);
    }

    public int ActiveAnimationFrameIndex => Effects.Animation.ActiveFrameIndex;

    public void ActivateAnimation(LightingAnimationData? animation, int pinnedFrame = -1, bool fromStart = false)
    {
        var compiled = animation is null ? null : ToEngineAnimation(animation).Compile();
        Effects.Animation.Show(compiled, pinnedFrame, fromStart);
        UnifiedLightingEngine? engine;
        lock (_gate) engine = _engine;
        engine?.NotifyEffectContentChanged();
    }

    private static KeyAnimation ToEngineAnimation(LightingAnimationData data) => new()
    {
        Name = data.Name,
        Music = data.Music,
        Frames = (data.Frames ?? []).Select(f => new AnimationFrame
        {
            Hold = f.Hold,
            Fade = f.Fade,
            Keys = new Dictionary<string, string>(f.Keys ?? [], StringComparer.OrdinalIgnoreCase),
        }).ToList(),
    };

    private static LightingAnimationData FromEngineAnimation(KeyAnimation anim) => new()
    {
        Name = anim.Name,
        Music = anim.Music,
        Frames = (anim.Frames ?? []).Select(f => new LightingAnimationFrameData
        {
            Hold = f.Hold,
            Fade = f.Fade,
            Keys = new Dictionary<string, string>(f.Keys ?? [], StringComparer.OrdinalIgnoreCase),
        }).ToList(),
    };

    // ---- Catalogs derived directly from PreySense.Lighting.Effects ----

    internal static string TitleCaseEffectName(string name)
    {
        if (string.IsNullOrWhiteSpace(name))
            return name;

        var chars = name.ToCharArray();
        bool capitalizeNext = true;
        for (int i = 0; i < chars.Length; i++)
        {
            char c = chars[i];
            if (char.IsLetter(c))
            {
                if (capitalizeNext)
                    chars[i] = char.ToUpperInvariant(c);
                capitalizeNext = false;
            }
            else if (char.IsWhiteSpace(c) || c == '-' || c == '/' || c == '(')
            {
                capitalizeNext = true;
            }
            else if (c != '\'')
            {
                capitalizeNext = false;
            }
        }
        return new string(chars);
    }

    private static string DisplayNameFor(IEffect effect) => effect.Id switch
    {
        "static" => "Static Color",
        "animation" => "Custom Animation",
        _ => TitleCaseEffectName(effect.Name)
    };

    private static LightingEffectDescriptor ToDescriptor(IEffect effect, string? hwTagOverride = null)
    {
        bool isHw = effect is KeyboardEffect;
        string? hwTag = hwTagOverride ?? (effect is KeyboardEffect kb ? $"HW:{(int)kb.Effect}" : null);
        bool usesColor1 = effect is KeyboardEffect kbFx ? kbFx.UsesColor
            : TwoColorIds.Contains(effect.Id) || PrimaryColorIds.Contains(effect.Id);
        bool usesColor2 = !isHw && (TwoColorIds.Contains(effect.Id) || SecondaryColorIds.Contains(effect.Id));
        bool supportsAutoColor = !isHw && (AutoOnlyIds.Contains(effect.Id)
            || ((usesColor1 || usesColor2) && !NoAutoColorIds.Contains(effect.Id)));
        bool supportsSpeed = !NoSpeedIds.Contains(effect.Id)
            && !effect.UsesAudio
            && !effect.UsesKeys
            && effect.Category is not (EffectCategory.Music or EffectCategory.Typing);
        bool supportsDir = effect is KeyboardEffect { Effect: BuiltInEffect.Wave or BuiltInEffect.Ripple };
        return new LightingEffectDescriptor(
            Id: effect.Id,
            DefaultName: DisplayNameFor(effect),
            Category: effect.Category,
            UsesAudio: effect.UsesAudio,
            UsesKeys: effect.UsesKeys,
            WorksAsOverlay: effect.WorksAsOverlay,
            UsesColor: usesColor1,
            UsesColor2: usesColor2,
            IsHardwareEffect: isHw,
            HardwareTag: hwTag,
            SupportsDirection: supportsDir,
            SupportsSpeed: supportsSpeed,
            SupportsAutoColor: supportsAutoColor,
            SupportsFourColors: !isHw && FourColorIds.Contains(effect.Id));
    }

    private static readonly Lazy<IReadOnlyList<LightingEffectDescriptor>> PerKeyCatalog = new(() =>
        Effects.All.Where(e => e.Id != "custom").Select(e => ToDescriptor(e)).ToList());

    private static readonly Lazy<IReadOnlyList<LightingEffectDescriptor>> ZoneCatalog = new(() =>
    {
        var list = Effects.ZoneEffects.Where(e => e.Id != "custom").Select(e => ToDescriptor(e)).ToList();
        list.Add(new("kb-breathing", "Breathing (Hardware)", LightingCategoryIds.Keyboard, UsesColor: true, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:1"));
        list.Add(new("kb-neon", "Neon Wave (Hardware)", LightingCategoryIds.Keyboard, UsesColor: false, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:2"));
        list.Add(new("kb-wave", "Color Wave (Hardware)", LightingCategoryIds.Keyboard, UsesColor: false, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:3", SupportsDirection: true));
        list.Add(new("kb-ripple", "Ripple (Hardware)", LightingCategoryIds.Keyboard, UsesColor: true, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:4", SupportsDirection: true));
        list.Add(new("kb-zoom", "Zoom (Hardware)", LightingCategoryIds.Keyboard, UsesColor: false, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:5"));
        list.Add(new("kb-snake", "Snake (Hardware)", LightingCategoryIds.Keyboard, UsesColor: true, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:6"));
        list.Add(new("kb-disco", "Disco (Hardware)", LightingCategoryIds.Keyboard, UsesColor: false, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:7"));
        return list;
    });
}
