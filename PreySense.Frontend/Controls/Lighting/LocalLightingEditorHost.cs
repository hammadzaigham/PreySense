using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Controls.Lighting;

/// <summary>
/// Self-contained host for lighting previews, JSON animations, profiles, swatches, and favorites.
/// Stores user data alongside preysense.json under a "lighting" folder; delegates live hardware streaming
/// when paired with MainViewModel or PreySense.Lighting.UnifiedLightingEngine.
/// </summary>
public sealed class LocalLightingEditorHost : ILightingEditorHost
{
    private static readonly JsonSerializerOptions JsonOptions = new() { WriteIndented = true };
    private const long MaxImportBytes = 5 * 1024 * 1024;
    private const int MaxNameLength = 60;

    private readonly string _rootFolder;
    private readonly LightingRgb[] _paintedCells = new LightingRgb[LightingCellGeometry.CellCount];
    private readonly LightingRgb[] _latestFrame = new LightingRgb[LightingCellGeometry.CellCount];
    private readonly HashSet<string> _favorites = new(StringComparer.OrdinalIgnoreCase);
    private readonly object _gate = new();
    private LightingAnimationData? _activeAnimation;
    private int _pinnedFrame = -1;
    private double _animationStartSeconds;

    public event EventHandler? FavoritesChanged;
    public event EventHandler? ProfilesChanged;
    public event EventHandler? AnimationsChanged;

    public LightingStudioSettings Settings { get; } = new();
    public IReadOnlyList<string> StarterNames { get; } = ["Sweep", "Pulse", "Ripple", "Waterfall", "Rainbow drift"];

    private string ProfilesFolder => Path.Combine(_rootFolder, "profiles");
    private string AnimationsFolder => Path.Combine(_rootFolder, "animations");
    private string SwatchesPath => Path.Combine(_rootFolder, "swatches.json");
    private string FavoritesPath => Path.Combine(_rootFolder, "favorites.json");

    public LocalLightingEditorHost(string? rootFolderOverride = null)
    {
        _rootFolder = string.IsNullOrWhiteSpace(rootFolderOverride)
            ? ResolveDefaultLightingFolder()
            : rootFolderOverride;
        Array.Fill(_paintedCells, LightingRgb.PredatorTeal);
        Array.Fill(_latestFrame, LightingRgb.PredatorTeal);
        LoadFavoritesFromDisk();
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
        bool isZone = topology != LightingKeyboardTopology.PerKey;
        return isZone ? ZoneCatalog : FullCatalog;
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
        if (cell is < 0 or >= LightingCellGeometry.CellCount)
            return;
        lock (_gate)
            _recentPresses[cell] = Environment.TickCount64;
    }

    private readonly long[] _recentPresses = new long[LightingCellGeometry.CellCount];

    public void SetPaintedCell(int cell, LightingRgb color)
    {
        if (cell is < 0 or >= LightingCellGeometry.CellCount)
            return;
        lock (_gate)
            _paintedCells[cell] = color;
    }

    public void FillPainted(LightingRgb color)
    {
        lock (_gate)
            Array.Fill(_paintedCells, color);
    }

    public void CopyLatestFrame(Span<LightingRgb> destination)
    {
        lock (_gate)
        {
            int count = Math.Min(destination.Length, _latestFrame.Length);
            _latestFrame.AsSpan(0, count).CopyTo(destination);
        }
    }

    public void UpdateLiveFrame(ReadOnlySpan<LightingRgb> frame)
    {
        lock (_gate)
        {
            int count = Math.Min(frame.Length, _latestFrame.Length);
            frame[..count].CopyTo(_latestFrame);
        }
    }

    public object? CreatePreviewState(string effectId) =>
        effectId is "custom" or "animation" ? null : new PreviewState();

    private sealed class PreviewState
    {
        public readonly double[] Heat = new double[LightingCellGeometry.CellCount];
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

        if (effectId is "custom")
        {
            lock (_gate)
                _paintedCells.AsSpan(0, len).CopyTo(cells);
            return;
        }

        if (effectId is "animation")
        {
            RenderActiveAnimationPreview(timeSeconds, cells);
            return;
        }

        double speed = Math.Clamp(settings.Speed, 0.1, 4.0);
        double t = timeSeconds * speed;
        var pState = state as PreviewState;
        if (pState != null)
        {
            foreach (int press in keyPresses)
                if (press is >= 0 and < LightingCellGeometry.CellCount)
                    pState.Heat[press] = 1.0;

            double decay = Math.Clamp(deltaSeconds * speed * 1.4, 0.0, 1.0);
            for (int i = 0; i < LightingCellGeometry.CellCount; i++)
                pState.Heat[i] = Math.Max(0.0, pState.Heat[i] - decay);
        }

        var c1 = settings.Color;
        var c2 = settings.Color2;
        bool auto = settings.AutoColor;

        // Synthesize 120 BPM demo audio when previewing music-reactive effects
        double beat = timeSeconds / 0.5;
        double sinceKick = (beat - Math.Floor(beat)) * 0.5;
        double bass = demoAudio ? Math.Clamp(Math.Exp(-sinceKick / 0.12) * 0.95 + 0.05, 0, 1) : 0.0;
        double melody = 0.5 + 0.5 * Math.Sin(timeSeconds * 1.3);

        string id = effectId.ToLowerInvariant();
        if (id is "mode" or "hw:0" or "static")
        {
            foreach (var k in LightingCellGeometry.Keys)
            {
                if (k.Cell >= len) continue;
                double u = LightingCellGeometry.NormalizedU(k.Cell);
                cells[k.Cell] = auto ? LightingRgb.FromHsv(u * 300.0 + t * 40.0) : c1;
            }
            return;
        }

        if (id is "breathing" or "hw:1")
        {
            double level = 0.5 - 0.5 * Math.Cos(t * 2.0 * Math.PI / 3.0);
            foreach (var k in LightingCellGeometry.Keys)
            {
                if (k.Cell >= len) continue;
                double u = LightingCellGeometry.NormalizedU(k.Cell);
                var baseCol = auto ? LightingRgb.FromHsv(u * 300.0 + t * 60.0) : c1;
                cells[k.Cell] = baseCol.Scale(level);
            }
            return;
        }

        if (id is "neon" or "hw:2")
        {
            var col = LightingRgb.FromHsv(t * 60.0);
            foreach (var k in LightingCellGeometry.Keys)
                if (k.Cell < len) cells[k.Cell] = col;
            return;
        }

        if (id is "rainbow" or "hw:3" or "dyn:rainbowcycle")
        {
            foreach (var k in LightingCellGeometry.Keys)
            {
                if (k.Cell >= len) continue;
                double u = LightingCellGeometry.NormalizedU(k.Cell);
                cells[k.Cell] = LightingRgb.FromHsv(u * 300.0 - t * 120.0);
            }
            return;
        }

        var descriptor = FindDescriptor(effectId);
        if (descriptor?.UsesAudio == true)
        {
            RenderMusicPreview(id, t, timeSeconds, bass, melody, c1, c2, auto, cells);
            return;
        }

        if (descriptor?.UsesKeys == true)
        {
            RenderTypingPreview(id, t, c1, c2, auto, pState, cells);
            return;
        }

        // Procedural fallback keyed cleanly by effect id hash + family character
        RenderProceduralEffect(id, t, c1, c2, auto, cells);
    }

    private void RenderActiveAnimationPreview(double timeSeconds, Span<LightingRgb> cells)
    {
        LightingAnimationData? anim;
        int pinned;
        lock (_gate)
        {
            anim = _activeAnimation;
            pinned = _pinnedFrame;
        }

        if (anim is null || anim.Frames.Count == 0)
        {
            foreach (var k in LightingCellGeometry.Keys)
                if (k.Cell < cells.Length)
                    cells[k.Cell] = LightingRgb.FromHsv(260.0 + LightingCellGeometry.NormalizedU(k.Cell) * 80.0, 0.6, 0.35);
            return;
        }

        if (pinned >= 0 && pinned < anim.Frames.Count)
        {
            var pinnedCells = anim.Frames[pinned].ToCells();
            pinnedCells.AsSpan(0, Math.Min(cells.Length, pinnedCells.Length)).CopyTo(cells);
            return;
        }

        double total = 0;
        foreach (var f in anim.Frames)
            total += Math.Max(0.016, f.Hold + f.Fade);
        if (total <= 0) return;

        double t = (timeSeconds - _animationStartSeconds) % total;
        if (t < 0) t += total;

        double acc = 0;
        for (int i = 0; i < anim.Frames.Count; i++)
        {
            var frame = anim.Frames[i];
            double hold = Math.Max(0.0, frame.Hold);
            double fade = Math.Max(0.0, frame.Fade);
            double dur = Math.Max(0.016, hold + fade);
            if (t <= acc + dur || i == anim.Frames.Count - 1)
            {
                var from = frame.ToCells();
                double into = t - acc;
                if (into <= hold || fade <= 0)
                {
                    from.AsSpan(0, Math.Min(cells.Length, from.Length)).CopyTo(cells);
                }
                else
                {
                    var to = anim.Frames[(i + 1) % anim.Frames.Count].ToCells();
                    double blend = Math.Clamp((into - hold) / fade, 0.0, 1.0);
                    for (int c = 0; c < cells.Length; c++)
                        cells[c] = LightingRgb.Lerp(from[c], to[c], blend);
                }
                return;
            }
            acc += dur;
        }
    }

    private static void RenderMusicPreview(string id, double t, double realTime, double bass, double melody,
        LightingRgb c1, LightingRgb c2, bool auto, Span<LightingRgb> cells)
    {
        bool isPulse = id.Contains("pulse", StringComparison.Ordinal) || id.Contains("beat", StringComparison.Ordinal) || id.Contains("mood", StringComparison.Ordinal);
        foreach (var k in LightingCellGeometry.Keys)
        {
            if (k.Cell >= cells.Length) continue;
            double u = LightingCellGeometry.NormalizedU(k.Cell);
            double v = LightingCellGeometry.NormalizedV(k.Cell);
            var primary = auto ? LightingRgb.FromHsv(u * 300.0 + t * 50.0) : c1;
            var secondary = auto ? LightingRgb.FromHsv(u * 300.0 + t * 50.0 + 180.0) : c2;
            if (isPulse)
            {
                cells[k.Cell] = LightingRgb.Lerp(primary, secondary, bass).Scale(0.15 + 0.85 * bass);
            }
            else
            {
                double band = Math.Clamp(bass * Math.Exp(-u * 2.5) + 0.55 * Math.Exp(-Math.Pow((u - melody) / 0.25, 2)), 0.0, 1.0);
                double rowFromBottom = 1.0 - v;
                double lit = Math.Clamp((band * 1.15 - rowFromBottom) * 4.0, 0.0, 1.0);
                cells[k.Cell] = LightingRgb.Lerp(primary, secondary, rowFromBottom).Scale(lit);
            }
        }
    }

    private static void RenderTypingPreview(string id, double t, LightingRgb c1, LightingRgb c2, bool auto,
        PreviewState? state, Span<LightingRgb> cells)
    {
        bool keepBase = id.Contains("reactive", StringComparison.Ordinal) || id.Contains("heat", StringComparison.Ordinal)
                        || id.Contains("paint", StringComparison.Ordinal);
        foreach (var k in LightingCellGeometry.Keys)
        {
            if (k.Cell >= cells.Length) continue;
            double u = LightingCellGeometry.NormalizedU(k.Cell);
            var baseColor = keepBase ? (auto ? LightingRgb.FromHsv(u * 300.0 + t * 30.0) : c1) : LightingRgb.Black;
            double heat = state?.Heat[k.Cell] ?? 0.0;
            if (heat <= 0.01 && state != null)
            {
                // Subtle spatial ripple from pressed keys
                double maxNearby = 0.0;
                foreach (var src in LightingCellGeometry.Keys)
                {
                    double sh = state.Heat[src.Cell];
                    if (sh <= 0.05) continue;
                    double dx = (k.CenterX - src.CenterX) / LightingCellGeometry.Pitch;
                    double dy = (k.CenterY - src.CenterY) / LightingCellGeometry.Pitch;
                    double d = Math.Sqrt(dx * dx + dy * dy);
                    double ring = Math.Max(0.0, 1.0 - Math.Abs(d - (1.0 - sh) * 6.0) / 1.4) * sh;
                    if (ring > maxNearby) maxNearby = ring;
                }
                heat = maxNearby;
            }
            var accent = auto ? LightingRgb.FromHsv(u * 360.0 + t * 120.0) : c2;
            cells[k.Cell] = LightingRgb.Lerp(baseColor, accent, Math.Clamp(heat, 0.0, 1.0));
        }
    }

    private static void RenderProceduralEffect(string id, double t, LightingRgb c1, LightingRgb c2, bool auto, Span<LightingRgb> cells)
    {
        int seed = Math.Abs(StringComparer.Ordinal.GetHashCode(id));
        double phaseShift = (seed % 360) * Math.PI / 180.0;
        bool isFire = id.Contains("fire", StringComparison.Ordinal) || id.Contains("lava", StringComparison.Ordinal) || id.Contains("ember", StringComparison.Ordinal) || id.Contains("volcano", StringComparison.Ordinal) || id.Contains("solar", StringComparison.Ordinal);
        bool isNatureCool = id.Contains("ocean", StringComparison.Ordinal) || id.Contains("aurora", StringComparison.Ordinal) || id.Contains("tide", StringComparison.Ordinal) || id.Contains("rain", StringComparison.Ordinal) || id.Contains("frost", StringComparison.Ordinal) || id.Contains("snow", StringComparison.Ordinal);
        bool isMatrix = id.Contains("matrix", StringComparison.Ordinal) || id.Contains("bio", StringComparison.Ordinal) || id.Contains("data", StringComparison.Ordinal);

        foreach (var k in LightingCellGeometry.Keys)
        {
            if (k.Cell >= cells.Length) continue;
            double u = LightingCellGeometry.NormalizedU(k.Cell);
            double v = LightingCellGeometry.NormalizedV(k.Cell);

            if (isFire)
            {
                double flicker = 0.55 + 0.45 * Math.Sin(u * 9.0 + t * 4.5 + v * 5.0 + phaseShift);
                double heat = Math.Clamp((1.15 - v) * flicker, 0.0, 1.0);
                cells[k.Cell] = LightingRgb.Lerp(new LightingRgb(180, 20, 0), new LightingRgb(255, 190, 25), heat).Scale(0.3 + 0.7 * heat);
            }
            else if (isMatrix)
            {
                double drop = (v + t * 0.7 + ((u * 13.0) % 1.0)) % 1.0;
                double tail = Math.Clamp(1.0 - drop * 2.2, 0.0, 1.0);
                cells[k.Cell] = new LightingRgb(0, 255, 95).Scale(tail);
            }
            else if (isNatureCool)
            {
                double wave = 0.5 + 0.5 * Math.Sin(u * 5.5 - t * 2.2 + v * 3.0 + phaseShift);
                var a = auto ? LightingRgb.FromHsv(175.0 + wave * 60.0) : c1;
                var b = auto ? LightingRgb.FromHsv(220.0 + wave * 80.0) : c2;
                cells[k.Cell] = LightingRgb.Lerp(a, b, wave);
            }
            else
            {
                double wave = 0.5 + 0.5 * Math.Sin((u * 4.5 + v * 2.5) * Math.PI - t * 2.6 + phaseShift);
                var primary = auto ? LightingRgb.FromHsv(u * 260.0 + t * 70.0) : c1;
                var secondary = auto ? LightingRgb.FromHsv(u * 260.0 + t * 70.0 + 160.0) : c2;
                cells[k.Cell] = LightingRgb.Lerp(primary, secondary, wave);
            }
        }
    }

    private LightingEffectDescriptor? FindDescriptor(string effectId) =>
        FullCatalog.FirstOrDefault(e => string.Equals(e.Id, effectId, StringComparison.OrdinalIgnoreCase))
        ?? ZoneCatalog.FirstOrDefault(e => string.Equals(e.Id, effectId, StringComparison.OrdinalIgnoreCase));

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
            File.WriteAllText(FavoritesPath, JsonSerializer.Serialize(_favorites.Order(StringComparer.OrdinalIgnoreCase).ToList(), JsonOptions));
        }
        catch { }
    }

    // ---- Swatches ----

    public IReadOnlyList<LightingRgb> LoadCustomSwatches()
    {
        try
        {
            if (!File.Exists(SwatchesPath)) return [];
            var raw = JsonSerializer.Deserialize<List<string>>(File.ReadAllText(SwatchesPath)) ?? [];
            return raw.Select(s => LightingRgb.TryParse(s, out var c) ? (LightingRgb?)c : null)
                .OfType<LightingRgb>().ToList();
        }
        catch { return []; }
    }

    public void SaveCustomSwatches(IEnumerable<LightingRgb> swatches)
    {
        try
        {
            Directory.CreateDirectory(_rootFolder);
            File.WriteAllText(SwatchesPath, JsonSerializer.Serialize(swatches.Select(c => c.ToBareHex()).ToList(), JsonOptions));
        }
        catch { }
    }

    // ---- Profiles ----

    public IReadOnlyList<string> ListProfiles()
    {
        if (!Directory.Exists(ProfilesFolder)) return [];
        return Directory.EnumerateFiles(ProfilesFolder, "*.json")
            .Select(p => ReadJson<LightingProfileData>(p)?.Name)
            .OfType<string>()
            .Where(n => !string.IsNullOrWhiteSpace(n))
            .Order(StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    public LightingProfileData? LoadProfile(string name) =>
        string.IsNullOrWhiteSpace(name) ? null : ReadJson<LightingProfileData>(SafeJsonPath(ProfilesFolder, name));

    public void SaveProfile(LightingProfileData profile)
    {
        if (string.IsNullOrWhiteSpace(profile.Name))
            throw new ArgumentException("Profile name cannot be empty.", nameof(profile));
        WriteJson(SafeJsonPath(ProfilesFolder, profile.Name), profile);
        ProfilesChanged?.Invoke(this, EventArgs.Empty);
    }

    public void DeleteProfile(string name)
    {
        if (string.IsNullOrWhiteSpace(name)) return;
        string path = SafeJsonPath(ProfilesFolder, name);
        if (File.Exists(path))
        {
            File.Delete(path);
            ProfilesChanged?.Invoke(this, EventArgs.Empty);
        }
    }

    // ---- Animations ----

    public IReadOnlyList<string> ListAnimations()
    {
        if (!Directory.Exists(AnimationsFolder)) return [];
        return Directory.EnumerateFiles(AnimationsFolder, "*.json")
            .Select(p => ReadJson<LightingAnimationData>(p)?.Name)
            .OfType<string>()
            .Where(n => !string.IsNullOrWhiteSpace(n))
            .Order(StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    public LightingAnimationData? LoadAnimation(string name) =>
        string.IsNullOrWhiteSpace(name) ? null : ReadJson<LightingAnimationData>(SafeJsonPath(AnimationsFolder, name));

    public bool AnimationExists(string name) =>
        !string.IsNullOrWhiteSpace(name) && File.Exists(SafeJsonPath(AnimationsFolder, name));

    public void SaveAnimation(LightingAnimationData animation)
    {
        if (string.IsNullOrWhiteSpace(animation.Name))
            throw new ArgumentException("Animation name cannot be empty.", nameof(animation));
        WriteJson(SafeJsonPath(AnimationsFolder, animation.Name), animation);
        AnimationsChanged?.Invoke(this, EventArgs.Empty);
    }

    public void DeleteAnimation(string name)
    {
        if (string.IsNullOrWhiteSpace(name)) return;
        string path = SafeJsonPath(AnimationsFolder, name);
        if (File.Exists(path))
        {
            File.Delete(path);
            AnimationsChanged?.Invoke(this, EventArgs.Empty);
        }
    }

    public string UniqueAnimationName(string stem)
    {
        stem = string.IsNullOrWhiteSpace(stem) ? "Animation" : stem.Trim();
        if (!AnimationExists(stem)) return stem;
        for (int i = 2; ; i++)
        {
            string candidate = $"{stem} {i}";
            if (!AnimationExists(candidate)) return candidate;
        }
    }

    public LightingAnimationData ImportAnimation(string filePath)
    {
        var info = new FileInfo(filePath);
        if (!info.Exists)
            throw new InvalidDataException(LocalizationService.Get("Lighting_Error_FileNotFound"));
        if (info.Length > MaxImportBytes)
            throw new InvalidDataException(LocalizationService.Get("Lighting_Error_FileTooLarge"));

        LightingAnimationData? parsed;
        try { parsed = JsonSerializer.Deserialize<LightingAnimationData>(File.ReadAllText(filePath), JsonOptions); }
        catch (Exception e) when (e is JsonException or NotSupportedException) { parsed = null; }

        if (parsed?.Frames is not { Count: > 0 } || parsed.Frames.All(f => f is null))
            throw new InvalidDataException(LocalizationService.Get("Lighting_Error_InvalidAnimation"));

        string name = CleanName(parsed.Name);
        if (name.Length == 0) name = CleanName(Path.GetFileNameWithoutExtension(filePath));
        if (name.Length == 0) name = "Animation";

        var cleaned = parsed.Cleaned() with { Name = UniqueAnimationName(name) };
        SaveAnimation(cleaned);
        return cleaned;
    }

    public void ExportAnimation(LightingAnimationData animation, string filePath)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(filePath) ?? _rootFolder);
        File.WriteAllText(filePath, JsonSerializer.Serialize(animation.Cleaned(), JsonOptions));
    }

    public void ActivateAnimation(LightingAnimationData? animation, int pinnedFrame = -1, bool fromStart = false)
    {
        lock (_gate)
        {
            _activeAnimation = animation?.Cleaned();
            _pinnedFrame = pinnedFrame;
            if (fromStart)
                _animationStartSeconds = Environment.TickCount64 / 1000.0;
        }
    }

    public LightingAnimationData? CreateStarterAnimation(string starterKey, LightingRgb brushColor)
    {
        double maxU = 21.0;
        double maxV = 5.0;
        var frames = new List<LightingAnimationFrameData>();

        LightingAnimationFrameData Paint(Func<int, LightingRgb> colorOf, double hold, double fade)
        {
            var cells = new LightingRgb[LightingCellGeometry.CellCount];
            foreach (var k in LightingCellGeometry.Keys)
                cells[k.Cell] = colorOf(k.Cell);
            return LightingAnimationFrameData.FromCells(cells, hold, fade);
        }

        switch (starterKey)
        {
            case "Sweep":
                for (double at = -1; at <= maxU + 1; at += 1.25)
                    frames.Add(Paint(cell => brushColor.Scale(Math.Max(0.0, 1.0 - Math.Abs(LightingCellGeometry.NormalizedU(cell) * maxU - at) / 1.8)), 0.03, 0.05));
                break;
            case "Pulse":
                frames.Add(Paint(_ => brushColor, 0.15, 1.2));
                frames.Add(Paint(_ => brushColor.Scale(0.12), 0.15, 1.2));
                break;
            case "Ripple":
                for (double r = 0; r <= 12.0; r += 1.0)
                {
                    double radius = r;
                    double strength = 1.0 - 0.55 * (r / 12.0);
                    frames.Add(Paint(cell =>
                    {
                        double dx = LightingCellGeometry.NormalizedU(cell) * maxU - maxU / 2.0;
                        double dy = LightingCellGeometry.NormalizedV(cell) * maxV - maxV / 2.0;
                        double d = Math.Sqrt(dx * dx + dy * dy);
                        double glow = Math.Max(0.0, 1.0 - Math.Abs(d - radius) / 1.6);
                        return brushColor.Scale(strength * glow);
                    }, 0.03, 0.06));
                }
                frames.Add(Paint(_ => LightingRgb.Black, 0.5, 0.0));
                break;
            case "Waterfall":
                for (double at = -0.5; at <= maxV + 0.5; at += 0.5)
                    frames.Add(Paint(cell => brushColor.Scale(Math.Max(0.0, 1.0 - Math.Abs(LightingCellGeometry.NormalizedV(cell) * maxV - at) / 1.2)), 0.04, 0.06));
                break;
            case "Rainbow drift":
                for (int i = 0; i < 12; i++)
                {
                    double shift = i * 360.0 / 12.0;
                    frames.Add(Paint(cell => LightingRgb.FromHsv(LightingCellGeometry.NormalizedU(cell) * 360.0 - shift), 0.0, 0.25));
                }
                break;
            default:
                return null;
        }

        return new LightingAnimationData { Name = starterKey, Frames = frames };
    }

    private static string CleanName(string? name)
    {
        var clean = new string((name ?? "").Where(ch => !char.IsControl(ch)).ToArray()).Trim();
        return clean.Length > MaxNameLength ? clean[..MaxNameLength].Trim() : clean;
    }

    private static string SafeJsonPath(string folder, string name)
    {
        var invalid = Path.GetInvalidFileNameChars();
        string safe = new(name.Trim().Select(ch => invalid.Contains(ch) ? '_' : ch).ToArray());
        return Path.Combine(folder, safe + ".json");
    }

    private static T? ReadJson<T>(string path) where T : class
    {
        try { return File.Exists(path) ? JsonSerializer.Deserialize<T>(File.ReadAllText(path), JsonOptions) : null; }
        catch { return null; }
    }

    private static void WriteJson<T>(string path, T data)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        string tmp = path + ".tmp";
        File.WriteAllText(tmp, JsonSerializer.Serialize(data, JsonOptions));
        File.Move(tmp, path, overwrite: true);
    }

    // ---- Catalogs ----

    private static LightingEffectDescriptor Fx(string id, string name, string cat, bool audio = false, bool keys = false,
        bool overlay = false, bool color1 = true, bool color2 = true, bool hw = false, string? hwTag = null, bool dir = false, bool speed = true) =>
        new(id, name, cat, null, audio, keys, overlay, color1, color2, hw, hwTag, dir, speed);

    public static IReadOnlyList<LightingEffectDescriptor> FullCatalog { get; } =
    [
        // Basic
        Fx("static", "Static", LightingCategoryIds.Basic, color2: false, speed: false),
        Fx("custom", "Paint Keys", LightingCategoryIds.Basic, color2: false, speed: false),
        Fx("animation", "Custom Animation", LightingCategoryIds.Basic, color1: false, color2: false),
        Fx("gradient", "Gradient", LightingCategoryIds.Basic, speed: false),
        Fx("breathing", "Breathing", LightingCategoryIds.Basic, color2: false),

        // Animated
        Fx("rainbow", "Rainbow Wave", LightingCategoryIds.Animated, color1: false, color2: false),
        Fx("wave", "Color Wave", LightingCategoryIds.Animated),
        Fx("neon", "Neon", LightingCategoryIds.Animated, color1: false, color2: false),
        Fx("snake", "Snake", LightingCategoryIds.Animated),
        Fx("radar", "Radar Sweep", LightingCategoryIds.Animated),
        Fx("spotlight", "Spotlight", LightingCategoryIds.Animated),
        Fx("heartbeat", "Heartbeat", LightingCategoryIds.Animated),
        Fx("aurora", "Aurora", LightingCategoryIds.Animated),

        // Ambient
        Fx("amb-candle", "Candlelight", LightingCategoryIds.Ambient, color1: false, color2: false),
        Fx("amb-tide", "Tide", LightingCategoryIds.Ambient),
        Fx("amb-clouds", "Drifting Clouds", LightingCategoryIds.Ambient),
        Fx("amb-sunset", "Sunset", LightingCategoryIds.Ambient, color1: false, color2: false),
        Fx("amb-fireflies", "Fireflies", LightingCategoryIds.Ambient),
        Fx("amb-breathwave", "Breathing Wave", LightingCategoryIds.Ambient),
        Fx("amb-deepsea", "Deep Sea", LightingCategoryIds.Ambient),
        Fx("amb-zen", "Zen Garden", LightingCategoryIds.Ambient),
        Fx("amb-moonlight", "Moonlight", LightingCategoryIds.Ambient),
        Fx("amb-lavablobs", "Lava Blobs", LightingCategoryIds.Ambient),

        // Patterns
        Fx("pat-plasma", "Plasma", LightingCategoryIds.Patterns, color1: false, color2: false),
        Fx("pat-kaleidoscope", "Kaleidoscope", LightingCategoryIds.Patterns, color1: false, color2: false),
        Fx("pat-spiral", "Spiral", LightingCategoryIds.Patterns),
        Fx("pat-tunnel", "Tunnel", LightingCategoryIds.Patterns),
        Fx("pat-checker", "Checkerboard", LightingCategoryIds.Patterns),
        Fx("pat-stripes", "Stripes", LightingCategoryIds.Patterns),
        Fx("pat-moire", "Moiré", LightingCategoryIds.Patterns),
        Fx("pat-cells", "Living Cells", LightingCategoryIds.Patterns),
        Fx("pat-chevrons", "Chevrons", LightingCategoryIds.Patterns),
        Fx("pat-diamonds", "Diamonds", LightingCategoryIds.Patterns),
        Fx("pat-interference", "Interference", LightingCategoryIds.Patterns),
        Fx("pat-dissolve", "Dissolve", LightingCategoryIds.Patterns),
        Fx("pat-turngrad", "Turning Gradient", LightingCategoryIds.Patterns),
        Fx("pat-ribbons", "Ribbons", LightingCategoryIds.Patterns),

        // Nature
        Fx("ripples", "Ripples", LightingCategoryIds.Nature),
        Fx("rain", "Rain", LightingCategoryIds.Nature),
        Fx("matrix", "Matrix", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("snow", "Snow", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("stars", "Twinkling Stars", LightingCategoryIds.Nature),
        Fx("lightning", "Lightning", LightingCategoryIds.Nature),
        Fx("fire", "Fire", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("fireball", "Fireball", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("nat-ocean", "Ocean Waves", LightingCategoryIds.Nature),
        Fx("nat-sunrise", "Sunrise", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("nat-forest", "Forest Canopy", LightingCategoryIds.Nature),
        Fx("nat-waterfall", "Waterfall", LightingCategoryIds.Nature),
        Fx("nat-lava", "Lava Flow", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("nat-storm", "Rainstorm", LightingCategoryIds.Nature),
        Fx("nat-leaves", "Falling Leaves", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("nat-bubbles", "Bubbles", LightingCategoryIds.Nature),
        Fx("nat-coral", "Coral Reef", LightingCategoryIds.Nature),
        Fx("nat-volcano", "Volcano", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("nat-frost", "Frost", LightingCategoryIds.Nature),
        Fx("nat-meadow", "Meadow", LightingCategoryIds.Nature),

        // Space
        Fx("spc-warp", "Warp Speed", LightingCategoryIds.Space),
        Fx("spc-galaxy", "Galaxy", LightingCategoryIds.Space),
        Fx("spc-nebula", "Nebula", LightingCategoryIds.Space),
        Fx("spc-meteors", "Shooting Stars", LightingCategoryIds.Space),
        Fx("spc-orbits", "Orbits", LightingCategoryIds.Space),
        Fx("spc-blackhole", "Black Hole", LightingCategoryIds.Space),
        Fx("spc-pulsar", "Pulsar", LightingCategoryIds.Space),
        Fx("spc-eclipse", "Eclipse", LightingCategoryIds.Space),
        Fx("spc-constellations", "Constellations", LightingCategoryIds.Space),
        Fx("spc-solar", "Solar Surface", LightingCategoryIds.Space, color1: false, color2: false),

        // Retro
        Fx("ret-life", "Game of Life", LightingCategoryIds.Retro),
        Fx("ret-blocks", "Falling Blocks", LightingCategoryIds.Retro, color1: false, color2: false),
        Fx("ret-ball", "Bouncing Ball", LightingCategoryIds.Retro),
        Fx("ret-paddle", "Paddle Rally", LightingCategoryIds.Retro),
        Fx("ret-snake", "Snake Hunt", LightingCategoryIds.Retro),
        Fx("ret-sort", "Sorting", LightingCategoryIds.Retro, color1: false, color2: false),
        Fx("ret-loading", "Loading Bar", LightingCategoryIds.Retro),
        Fx("ret-8bit", "8-Bit Rainbow", LightingCategoryIds.Retro, color1: false, color2: false),

        // Sci-fi
        Fx("sci-circuit", "Circuit Board", LightingCategoryIds.SciFi),
        Fx("sci-scan", "Scan Beam", LightingCategoryIds.SciFi),
        Fx("sci-hologram", "Hologram", LightingCategoryIds.SciFi),
        Fx("sci-data", "Data Stream", LightingCategoryIds.SciFi),
        Fx("sci-hud", "HUD Rings", LightingCategoryIds.SciFi),
        Fx("sci-glitch", "Glitch", LightingCategoryIds.SciFi),
        Fx("sci-reactor", "Reactor Core", LightingCategoryIds.SciFi),
        Fx("sci-dna", "DNA Helix", LightingCategoryIds.SciFi),
        Fx("sci-terminal", "Terminal", LightingCategoryIds.SciFi),
        Fx("sci-charging", "Charging", LightingCategoryIds.SciFi),

        // Celebrations
        Fx("cel-fireworks", "Fireworks", LightingCategoryIds.Celebrations, color1: false, color2: false),
        Fx("cel-festive", "Festive Lights", LightingCategoryIds.Celebrations, color1: false, color2: false),
        Fx("cel-diyas", "Diyas", LightingCategoryIds.Celebrations, color1: false, color2: false),
        Fx("cel-holi", "Color Festival", LightingCategoryIds.Celebrations, color1: false, color2: false),
        Fx("cel-candycane", "Candy Cane", LightingCategoryIds.Celebrations, color1: false, color2: false),
        Fx("cel-hearts", "Hearts", LightingCategoryIds.Celebrations),

        // Handy
        Fx("hnd-clock", "Clock", LightingCategoryIds.Handy),
        Fx("hnd-gaming", "Gaming Keys", LightingCategoryIds.Handy),
        Fx("hnd-typingguide", "Typing Guide", LightingCategoryIds.Handy),
        Fx("hnd-focus", "Focus Timer", LightingCategoryIds.Handy),
        Fx("hnd-shortcuts", "Shortcut Keys", LightingCategoryIds.Handy),
        Fx("hnd-nightlight", "Night Light", LightingCategoryIds.Handy, color1: false, color2: false, speed: false),

        // Music
        Fx("spectrum", "Music Spectrum", LightingCategoryIds.Music, audio: true),
        Fx("pulse", "Bass Pulse", LightingCategoryIds.Music, audio: true),
        Fx("mus-vu", "VU Meter", LightingCategoryIds.Music, audio: true),
        Fx("mus-mirror", "Mirrored Spectrum", LightingCategoryIds.Music, audio: true),
        Fx("mus-spectrogram", "Spectrogram", LightingCategoryIds.Music, audio: true),
        Fx("mus-rings", "Beat Rings", LightingCategoryIds.Music, audio: true),
        Fx("mus-fire", "Music Fire", LightingCategoryIds.Music, audio: true, color1: false, color2: false),
        Fx("mus-basswave", "Bass Wave", LightingCategoryIds.Music, audio: true),
        Fx("mus-treble", "Treble Sparkle", LightingCategoryIds.Music, audio: true),
        Fx("mus-disco", "Disco Floor", LightingCategoryIds.Music, audio: true, color1: false, color2: false),
        Fx("mus-aurora", "Music Aurora", LightingCategoryIds.Music, audio: true),
        Fx("mus-mood", "Mood Color", LightingCategoryIds.Music, audio: true, color1: false, color2: false),
        Fx("mus-roweq", "Row Equalizer", LightingCategoryIds.Music, audio: true),
        Fx("mus-circular", "Circular Spectrum", LightingCategoryIds.Music, audio: true),

        // Typing
        Fx("reactive", "Reactive Keys", LightingCategoryIds.Typing, keys: true),
        Fx("ripple", "Typing Ripple", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typing-lightning", "Typing Lightning", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typing-fireball", "Typing Fireball", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("comet", "Comet", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("burst", "Burst", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("splash", "Splash", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("crosshair", "Crosshair", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typing-heatmap", "Heatmap", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("confetti", "Confetti", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false, color2: false),
        Fx("sparkle", "Sparkle", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typ-rainbow", "Rainbow Keys", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false, color2: false),
        Fx("typ-trail", "Light Trail", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typ-colbeam", "Column Beam", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typ-rowsweep", "Row Sweep", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typ-fireworks", "Key Fireworks", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typ-frost", "Frost Keys", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typ-paint", "Paint as You Type", LightingCategoryIds.Typing, keys: true),
        Fx("typ-bloom", "Bloom", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typ-arc", "Electric Arc", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typ-drop", "Dropping Keys", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("typ-shadow", "Shadow Keys", LightingCategoryIds.Typing, keys: true),
        Fx("typ-chain", "Chain Reaction", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),

        // Built into the keyboard
        Fx("kb-static", "Static (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:0", speed: false),
        Fx("kb-breathing", "Breathing (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:1"),
        Fx("kb-neon", "Neon Wave (Hardware)", LightingCategoryIds.Keyboard, color1: false, color2: false, hw: true, hwTag: "HW:2"),
        Fx("kb-wave", "Color Wave (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:3", dir: true),
        Fx("kb-ripple", "Ripple (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:4", dir: true),
        Fx("kb-zoom", "Zoom (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:5"),
        Fx("kb-snake", "Snake (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:6"),
        Fx("kb-disco", "Disco (Hardware)", LightingCategoryIds.Keyboard, color1: false, color2: false, hw: true, hwTag: "HW:7"),
    ];

    public static IReadOnlyList<LightingEffectDescriptor> ZoneCatalog { get; } =
    [
        Fx("static", "Static", LightingCategoryIds.Basic, color2: false, speed: false),
        Fx("custom", "Paint Zones", LightingCategoryIds.Basic, color2: false, speed: false),
        Fx("animation", "Custom Animation", LightingCategoryIds.Basic, color1: false, color2: false),

        Fx("z-drift", "Color Drift", LightingCategoryIds.Animated, color1: false, color2: false),
        Fx("z-sweep", "Two-Tone Sweep", LightingCategoryIds.Animated),
        Fx("z-scanner", "Scanner", LightingCategoryIds.Animated, color2: false),
        Fx("z-fill", "Fill", LightingCategoryIds.Animated),
        Fx("z-lava", "Lava Lamp", LightingCategoryIds.Animated),
        Fx("z-party", "Party", LightingCategoryIds.Animated, color1: false, color2: false),
        Fx("z-siren", "Siren", LightingCategoryIds.Animated, color1: false, color2: false),
        Fx("z-breathwave", "Breathing Wave", LightingCategoryIds.Animated),
        Fx("z-chase", "Color Chase", LightingCategoryIds.Animated),
        Fx("z-pastel", "Pastel Dream", LightingCategoryIds.Animated, color1: false, color2: false),
        Fx("z-comet", "Comet", LightingCategoryIds.Animated),

        Fx("z-ocean", "Ocean", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("z-embers", "Embers", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("z-daynight", "Day and Night", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("z-northern", "Northern Lights", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("z-forest", "Forest Light", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("z-starry", "Starry Night", LightingCategoryIds.Nature, color1: false, color2: false),
        Fx("z-candle", "Candlelight", LightingCategoryIds.Nature, color1: false, color2: false),

        Fx("z-music", "Music Zones", LightingCategoryIds.Music, audio: true, color1: false, color2: false),
        Fx("z-beatcolor", "Beat Color", LightingCategoryIds.Music, audio: true, color1: false, color2: false),
        Fx("z-level", "Level Meter", LightingCategoryIds.Music, audio: true),
        Fx("z-musicflow", "Music Flow", LightingCategoryIds.Music, audio: true, color1: false, color2: false),

        Fx("z-flash", "Zone Flash", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("z-typingripple", "Typing Ripple", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("z-heat", "Zone Heat", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false),
        Fx("z-typingspeed", "Typing Speed", LightingCategoryIds.Typing, keys: true),
        Fx("z-typingrainbow", "Typing Rainbow", LightingCategoryIds.Typing, keys: true, overlay: true, color1: false, color2: false),

        Fx("kb-static", "Static (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:0", speed: false),
        Fx("kb-breathing", "Breathing (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:1"),
        Fx("kb-neon", "Neon Wave (Hardware)", LightingCategoryIds.Keyboard, color1: false, color2: false, hw: true, hwTag: "HW:2"),
        Fx("kb-wave", "Color Wave (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:3", dir: true),
        Fx("kb-ripple", "Ripple (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:4", dir: true),
        Fx("kb-zoom", "Zoom (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:5"),
        Fx("kb-snake", "Snake (Hardware)", LightingCategoryIds.Keyboard, color2: false, hw: true, hwTag: "HW:6"),
        Fx("kb-disco", "Disco (Hardware)", LightingCategoryIds.Keyboard, color1: false, color2: false, hw: true, hwTag: "HW:7"),
    ];
}
