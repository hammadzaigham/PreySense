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
using PreySense.Rgb;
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
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        WriteIndented = true,
        PropertyNameCaseInsensitive = true
    };

    private sealed class LightingStoreDocument
    {
        public List<string> Favorites { get; set; } = new();
        public List<string> Swatches { get; set; } = new();
        public List<KeyAnimation> Animations { get; set; } = new();
    }

    // Capabilities reflect the parameters actually read by the integrated effect renderers.
    // Fixed-palette effects must not expose a color picker that cannot affect their output.
    private static readonly HashSet<string> TwoColorIds = new(StringComparer.Ordinal)
    {
        "collision", "nitro-collision", "hourglass",
        "gradient", "wave", "radar", "spotlight", "aurora", "stars", "lightning",
        "spectrum", "pulse", "reactive",
        "amb-tide", "amb-clouds", "amb-breath-wave", "amb-moonlight", "amb-lava", "amb-fireflies", "amb-zen",
        "pat-plasma", "pat-kaleido", "pat-spiral", "pat-tunnel", "pat-checker",
        "pat-stripes", "pat-moire", "pat-cells", "pat-chevrons", "pat-diamonds",
        "pat-interference", "pat-dissolve", "pat-turning-gradient", "pat-ribbons",
        "snow", "nat-bubbles", "spc-galaxy", "spc-nebula",
        "ret-life", "ret-blocks", "ret-bounce", "ret-rally", "ret-snake-hunt", "ret-sort", "ret-loading",
        "sci-circuit", "sci-scan-beam", "sci-data-stream", "sci-hud", "sci-glitch",
        "sci-dna", "sci-charging", "cel-candy-cane", "cel-hearts", "hnd-clock", "hnd-gaming", "hnd-shortcuts",
        "mus-mirror", "mus-beat-rings", "mus-bass-wave", "mus-treble-sparkle",
        "mus-disco", "mus-aurora", "mus-row-eq", "mus-circle", "typ-paint", "typ-shadow",
        "nitro-sweep", "nitro-fill", "nitro-lava", "nitro-siren", "nitro-party", "nitro-music-zones", "nitro-beat",
        "nitro-type-speed", "nitro-chase", "nitro-comet", "nitro-music-flow",
    };

    // Effects that actually interpolate an ordered palette (or cycle its four stops).
    private static readonly HashSet<string> FourColorIds = new(StringComparer.Ordinal)
    {
        "gradient", "wave", "aurora", "spectrum", "pulse",
        "amb-breath-wave", "pat-plasma", "pat-kaleido", "pat-checker",
        "pat-stripes", "pat-moire", "pat-cells", "pat-chevrons",
        "pat-dissolve", "pat-turning-gradient", "pat-ribbons",
        "ret-blocks", "ret-sort", "ret-loading", "sci-glitch", "sci-charging",
        "mus-mirror", "mus-bass-wave", "mus-aurora", "mus-row-eq", "mus-circle",
        "typ-paint", "nitro-sweep", "nitro-fill", "nitro-lava", "nitro-party", "nitro-music-zones",
        "nitro-beat", "nitro-type-speed", "nitro-chase", "nitro-music-flow",
    };

    private static readonly HashSet<string> PrimaryColorIds = new(StringComparer.Ordinal)
    {
        "static", "custom", "breathing", "marquee", "snake", "heartbeat", "ripples", "raindrop", "matrix",
        "ripple", // PreySense maps this effect's single accent to the primary color.
        "spc-warp", "spc-shooting-stars", "spc-pulsar", "spc-constellations",
        "sci-hologram", "sci-reactor", "sci-terminal", "hnd-focus", "hnd-night-light",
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
        "fire", "fireball", "cel-colour-festival",
        "mus-vu", "mus-spectrogram", "mus-fire", "typing-fireball", "typing-heatmap",
        "typ-frost", "nitro-type-heat",
    };

    private static readonly HashSet<string> NoAutoColorIds = new(StringComparer.Ordinal)
    {
        "static", "custom", "spectrum", "pulse",
    };

    private static readonly HashSet<string> NoSpeedIds = new(StringComparer.OrdinalIgnoreCase)
    {
        "static", "custom", "gradient", "hnd-clock", "hnd-typing-guide", "hnd-focus", "hnd-shortcuts", "hnd-night-light", "kb-static",
    };

    private readonly string _lightingJsonPath;
    private readonly HashSet<string> _favorites = new(StringComparer.OrdinalIgnoreCase);
    private readonly List<string> _swatches = new();
    private readonly List<KeyAnimation> _animations = new();
    private readonly object _gate = new();
    private readonly HashSet<object> _livePreviewOwners = [];
    private UnifiedLightingEngine? _engine;
    private LightingKeyboardTopology _topology = LightingKeyboardTopology.PerKey;
    private LightingDeviceInfo? _keyboard;
    private IReadOnlyList<LightingEffectDescriptor>? _deviceCatalog;

    public event EventHandler? FavoritesChanged;
    public event EventHandler? AnimationsChanged;

    public LightingStudioSettings Settings { get; } = new();
    public IReadOnlyList<string> StarterNames => AnimationStarters.Names;

    public LocalLightingEditorHost(string? rootFolderOverride = null)
        : this(engine: null, rootFolderOverride: rootFolderOverride)
    {
    }

    public LocalLightingEditorHost(UnifiedLightingEngine? engine, string? rootFolderOverride = null)
    {
        _engine = engine;
        _lightingJsonPath = ResolveLightingJsonPath(rootFolderOverride);
        LoadDocumentFromDisk();
    }

    public void AttachEngine(UnifiedLightingEngine? engine)
    {
        UnifiedLightingEngine? previous;
        object[] owners;
        lock (_gate)
        {
            previous = _engine;
            _engine = engine;
            owners = _livePreviewOwners.Count > 0 ? [.. _livePreviewOwners] : [];
        }
        if (previous is not null && !ReferenceEquals(previous, engine))
        {
            foreach (object owner in owners)
                previous.SetLivePreviewDemand(owner, false);
        }
        if (engine is not null)
        {
            foreach (object owner in owners)
                engine.SetLivePreviewDemand(owner, true);
        }
    }

    public void SetLivePreviewDemand(object owner, bool active)
    {
        ArgumentNullException.ThrowIfNull(owner);
        UnifiedLightingEngine? engine;
        lock (_gate)
        {
            if (active) _livePreviewOwners.Add(owner);
            else _livePreviewOwners.Remove(owner);
            engine = _engine;
        }
        engine?.SetLivePreviewDemand(owner, active);
    }

    private static string ResolveLightingJsonPath(string? rootFolderOverride)
    {
        if (!string.IsNullOrWhiteSpace(rootFolderOverride))
        {
            return rootFolderOverride.EndsWith(".json", StringComparison.OrdinalIgnoreCase)
                ? rootFolderOverride
                : Path.Combine(rootFolderOverride, "lighting.json");
        }

        try
        {
            string? configDir = Path.GetDirectoryName(ConfigurationService.Instance.ConfigPath);
            if (!string.IsNullOrWhiteSpace(configDir))
                return Path.Combine(configDir, "lighting.json");
        }
        catch { }

        return Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "PreySense", "lighting.json");
    }

    public IReadOnlyList<LightingEffectDescriptor> GetEffects(LightingKeyboardTopology topology)
    {
        _topology = topology;
        return topology switch
        {
            LightingKeyboardTopology.PerKey => _deviceCatalog ?? PerKeyCatalog.Value,
            LightingKeyboardTopology.ThreeZone => ThreeZoneCatalog.Value,
            _ => FourZoneCatalog.Value
        };
    }

    internal void SetPerKeyKeyboard(LightingDeviceInfo keyboard)
    {
        if (ReferenceEquals(keyboard, _keyboard)) return;
        _keyboard = keyboard;
        var modes = keyboard.GetEditorModes();
        var catalog = new List<LightingEffectDescriptor>();
        foreach (var effect in PerKeyCatalog.Value)
        {
            if (!effect.IsHardwareEffect && effect.Id is not ("dazzling" or "blue-matrix"))
            {
                catalog.Add(effect);
                continue;
            }

            string key = effect.Id switch
            {
                "blue-matrix" => "matrix",
                "dazzling" => "dazzling",
                _ => effect.Id[3..]
            };
            var mode = modes.FirstOrDefault(m => m.Value > 0 && OemUsbLightingProtocol.EffectKey(m.Name) == key);
            if (mode is null)
            {
                if (!effect.IsHardwareEffect) catalog.Add(effect);
                continue;
            }
            bool colorCycle = mode.Name.Equals("Color Cycle", StringComparison.OrdinalIgnoreCase);
            catalog.Add(effect with
            {
                DefaultName = colorCycle ? "Rainbow Cycle" : effect.DefaultName,
                LocalizationKey = colorCycle ? "Rainbow_Cycle" : effect.LocalizationKey,
                Category = LightingCategoryIds.Keyboard,
                IsHardwareEffect = true,
                HardwareTag = $"HW:{mode.Value}",
                UsesColor = mode.SupportsColorFields,
                SupportsSpeed = mode.SupportsSpeed,
                SupportsDirection = mode.SupportsDirection
            });
        }
        _deviceCatalog = catalog;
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
        if (effectId is "custom" or "mode")
            return new PreviewState(null);
        if (effectId is "animation")
            return new PreviewState(new AnimationEffect());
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

        if (effect is AnimationEffect previewAnim && !ReferenceEquals(previewAnim, Effects.Animation))
        {
            var liveAnim = Effects.Animation.Animation;
            int livePinned = Effects.Animation.PinnedFrame;
            if (!ReferenceEquals(previewAnim.Animation, liveAnim) || previewAnim.PinnedFrame != livePinned)
                previewAnim.Show(liveAnim, livePinned, fromStart: !ReferenceEquals(previewAnim.Animation, liveAnim));
        }

        double speed = Math.Clamp(settings.Speed, 0.1, 4.0);
        var engineSettings = new EffectSettings
        {
            Color = settings.Color.ToEngineRgb(),
            Color2 = string.Equals(effect.Id, "ripple", StringComparison.OrdinalIgnoreCase)
                ? settings.Color.ToEngineRgb()
                : settings.Color2.ToEngineRgb(),
            Color3 = settings.Color3.ToEngineRgb(),
            Color4 = settings.Color4.ToEngineRgb(),
            Speed = speed,
            AutoColor = settings.AutoColor,
            ZoneCount = _topology == LightingKeyboardTopology.ThreeZone ? 3 : 4,
        };

        IAudioSpectrum? audio = null;
        if (demoAudio && effect.UsesAudio)
        {
            var demo = pState is not null ? (pState.Audio ??= new DemoAudio()) : new DemoAudio();
            demo.Time = timeSeconds;
            audio = demo;
        }

        var frame = pState?.Frame ?? new EngineFrame();
        frame.Fill(EngineRgb.Black);
        var ctx = new EffectContext(timeSeconds * speed, timeSeconds, deltaSeconds, engineSettings, audio, keyPresses);
        effect.Render(frame, ctx);

        var src = frame.Cells;
        for (int i = 0; i < len; i++)
            cells[i] = LightingRgb.FromEngineRgb(src[i]);
    }

    private IEffect? ResolveEngineEffect(string effectId)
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

        if (_keyboard != null && _topology == LightingKeyboardTopology.PerKey && Effects.Find(effectId) is KeyboardEffect keyboard)
            return keyboard;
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

    public bool SetFavoriteAndSave(string effectId, bool favorite)
    {
        SetFavorite(effectId, favorite);
        return true;
    }

    public void SetFavorite(string effectId, bool favorite)
    {
        if (string.IsNullOrWhiteSpace(effectId)) return;
        bool changed;
        lock (_gate)
        {
            changed = favorite ? _favorites.Add(effectId) : _favorites.Remove(effectId);
            if (changed) SaveDocumentLocked();
        }
        if (changed) FavoritesChanged?.Invoke(this, EventArgs.Empty);
    }

    private void LoadDocumentFromDisk()
    {
        try
        {
            if (!File.Exists(_lightingJsonPath)) return;
            var doc = JsonSerializer.Deserialize<LightingStoreDocument>(File.ReadAllText(_lightingJsonPath), JsonOptions);
            if (doc is null) return;
            lock (_gate)
            {
                _favorites.Clear();
                foreach (string id in doc.Favorites ?? [])
                    if (!string.IsNullOrWhiteSpace(id)) _favorites.Add(id);

                _swatches.Clear();
                foreach (string hex in doc.Swatches ?? [])
                    if (!string.IsNullOrWhiteSpace(hex)) _swatches.Add(hex);

                _animations.Clear();
                foreach (var anim in doc.Animations ?? [])
                {
                    if (anim is not null && !string.IsNullOrWhiteSpace(anim.Name))
                        _animations.Add(anim.Cleaned());
                }
            }
        }
        catch { }
    }

    private void SaveDocumentLocked()
    {
        try
        {
            string? dir = Path.GetDirectoryName(_lightingJsonPath);
            if (!string.IsNullOrEmpty(dir))
                Directory.CreateDirectory(dir);
            var doc = new LightingStoreDocument
            {
                Favorites = _favorites.Order(StringComparer.OrdinalIgnoreCase).ToList(),
                Swatches = _swatches.ToList(),
                Animations = _animations.Select(a => a.Cleaned()).ToList()
            };
            string tmp = _lightingJsonPath + ".tmp";
            File.WriteAllText(tmp, JsonSerializer.Serialize(doc, JsonOptions));
            File.Move(tmp, _lightingJsonPath, overwrite: true);
        }
        catch { }
    }

    // ---- Swatches (stored in lighting.json) ----

    public IReadOnlyList<LightingRgb> LoadCustomSwatches()
    {
        lock (_gate)
        {
            return _swatches
                .Select(s => LightingRgb.TryParse(s, out var c) ? (LightingRgb?)c : null)
                .OfType<LightingRgb>()
                .ToList();
        }
    }

    public void SaveCustomSwatches(IEnumerable<LightingRgb> swatches)
    {
        ArgumentNullException.ThrowIfNull(swatches);
        lock (_gate)
        {
            _swatches.Clear();
            foreach (var c in swatches)
                _swatches.Add(c.ToBareHex());
            SaveDocumentLocked();
        }
    }

    // ---- Animations (stored in lighting.json) ----

    public IReadOnlyList<string> ListAnimations()
    {
        lock (_gate)
            return _animations.Select(a => a.Name).Order(StringComparer.OrdinalIgnoreCase).ToList();
    }

    public LightingAnimationData? LoadAnimation(string name)
    {
        if (string.IsNullOrWhiteSpace(name)) return null;
        string trimmed = name.Trim();
        lock (_gate)
        {
            var found = _animations.FirstOrDefault(a => string.Equals(a.Name, trimmed, StringComparison.OrdinalIgnoreCase));
            return found is null ? null : FromEngineAnimation(found);
        }
    }

    public bool AnimationExists(string name)
    {
        if (string.IsNullOrWhiteSpace(name)) return false;
        string trimmed = name.Trim();
        lock (_gate)
            return _animations.Any(a => string.Equals(a.Name, trimmed, StringComparison.OrdinalIgnoreCase));
    }

    public void SaveAnimation(LightingAnimationData animation)
    {
        if (string.IsNullOrWhiteSpace(animation.Name))
            throw new ArgumentException("Animation name cannot be empty.", nameof(animation));
        var cleaned = ToEngineAnimation(animation).Cleaned();
        lock (_gate)
        {
            int idx = _animations.FindIndex(a => string.Equals(a.Name, cleaned.Name, StringComparison.OrdinalIgnoreCase));
            if (idx >= 0) _animations[idx] = cleaned;
            else _animations.Add(cleaned);
            SaveDocumentLocked();
        }
        AnimationsChanged?.Invoke(this, EventArgs.Empty);
    }

    public void DeleteAnimation(string name)
    {
        if (string.IsNullOrWhiteSpace(name)) return;
        string trimmed = name.Trim();
        bool removed;
        lock (_gate)
        {
            removed = _animations.RemoveAll(a => string.Equals(a.Name, trimmed, StringComparison.OrdinalIgnoreCase)) > 0;
            if (removed) SaveDocumentLocked();
        }
        if (removed) AnimationsChanged?.Invoke(this, EventArgs.Empty);
    }

    public string UniqueAnimationName(string stem) => UniqueAnimationNameLocked(string.IsNullOrWhiteSpace(stem) ? "Animation" : stem);

    private string UniqueAnimationNameLocked(string stem)
    {
        string baseName = stem.Trim();
        if (baseName.Length == 0) baseName = "Animation";
        lock (_gate)
        {
            if (!_animations.Any(a => string.Equals(a.Name, baseName, StringComparison.OrdinalIgnoreCase)))
                return baseName;
            for (int i = 2; ; i++)
            {
                string candidate = $"{baseName} {i}";
                if (!_animations.Any(a => string.Equals(a.Name, candidate, StringComparison.OrdinalIgnoreCase)))
                    return candidate;
            }
        }
    }

    public LightingAnimationData ImportAnimation(string filePath)
    {
        var file = new FileInfo(filePath);
        if (!file.Exists) throw new InvalidDataException("That file isn't there any more.");
        if (file.Length > AnimationStore.MaxImportBytes) throw new InvalidDataException("That file is too big to be a lighting animation.");

        KeyAnimation? animation;
        try { animation = JsonSerializer.Deserialize<KeyAnimation>(File.ReadAllText(filePath), JsonOptions); }
        catch (Exception e) when (e is JsonException or NotSupportedException) { animation = null; }
        if (animation?.Frames is not { Count: > 0 } || animation.Frames.All(f => f is null))
            throw new InvalidDataException("That file isn't a valid lighting animation.");

        string cleanName = new string((animation.Name ?? "").Where(ch => !char.IsControl(ch)).ToArray()).Trim();
        if (cleanName.Length > 60) cleanName = cleanName[..60].Trim();
        if (cleanName.Length == 0)
            cleanName = new string(Path.GetFileNameWithoutExtension(filePath).Where(ch => !char.IsControl(ch)).ToArray()).Trim();
        if (cleanName.Length == 0) cleanName = "Animation";

        KeyAnimation saved;
        lock (_gate)
        {
            saved = animation.Cleaned() with { Name = UniqueAnimationNameLocked(cleanName) };
            _animations.Add(saved);
            SaveDocumentLocked();
        }
        AnimationsChanged?.Invoke(this, EventArgs.Empty);
        return FromEngineAnimation(saved);
    }

    public void ExportAnimation(LightingAnimationData animation, string filePath) =>
        AnimationStore.Export(ToEngineAnimation(animation), filePath);

    internal static KeyAnimation? TryLoadEngineAnimation(string name, string? rootOverride = null)
    {
        if (string.IsNullOrWhiteSpace(name)) return null;
        string path = ResolveLightingJsonPath(rootOverride);
        try
        {
            if (!File.Exists(path)) return null;
            var doc = JsonSerializer.Deserialize<LightingStoreDocument>(File.ReadAllText(path), JsonOptions);
            return doc?.Animations?
                .FirstOrDefault(a => a is not null && string.Equals(a.Name, name.Trim(), StringComparison.OrdinalIgnoreCase))
                ?.Cleaned();
        }
        catch { return null; }
    }

    public LightingAnimationData? CreateEffectAnimation(string effectId, LightingKeyboardTopology topology,
        LightingStudioSettings settings, double durationSeconds)
    {
        var catalog = GetEffects(topology);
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

    public bool IsLiveAnimationEngineActive
    {
        get
        {
            UnifiedLightingEngine? engine;
            lock (_gate) engine = _engine;
            return engine is { IsRunning: true, IsIdleDimmed: false }
                && ReferenceEquals(engine.Effect, Effects.Animation);
        }
    }

    internal static CompiledAnimation CompileAnimation(LightingAnimationData data) =>
        ToEngineAnimation(data).Compile();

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

    internal static string? ResourceKeyForEffectId(string? effectId)
    {
        if (string.IsNullOrWhiteSpace(effectId))
            return null;
        if (effectId == "nitro-screen-mirror") return "Lighting_Fx_screen_mirror";
        if (effectId == "nitro-collision") return "Lighting_Fx_collision";
        if (effectId == "dazzling") return "Lighting_Mode_Dazzling";
        if (effectId == "blue-matrix") return "Lighting_Mode_Matrix";
        if (string.Equals(effectId, "mode", StringComparison.OrdinalIgnoreCase))
            return "Mode";
        if (string.Equals(effectId, "__NONE__", StringComparison.OrdinalIgnoreCase))
            return "None";
        return "Lighting_Fx_" + effectId.Replace('-', '_').ToLowerInvariant();
    }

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
            && effect.Category is not (EffectCategory.Music or EffectCategory.Typing or EffectCategory.Screen);
        bool supportsDir = effect is KeyboardEffect { Effect: BuiltInEffect.Wave or BuiltInEffect.Ripple };
        return new LightingEffectDescriptor(
            Id: effect.Id,
            DefaultName: DisplayNameFor(effect),
            Category: effect.Category,
            LocalizationKey: ResourceKeyForEffectId(effect.Id),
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
            PaletteColorCount: !isHw && FourColorIds.Contains(effect.Id) ? 4 : 0);
    }

    private static readonly Lazy<IReadOnlyList<LightingEffectDescriptor>> DynamicBarCatalog = new(() =>
    {
        var list = new List<LightingEffectDescriptor>();
        if (Effects.Find("gradient") is { } grad)
            list.Add(ToDescriptor(grad));
        foreach (var fx in Effects.ZoneEffects)
        {
            if (fx.UsesKeys || fx is KeyboardEffect or ZoneCollisionEffect or ZoneScreenMirrorEffect || fx.Id is "static" or "custom" or "animation")
                continue;
            list.Add(ToDescriptor(fx));
        }
        return list;
    });

    internal static IReadOnlyList<LightingEffectDescriptor> GetDynamicBarEffects() => DynamicBarCatalog.Value;

    private static readonly Lazy<IReadOnlyList<LightingEffectDescriptor>> PerKeyCatalog = new(() =>
        Effects.All.Where(e => e.Id != "custom").Select(e => ToDescriptor(e)).ToList());

    private static readonly Lazy<IReadOnlyList<LightingEffectDescriptor>> ThreeZoneCatalog = new(() => BuildZoneCatalog(3));
    private static readonly Lazy<IReadOnlyList<LightingEffectDescriptor>> FourZoneCatalog = new(() => BuildZoneCatalog(4));

    private static IReadOnlyList<LightingEffectDescriptor> BuildZoneCatalog(int count)
    {
        var list = Effects.ForZoneCount(count).Where(e => e.Id != "custom").Select(e => ToDescriptor(e)).ToList();
        list.Add(new("kb-breathing", "Breathing (Hardware)", LightingCategoryIds.Keyboard, LocalizationKey: "Lighting_Fx_zone_kb_breathing", UsesColor: true, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:1"));
        list.Add(new("kb-neon", "Neon Wave (Hardware)", LightingCategoryIds.Keyboard, LocalizationKey: "Lighting_Fx_zone_kb_neon", UsesColor: false, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:2"));
        list.Add(new("kb-wave", "Color Wave (Hardware)", LightingCategoryIds.Keyboard, LocalizationKey: "Lighting_Fx_zone_kb_wave", UsesColor: false, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:3", SupportsDirection: true));
        list.Add(new("kb-ripple", "Ripple (Hardware)", LightingCategoryIds.Keyboard, LocalizationKey: "Lighting_Fx_zone_kb_ripple", UsesColor: true, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:4", SupportsDirection: true));
        list.Add(new("kb-zoom", "Zoom (Hardware)", LightingCategoryIds.Keyboard, LocalizationKey: "Lighting_Fx_zone_kb_zoom", UsesColor: false, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:5"));
        list.Add(new("kb-snake", "Snake (Hardware)", LightingCategoryIds.Keyboard, LocalizationKey: "Lighting_Fx_zone_kb_snake", UsesColor: true, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:6"));
        list.Add(new("kb-disco", "Disco (Hardware)", LightingCategoryIds.Keyboard, LocalizationKey: "Lighting_Fx_zone_kb_disco", UsesColor: false, UsesColor2: false, IsHardwareEffect: true, HardwareTag: "HW:7"));
        return list;
    }
}
