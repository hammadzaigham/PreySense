using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.Linq;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Core.Configuration;
using PreySense.Frontend.Controls.Lighting;
using PreySense.Frontend.Services;
using PreySense.Rgb;

namespace PreySense.Frontend.ViewModels;

/// <summary>
/// Unified Lighting Studio view model bridging MainViewModel hardware state,
/// ILightingEditorHost (PreySense.Lighting or LocalLightingEditorHost), and WPF Lighting controls.
/// </summary>
public sealed class LightingEditorViewModel : ObservableObject
{
    private readonly MainViewModel _main;
    private ILightingEditorHost _host;
    private string _quickSearch = string.Empty;
    private string _selectedCategory = "__ALL__";
    private LightingEffectDescriptor? _selectedEffect;
    private LightingEffectDescriptor? _selectedOverlay;
    private bool _isDemoAudioEnabled;
    private bool _isPaintMode;
    private bool _isEyedropperActive;
    private bool _isSyncing;

    public LightingEditorViewModel(MainViewModel main, ILightingEditorHost? host = null)
    {
        _main = main ?? throw new ArgumentNullException(nameof(main));
        _host = host ?? new LocalLightingEditorHost();
        _host.FavoritesChanged += OnHostFavoritesChanged;
        RefreshCatalog();
    }

    public ILightingEditorHost Host => _host;

    public void AttachHost(ILightingEditorHost host)
    {
        ArgumentNullException.ThrowIfNull(host);
        if (ReferenceEquals(_host, host)) return;
        _host.FavoritesChanged -= OnHostFavoritesChanged;
        _host = host;
        _host.FavoritesChanged += OnHostFavoritesChanged;
        RefreshCatalog();
        SyncFromMainViewModel();
        OnPropertyChanged(nameof(Host));
    }

    public ObservableCollection<LightingEffectDescriptor> QuickEffects { get; } = [];
    public ObservableCollection<LightingEffectDescriptor> FavoriteEffects { get; } = [];
    public ObservableCollection<LightingEffectDescriptor> OverlayEffects { get; } = [];

    public LightingKeyboardTopology Topology =>
        _main.IsPerKeyKeyboard ? LightingKeyboardTopology.PerKey
        : _main.KeyboardZoneCount == 3 ? LightingKeyboardTopology.ThreeZone
        : LightingKeyboardTopology.FourZone;

    public int ZoneCountForPreview => Topology switch
    {
        LightingKeyboardTopology.ThreeZone => 3,
        LightingKeyboardTopology.FourZone => 4,
        _ => 0
    };

    public bool IsZoneKeyboard => Topology != LightingKeyboardTopology.PerKey;

    public string TopologyBadgeText => Topology switch
    {
        LightingKeyboardTopology.PerKey => LocalizationService.Get("Per_Key_Keyboard"),
        LightingKeyboardTopology.ThreeZone => LocalizationService.Get("Lighting_Three_Zone_Badge"),
        _ => LocalizationService.Get("Lighting_Four_Zone_Badge")
    };

    public string QuickSearch
    {
        get => _quickSearch;
        set
        {
            if (SetProperty(ref _quickSearch, value ?? string.Empty))
                ApplyQuickFilter();
        }
    }

    public string SelectedCategory
    {
        get => _selectedCategory;
        set
        {
            if (SetProperty(ref _selectedCategory, string.IsNullOrWhiteSpace(value) ? "__ALL__" : value))
                ApplyQuickFilter();
        }
    }

    public LightingEffectDescriptor? SelectedEffect
    {
        get => _selectedEffect;
        set
        {
            if (!SetProperty(ref _selectedEffect, value)) return;
            OnPropertyChanged(nameof(IsAudioReactive));
            OnPropertyChanged(nameof(ShowOverlaySelector));
            OnPropertyChanged(nameof(ShowColorControls));
            OnPropertyChanged(nameof(ShowColor2Slot));
            OnPropertyChanged(nameof(ShowAutoColor));
            OnPropertyChanged(nameof(ShowSpeedControl));
            OnPropertyChanged(nameof(ActiveEffectTitle));
            if (!_isSyncing && value != null)
                ApplySelectedEffectToMain(value);
        }
    }

    public LightingEffectDescriptor? SelectedOverlay
    {
        get => _selectedOverlay;
        set
        {
            if (!SetProperty(ref _selectedOverlay, value)) return;
            string? id = value is { Id: "__NONE__" } ? null : value?.Id;
            _host.SetOverlayEffect(id);
            OnPropertyChanged(nameof(ShowColor2Slot));
        }
    }

    public bool IsDemoAudioEnabled
    {
        get => _isDemoAudioEnabled;
        set
        {
            if (!SetProperty(ref _isDemoAudioEnabled, value)) return;
            _host.SetDemoAudio(value);
        }
    }

    public bool IsPaintMode
    {
        get => _isPaintMode;
        set => SetProperty(ref _isPaintMode, value);
    }

    public bool IsEyedropperActive
    {
        get => _isEyedropperActive;
        set => SetProperty(ref _isEyedropperActive, value);
    }

    public bool IsAudioReactive => SelectedEffect?.UsesAudio == true;

    public bool ShowOverlaySelector =>
        SelectedEffect != null
        && !SelectedEffect.IsHardwareEffect
        && !IsFollowModeTag(_main.LightingEffectTag)
        && !string.Equals(_main.LightingEffectTag, "HW:0", StringComparison.OrdinalIgnoreCase);

    public bool ShowColorControls
    {
        get
        {
            if (IsFollowModeTag(_main.LightingEffectTag))
                return false;
            if (_main.IsPerKeyKeyboard && _main.IsModeKeyFollowMode)
                return false;
            if (_main.IsPerKeyKeyboard && _main.SelectedLightingDeviceMode is { } mode)
                return mode.SupportsColorFields || mode.Value == -1;
            if (SelectedEffect != null)
                return SelectedEffect.UsesColor || SelectedEffect.UsesColor2;
            return true;
        }
    }

    public bool ShowColor2Slot =>
        ShowColorControls
        && ((SelectedEffect?.UsesColor2 == true && !SelectedEffect.IsHardwareEffect)
            || (_selectedOverlay != null && _selectedOverlay.Id != "__NONE__"));

    public bool ShowAutoColor =>
        SelectedEffect != null
        && !SelectedEffect.IsHardwareEffect
        && SelectedEffect.Id is not ("static" or "custom" or "animation");

    public bool ShowSpeedControl =>
        !IsFollowModeTag(_main.LightingEffectTag)
        && (SelectedEffect?.SupportsSpeed ?? true)
        && !string.Equals(_main.LightingEffectTag, "HW:0", StringComparison.OrdinalIgnoreCase);

    public string ActiveEffectTitle
    {
        get
        {
            if (_main.IsPerKeyKeyboard)
            {
                if (_main.IsModeKeyFollowMode) return LocalizationService.Get("Mode");
                if (_main.IsDirectLightingDeviceMode)
                    return SelectedEffect?.DefaultName ?? LocalizationService.Get("Static");
                return _main.SelectedLightingDeviceMode?.Name ?? LocalizationService.Get("Static");
            }
            if (IsFollowModeTag(_main.LightingEffectTag))
                return LocalizationService.Get("Mode");
            return SelectedEffect?.DefaultName ?? _main.ActiveEffectName;
        }
    }

    public void RefreshCatalog()
    {
        OnPropertyChanged(nameof(Topology));
        OnPropertyChanged(nameof(ZoneCountForPreview));
        OnPropertyChanged(nameof(IsZoneKeyboard));
        OnPropertyChanged(nameof(TopologyBadgeText));

        ApplyQuickFilter();
        RefreshFavorites();
        RefreshOverlays();
    }

    public void SyncFromMainViewModel()
    {
        _isSyncing = true;
        try
        {
            RefreshCatalog();

            var c1 = LightingRgb.ParseOrDefault(_main.IsPerKeyKeyboard ? _main.DeviceLightingColorHex : _main.SelectedHexColor, LightingRgb.PredatorTeal);
            _host.Settings.Color = c1;
            _host.Settings.Brightness = _main.IsPerKeyKeyboard ? _main.DeviceLightingBrightness : _main.RgbBrightness;
            int spd = _main.IsPerKeyKeyboard ? _main.DeviceLightingSpeed : _main.RgbSpeed;
            _host.Settings.Speed = Math.Clamp(0.2 + (spd / 100.0) * 2.8, 0.1, 4.0);

            string mappedId = MapMainStateToEffectId();
            _host.SelectEffect(mappedId);
            var effects = _host.GetEffects(Topology);
            SelectedEffect = effects.FirstOrDefault(e => string.Equals(e.Id, mappedId, StringComparison.OrdinalIgnoreCase))
                             ?? effects.FirstOrDefault();

            if (_main.IsPerKeyKeyboard)
            {
                for (int i = 0; i < _main.LightingLedEditors.Count; i++)
                {
                    var led = _main.LightingLedEditors[i];
                    if (LightingCellGeometry.FindByLabel(led.Name) is { } key && LightingRgb.TryParse(led.ColorHex, out var rgb))
                        _host.SetPaintedCell(key.Cell, rgb);
                }
            }
            else if (string.Equals(_main.LightingEffectTag, "HW:0", StringComparison.OrdinalIgnoreCase))
            {
                int zoneCount = _main.KeyboardZoneCount;
                foreach (var key in LightingCellGeometry.Keys)
                {
                    int z = LightingCellGeometry.ZoneOf(key.Cell, zoneCount);
                    if (z >= 0 && z < _main.ZoneColorChoices.Count && LightingRgb.TryParse(_main.ZoneColorChoices[z].ColorHex, out var zRgb))
                        _host.SetPaintedCell(key.Cell, zRgb);
                }
            }

            NotifyVisibilityProperties();
        }
        finally
        {
            _isSyncing = false;
        }
    }

    public void NotifyVisibilityProperties()
    {
        OnPropertyChanged(nameof(Topology));
        OnPropertyChanged(nameof(ZoneCountForPreview));
        OnPropertyChanged(nameof(IsZoneKeyboard));
        OnPropertyChanged(nameof(TopologyBadgeText));
        OnPropertyChanged(nameof(IsAudioReactive));
        OnPropertyChanged(nameof(ShowOverlaySelector));
        OnPropertyChanged(nameof(ShowColorControls));
        OnPropertyChanged(nameof(ShowColor2Slot));
        OnPropertyChanged(nameof(ShowAutoColor));
        OnPropertyChanged(nameof(ShowSpeedControl));
        OnPropertyChanged(nameof(ActiveEffectTitle));
    }

    public void SelectEffectFromStudio(LightingEffectDescriptor effect)
    {
        SelectedEffect = effect;
    }

    public void UpdateColors(LightingRgb color1, LightingRgb color2, bool autoColor)
    {
        _host.Settings.Color = color1;
        _host.Settings.Color2 = color2;
        _host.Settings.AutoColor = autoColor;

        if (_main.IsPerKeyKeyboard)
        {
            string hex = color1.ToHex();
            _main.DeviceLightingColorHex = hex;
            if (_main.IsDirectLightingDeviceMode && !_main.DeviceLightingIndividualColors)
            {
                foreach (var led in _main.LightingLedEditors)
                    led.ColorHex = hex;
            }
        }
        else
        {
            _main.SelectedHexColor = color1.ToHex();
        }
    }

    public void ApplyPaintedColor(int cell, string keyName, bool erase)
    {
        var color = erase ? LightingRgb.Black : _host.Settings.Color;
        _host.SetPaintedCell(cell, color);

        if (_main.IsPerKeyKeyboard)
        {
            if (!_main.IsDirectLightingDeviceMode && _main.LightingDeviceModes.FirstOrDefault(m => m.Value == -1) is { } directMode)
                _main.SelectedLightingDeviceMode = directMode;
            _main.DeviceLightingIndividualColors = true;
            var targetLed = _main.LightingLedEditors.FirstOrDefault(l => l.Index == cell || string.Equals(l.Name, keyName, StringComparison.OrdinalIgnoreCase));
            if (targetLed != null)
                targetLed.ColorHex = color.ToHex();
        }
        else
        {
            int count = _main.KeyboardZoneCount;
            int zone = LightingCellGeometry.ZoneOf(cell, count);
            if (zone >= 0 && zone < count)
            {
                _main.IsRgbSyncZonesEnabled = false;
                _main.SelectedRgbZone = zone + 1;
                _main.SetZoneColor(color.ToHex());
            }
        }
    }

    public void FillAllPainted(LightingRgb color)
    {
        _host.FillPainted(color);
        string hex = color.ToHex();
        if (_main.IsPerKeyKeyboard)
        {
            if (!_main.IsDirectLightingDeviceMode && _main.LightingDeviceModes.FirstOrDefault(m => m.Value == -1) is { } directMode)
                _main.SelectedLightingDeviceMode = directMode;
            _main.DeviceLightingIndividualColors = false;
            _main.DeviceLightingColorHex = hex;
            foreach (var led in _main.LightingLedEditors)
                led.ColorHex = hex;
        }
        else
        {
            _main.SetLightingEffect("HW:0");
            _main.IsRgbSyncZonesEnabled = true;
            _main.SetZoneColor(hex);
        }
    }

    public LightingProfileData CaptureProfile(string name)
    {
        var keys = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        if (_main.IsPerKeyKeyboard)
        {
            foreach (var led in _main.LightingLedEditors)
            {
                if (LightingRgb.TryParse(led.ColorHex, out var rgb) && rgb != LightingRgb.Black)
                    keys[led.Name] = rgb.ToBareHex();
            }
        }
        else
        {
            for (int i = 0; i < _main.ZoneColorChoices.Count; i++)
                keys[$"Zone {i + 1}"] = _main.ZoneColorChoices[i].ColorHex.TrimStart('#');
        }

        return new LightingProfileData
        {
            Name = name,
            Effect = SelectedEffect?.Id ?? _host.Settings.ActiveEffectId,
            Color = _host.Settings.Color.ToBareHex(),
            Color2 = _host.Settings.Color2.ToBareHex(),
            Speed = _host.Settings.Speed,
            AutoColor = _host.Settings.AutoColor,
            Overlay = _selectedOverlay is { Id: not "__NONE__" } ov ? ov.Id : null,
            Brightness = _main.IsPerKeyKeyboard ? _main.DeviceLightingBrightness : _main.RgbBrightness,
            Keys = keys
        };
    }

    public void ApplyProfile(LightingProfileData profile)
    {
        if (LightingRgb.TryParse(profile.Color, out var c1)) _host.Settings.Color = c1;
        if (LightingRgb.TryParse(profile.Color2, out var c2)) _host.Settings.Color2 = c2;
        _host.Settings.Speed = Math.Clamp(profile.Speed, 0.1, 4.0);
        _host.Settings.AutoColor = profile.AutoColor;

        int speedPct = Math.Clamp((int)Math.Round((_host.Settings.Speed - 0.2) / 2.8 * 100.0), 0, 100);
        if (_main.IsPerKeyKeyboard)
        {
            _main.DeviceLightingColorHex = _host.Settings.Color.ToHex();
            if (profile.Brightness >= 0) _main.DeviceLightingBrightness = Math.Clamp(profile.Brightness, 0, 100);
            _main.DeviceLightingSpeed = speedPct;
        }
        else
        {
            _main.SelectedHexColor = _host.Settings.Color.ToHex();
            if (profile.Brightness >= 0) _main.RgbBrightness = Math.Clamp(profile.Brightness, 0, 100);
            _main.RgbSpeed = speedPct;
        }

        if (profile.Keys.Count > 0)
        {
            foreach (var (keyLabel, hex) in profile.Keys)
            {
                if (!LightingRgb.TryParse(hex, out var rgb)) continue;
                if (LightingCellGeometry.FindByLabel(keyLabel) is { } pk)
                    _host.SetPaintedCell(pk.Cell, rgb);
                var led = _main.LightingLedEditors.FirstOrDefault(l => string.Equals(l.Name, keyLabel, StringComparison.OrdinalIgnoreCase));
                if (led != null) led.ColorHex = rgb.ToHex();
                var zone = _main.ZoneColorChoices.FirstOrDefault(z => string.Equals(z.Name, keyLabel, StringComparison.OrdinalIgnoreCase));
                if (zone != null) zone.ColorHex = rgb.ToHex();
            }
        }

        var effects = _host.GetEffects(Topology);
        var target = effects.FirstOrDefault(e => string.Equals(e.Id, profile.Effect, StringComparison.OrdinalIgnoreCase))
                     ?? effects.FirstOrDefault();
        if (target != null)
            SelectedEffect = target;

        SelectedOverlay = string.IsNullOrWhiteSpace(profile.Overlay)
            ? OverlayEffects.FirstOrDefault()
            : OverlayEffects.FirstOrDefault(o => string.Equals(o.Id, profile.Overlay, StringComparison.OrdinalIgnoreCase))
              ?? OverlayEffects.FirstOrDefault();
    }

    private void ApplySelectedEffectToMain(LightingEffectDescriptor effect)
    {
        _host.SelectEffect(effect.Id);
        if (_main.IsPerKeyKeyboard)
        {
            if (effect.IsHardwareEffect && !string.IsNullOrWhiteSpace(effect.HardwareTag)
                && int.TryParse(effect.HardwareTag.AsSpan(3), out int hwModeId))
            {
                var mode = _main.LightingDeviceModes.FirstOrDefault(m => m.Value == hwModeId);
                if (mode != null)
                    _main.SelectedLightingDeviceMode = mode;
            }
            else if (effect.Id is "static" or "custom")
            {
                var direct = _main.LightingDeviceModes.FirstOrDefault(m => m.Value == -1);
                if (direct != null)
                    _main.SelectedLightingDeviceMode = direct;
            }
            return;
        }

        if (effect.IsHardwareEffect && !string.IsNullOrWhiteSpace(effect.HardwareTag))
        {
            _main.SetLightingEffect(effect.HardwareTag);
            return;
        }

        if (effect.Id is "static" or "custom")
        {
            _main.SetLightingEffect("HW:0");
            return;
        }

        string dynTag = MapEffectIdToLegacyDynTag(effect.Id);
        _main.SetLightingEffect(dynTag);
    }

    private string MapMainStateToEffectId()
    {
        if (_main.IsPerKeyKeyboard)
        {
            if (_main.IsModeKeyFollowMode) return "mode";
            if (_main.IsDirectLightingDeviceMode)
                return _main.DeviceLightingIndividualColors ? "custom" : "static";
            int modeVal = _main.SelectedLightingDeviceMode?.Value ?? 0;
            return modeVal switch
            {
                1 => "kb-breathing",
                2 => "kb-neon",
                3 or 7 => "kb-wave",
                4 or 8 => "kb-ripple",
                5 => "kb-zoom",
                6 => "kb-snake",
                _ => "static"
            };
        }

        string tag = _main.LightingEffectTag ?? "MODE";
        if (IsFollowModeTag(tag)) return "mode";
        if (tag.StartsWith("HW:", StringComparison.OrdinalIgnoreCase))
        {
            return tag.ToUpperInvariant() switch
            {
                "HW:0" => _main.IsRgbSyncZonesEnabled ? "static" : "custom",
                "HW:1" => "kb-breathing",
                "HW:2" => "kb-neon",
                "HW:3" => "kb-wave",
                "HW:4" => "kb-ripple",
                "HW:5" => "kb-zoom",
                "HW:6" => "kb-snake",
                "HW:7" => "kb-disco",
                _ => "static"
            };
        }

        if (tag.StartsWith("DYN:", StringComparison.OrdinalIgnoreCase))
        {
            return tag[4..] switch
            {
                "RainbowCycle" => IsZoneKeyboard ? "z-drift" : "rainbow",
                "PoliceStrobe" => IsZoneKeyboard ? "z-siren" : "sci-glitch",
                "FireEmber" => IsZoneKeyboard ? "z-embers" : "fire",
                "MatrixCascade" => IsZoneKeyboard ? "z-forest" : "matrix",
                "CylonScanner" => IsZoneKeyboard ? "z-scanner" : "radar",
                "AuroraDrift" => IsZoneKeyboard ? "z-northern" : "aurora",
                "Heartbeat" => IsZoneKeyboard ? "z-breathwave" : "heartbeat",
                "LightningStorm" => IsZoneKeyboard ? "z-party" : "lightning",
                "Starlight" => IsZoneKeyboard ? "z-starry" : "stars",
                "NeonPulse" => IsZoneKeyboard ? "z-comet" : "neon",
                "PlasmaOrb" => IsZoneKeyboard ? "z-lava" : "pat-plasma",
                "GlitchStorm" => IsZoneKeyboard ? "z-siren" : "sci-glitch",
                "BioHazard" => IsZoneKeyboard ? "z-forest" : "sci-dna",
                "SolarFlare" => IsZoneKeyboard ? "z-embers" : "spc-solar",
                _ => "rainbow"
            };
        }
        return "static";
    }

    private static string MapEffectIdToLegacyDynTag(string id) => id.ToLowerInvariant() switch
    {
        "rainbow" or "z-drift" or "wave" or "z-sweep" or "z-fill" or "z-pastel" => "DYN:RainbowCycle",
        "sci-glitch" or "z-siren" => "DYN:PoliceStrobe",
        "fire" or "fireball" or "z-embers" or "nat-lava" or "nat-volcano" => "DYN:FireEmber",
        "matrix" or "z-forest" or "sci-data" => "DYN:MatrixCascade",
        "radar" or "z-scanner" or "sci-scan" => "DYN:CylonScanner",
        "aurora" or "z-northern" or "z-ocean" or "nat-ocean" => "DYN:AuroraDrift",
        "heartbeat" or "breathing" or "z-breathwave" or "amb-breathwave" => "DYN:Heartbeat",
        "lightning" or "z-party" or "cel-fireworks" => "DYN:LightningStorm",
        "stars" or "z-starry" or "spc-meteors" => "DYN:Starlight",
        "neon" or "z-comet" or "z-chase" => "DYN:NeonPulse",
        "pat-plasma" or "z-lava" or "amb-lavablobs" => "DYN:PlasmaOrb",
        "sci-dna" => "DYN:BioHazard",
        "spc-solar" => "DYN:SolarFlare",
        _ => "DYN:RainbowCycle"
    };

    private static bool IsFollowModeTag(string? tag) =>
        string.Equals(tag, "MODE", StringComparison.OrdinalIgnoreCase)
        || string.Equals(tag, "HW:Mode", StringComparison.OrdinalIgnoreCase);

    private void OnHostFavoritesChanged(object? sender, EventArgs e) => RefreshFavorites();

    private void RefreshFavorites()
    {
        FavoriteEffects.Clear();
        var favs = _host.GetFavorites();
        foreach (var fx in _host.GetEffects(Topology))
        {
            if (favs.Contains(fx.Id))
                FavoriteEffects.Add(fx);
        }
    }

    private void RefreshOverlays()
    {
        OverlayEffects.Clear();
        OverlayEffects.Add(new LightingEffectDescriptor("__NONE__", LocalizationService.Get("None"), LightingCategoryIds.Basic));
        foreach (var ov in _host.GetOverlayEffects(Topology))
            OverlayEffects.Add(ov);
        _selectedOverlay ??= OverlayEffects.FirstOrDefault();
        OnPropertyChanged(nameof(SelectedOverlay));
    }

    private void ApplyQuickFilter()
    {
        QuickEffects.Clear();
        string query = _quickSearch.Trim();
        foreach (var fx in _host.GetEffects(Topology))
        {
            if (_selectedCategory != "__ALL__" && !string.Equals(fx.Category, _selectedCategory, StringComparison.Ordinal))
                continue;
            if (query.Length > 0 && !fx.DefaultName.Contains(query, StringComparison.OrdinalIgnoreCase)
                && !fx.Category.Contains(query, StringComparison.OrdinalIgnoreCase))
                continue;
            QuickEffects.Add(fx);
        }
    }
}
