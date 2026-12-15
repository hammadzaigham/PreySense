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

    private static readonly HashSet<string> NoColor1Ids = new(StringComparer.OrdinalIgnoreCase)
    {
        "animation", "rainbow", "neon", "amb-candle", "amb-sunset", "pat-plasma", "pat-kaleidoscope",
        "matrix", "snow", "fire", "fireball", "nat-sunrise", "nat-lava", "nat-leaves", "spc-solar",
        "ret-blocks", "ret-sort", "ret-8bit", "cel-fireworks", "cel-festive", "cel-diyas",
        "cel-holi", "cel-candycane", "hnd-nightlight", "mus-fire", "mus-disco", "mus-mood",
        "confetti", "typ-rainbow", "kb-neon", "kb-wave", "kb-disco",
        "nitro-drift", "nitro-party", "nitro-siren", "nitro-pastel", "nitro-ocean", "nitro-embers",
        "nitro-day", "nitro-aurora", "nitro-forest", "nitro-stars", "nitro-candle",
        "nitro-music-zones", "nitro-beat", "nitro-music-flow", "nitro-type-rainbow",
    };

    private static readonly HashSet<string> SingleColorOnlyIds = new(StringComparer.OrdinalIgnoreCase)
    {
        "static", "custom", "breathing", "kb-static", "kb-breathing", "kb-ripple", "kb-spot",
        "kb-snake", "kb-raindrop", "kb-lightning", "kb-star", "kb-fireball", "kb-snow", "kb-heartbeat",
        "kb-zoom", "nitro-scanner",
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
    public event EventHandler? ProfilesChanged;
    public event EventHandler? AnimationsChanged;

    public LightingStudioSettings Settings { get; } = new();
    public IReadOnlyList<string> StarterNames => AnimationStarters.Names;

    private string ProfilesFolder => Path.Combine(_rootFolder, "profiles");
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
            Color2 = settings.Color2.ToEngineRgb(),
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
                1 => Effects.Find("kb-breathing"),
                2 => Effects.Find("kb-neon"),
                3 => Effects.Find("kb-wave"),
                4 => Effects.Find("kb-ripple"),
                5 => Effects.Find("spotlight"),
                6 => Effects.Find("kb-snake"),
                7 => Effects.Find("kb-star"),
                _ => Effects.Find("kb-static") ?? Effects.Static,
            };
        }

        return Effects.Find(effectId);
    }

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

    // ---- Profiles (delegated to PreySense.Lighting.Profiles.ProfileStore) ----

    public IReadOnlyList<string> ListProfiles() => ProfileStore.List(ProfilesFolder);

    public LightingProfileData? LoadProfile(string name)
    {
        if (string.IsNullOrWhiteSpace(name)) return null;
        var p = ProfileStore.Load(name, ProfilesFolder);
        return p is null ? null : new LightingProfileData
        {
            Name = p.Name,
            Effect = p.Effect,
            Color = p.Color,
            Color2 = p.Color2,
            Speed = p.Speed,
            AutoColor = p.AutoColor,
            Overlay = p.Overlay,
            Brightness = p.Brightness,
            Keys = new Dictionary<string, string>(p.Keys, StringComparer.OrdinalIgnoreCase),
            Animation = p.Animation,
        };
    }

    public void SaveProfile(LightingProfileData profile)
    {
        if (string.IsNullOrWhiteSpace(profile.Name))
            throw new ArgumentException("Profile name cannot be empty.", nameof(profile));

        ProfileStore.Save(new Profile
        {
            Name = profile.Name,
            Effect = profile.Effect,
            Color = profile.Color,
            Color2 = profile.Color2,
            Speed = profile.Speed,
            AutoColor = profile.AutoColor,
            Overlay = profile.Overlay,
            Brightness = profile.Brightness,
            Keys = new Dictionary<string, string>(profile.Keys, StringComparer.OrdinalIgnoreCase),
            Animation = profile.Animation,
        }, ProfilesFolder);
        ProfilesChanged?.Invoke(this, EventArgs.Empty);
    }

    public void DeleteProfile(string name)
    {
        if (string.IsNullOrWhiteSpace(name)) return;
        ProfileStore.Delete(name, ProfilesFolder);
        ProfilesChanged?.Invoke(this, EventArgs.Empty);
    }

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

    public LightingAnimationData? CreateStarterAnimation(string starterKey, LightingRgb brushColor)
    {
        var created = AnimationStarters.Create(starterKey, brushColor.ToEngineRgb());
        return created is null ? null : FromEngineAnimation(created);
    }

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
        "custom" => "Custom (Paint Keys)",
        "animation" => "Your Animation",
        _ => TitleCaseEffectName(effect.Name)
    };

    private static LightingEffectDescriptor ToDescriptor(IEffect effect, string? hwTagOverride = null)
    {
        bool isHw = effect is KeyboardEffect;
        string? hwTag = hwTagOverride ?? (effect is KeyboardEffect kb ? $"HW:{(int)kb.Effect}" : null);
        bool usesColor1 = effect is KeyboardEffect kbFx ? kbFx.UsesColor : !NoColor1Ids.Contains(effect.Id);
        bool usesColor2 = !isHw && usesColor1 && !SingleColorOnlyIds.Contains(effect.Id);
        bool supportsSpeed = !NoSpeedIds.Contains(effect.Id);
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
            SupportsSpeed: supportsSpeed);
    }

    private static readonly Lazy<IReadOnlyList<LightingEffectDescriptor>> PerKeyCatalog = new(() =>
        Effects.All.Select(e => ToDescriptor(e)).ToList());

    private static readonly Lazy<IReadOnlyList<LightingEffectDescriptor>> ZoneCatalog = new(() =>
    {
        var list = Effects.ZoneEffects.Select(e => ToDescriptor(e)).ToList();
        list.Add(new("kb-breathing", "Breathing (Hardware)", LightingCategoryIds.Keyboard, UsesColor: true, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:1"));
        list.Add(new("kb-neon", "Neon Wave (Hardware)", LightingCategoryIds.Keyboard, UsesColor: false, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:2"));
        list.Add(new("kb-wave", "Color Wave (Hardware)", LightingCategoryIds.Keyboard, UsesColor: false, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:3", SupportsDirection: true));
        list.Add(new("kb-ripple", "Ripple (Hardware)", LightingCategoryIds.Keyboard, UsesColor: true, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:4", SupportsDirection: true));
        list.Add(new("kb-zoom", "Zoom (Hardware)", LightingCategoryIds.Keyboard, UsesColor: true, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:5"));
        list.Add(new("kb-snake", "Snake (Hardware)", LightingCategoryIds.Keyboard, UsesColor: true, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:6"));
        list.Add(new("kb-disco", "Disco (Hardware)", LightingCategoryIds.Keyboard, UsesColor: false, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:7"));
        return list;
    });
}
