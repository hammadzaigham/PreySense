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
    private bool _isEraseMode;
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

    public ObservableCollection<LightingEffectDescriptor> AllKeyboardEffects { get; } = [];
    public ObservableCollection<LightingEffectDescriptor> QuickEffects { get; } = [];
    public ObservableCollection<LightingEffectDescriptor> SoftwareEffects { get; } = [];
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
            OnPropertyChanged(nameof(IsModeSelected));
            OnPropertyChanged(nameof(ShowOverlaySelector));
            OnPropertyChanged(nameof(ShowColorControls));
            OnPropertyChanged(nameof(ShowColor2Slot));
            OnPropertyChanged(nameof(ShowAutoColor));
            OnPropertyChanged(nameof(ShowSpeedControl));
            OnPropertyChanged(nameof(ShowHardwareSpeedControl));
            OnPropertyChanged(nameof(ShowSoftwareSpeedControl));
            OnPropertyChanged(nameof(ShowDirectionSelector));
            OnPropertyChanged(nameof(ShowStaticZoneOptions));
            OnPropertyChanged(nameof(ShowPaintTools));
            OnPropertyChanged(nameof(ShowPaintActions));
            OnPropertyChanged(nameof(ShowAnimationQuickAction));
            OnPropertyChanged(nameof(IsSelectedEffectFavorite));
            OnPropertyChanged(nameof(CanFavoriteSelectedEffect));
            OnPropertyChanged(nameof(ActiveEffectTitle));
            if (!_isSyncing && value != null)
            {
                _isSyncing = true;
                try
                {
                    ApplySelectedEffectToMain(value);
                }
                finally
                {
                    _isSyncing = false;
                }
            }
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
            if (!_isSyncing)
                _main.LightingOverlayEffectId = id;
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
            if (_main is not null && _host is LocalLightingEditorHost localHost)
                SyncDemoAudioToEngine(value);
        }
    }

    private void SyncDemoAudioToEngine(bool enabled)
    {
        if (typeof(MainViewModel).GetField("_hw", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)?.GetValue(_main) is ProductionHardwareService prod)
            prod.LightingEngine.OverrideAudio = enabled ? new PreySense.Lighting.Audio.DemoAudio() : null;
    }

    public bool IsPaintMode
    {
        get => _isPaintMode;
        set
        {
            if (SetProperty(ref _isPaintMode, value) && value && _isEraseMode)
            {
                _isEraseMode = false;
                OnPropertyChanged(nameof(IsEraseMode));
            }
        }
    }

    public bool IsEraseMode
    {
        get => _isEraseMode;
        set
        {
            if (SetProperty(ref _isEraseMode, value) && value && _isPaintMode)
            {
                _isPaintMode = false;
                OnPropertyChanged(nameof(IsPaintMode));
            }
        }
    }

    public bool IsEyedropperActive
    {
        get => _isEyedropperActive;
        set => SetProperty(ref _isEyedropperActive, value);
    }

    public bool IsAudioReactive => SelectedEffect?.UsesAudio == true;

    public bool IsModeSelected =>
        SelectedEffect?.Id == "mode" || IsFollowModeTag(_main.LightingEffectTag);

    public bool ShowOverlaySelector =>
        SelectedEffect != null
        && SelectedEffect.Id != "mode"
        && SelectedEffect.Id is not ("static" or "custom" or "animation")
        && !SelectedEffect.IsHardwareEffect
        && !SelectedEffect.UsesKeys
        && !IsFollowModeTag(_main.LightingEffectTag)
        && !string.Equals(_main.LightingEffectTag, "HW:0", StringComparison.OrdinalIgnoreCase);

    public bool ShowColorControls
    {
        get
        {
            if (IsModeSelected)
                return false;
            if (_main.IsPerKeyKeyboard && _main.IsModeKeyFollowMode && !MainViewModel.IsSoftwareEffectTag(_main.LightingEffectTag))
                return false;
            if (_main.IsPerKeyKeyboard && !MainViewModel.IsSoftwareEffectTag(_main.LightingEffectTag) && _main.SelectedLightingDeviceMode is { } mode)
                return mode.SupportsColorFields || mode.Value == -1;
            if (SelectedEffect != null)
                return SelectedEffect.UsesColor || SelectedEffect.UsesColor2;
            return true;
        }
    }

    public bool ShowColor2Slot =>
        ShowColorControls
        && ((SelectedEffect?.UsesColor2 == true && !SelectedEffect.IsHardwareEffect)
            || (ShowOverlaySelector && _selectedOverlay != null && _selectedOverlay.Id != "__NONE__"));

    public bool ShowAutoColor =>
        SelectedEffect != null
        && SelectedEffect.Id != "mode"
        && !SelectedEffect.IsHardwareEffect
        && SelectedEffect.Id is not ("static" or "custom" or "animation");

    public bool ShowSpeedControl =>
        !IsModeSelected
        && (SelectedEffect?.SupportsSpeed ?? false)
        && !string.Equals(_main.LightingEffectTag, "HW:0", StringComparison.OrdinalIgnoreCase);

    public bool ShowHardwareSpeedControl =>
        ShowSpeedControl && SelectedEffect?.IsHardwareEffect == true && !_main.IsPerKeyKeyboard;

    public bool ShowSoftwareSpeedControl =>
        ShowSpeedControl && SelectedEffect?.IsHardwareEffect == false;

    public bool ShowDirectionSelector =>
        !_main.IsPerKeyKeyboard
        && SelectedEffect?.IsHardwareEffect == true
        && SelectedEffect.SupportsDirection
        && _main.HasKeyboardLightingDirection;

    public bool ShowStaticZoneOptions =>
        IsZoneKeyboard
        && !IsModeSelected
        && SelectedEffect?.Id is "static" or "kb-static";

    public bool ShowPaintTools =>
        !IsModeSelected
        && (SelectedEffect?.Id is "static" or "custom" || (_main.IsPerKeyKeyboard && _main.IsDirectLightingDeviceMode));

    public bool ShowPaintActions =>
        ShowColorControls && ShowPaintTools;

    public bool ShowAnimationQuickAction =>
        SelectedEffect?.Id == "animation";

    public bool CanFavoriteSelectedEffect =>
        SelectedEffect != null && SelectedEffect.Id != "mode";

    public bool IsSelectedEffectFavorite =>
        SelectedEffect != null && _host.GetFavorites().Contains(SelectedEffect.Id);

    public void ToggleSelectedEffectFavorite()
    {
        if (SelectedEffect == null || SelectedEffect.Id == "mode") return;
        bool next = !_host.GetFavorites().Contains(SelectedEffect.Id);
        _host.SetFavorite(SelectedEffect.Id, next);
        OnPropertyChanged(nameof(IsSelectedEffectFavorite));
    }

    public string ActiveEffectTitle
    {
        get
        {
            if (MainViewModel.IsSoftwareEffectTag(_main.LightingEffectTag))
                return SelectedEffect?.DefaultName ?? _main.ActiveEffectName;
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

        RefreshSoftwareEffects();
        ApplyQuickFilter();
        RefreshFavorites();
        RefreshOverlays();
    }

    private void RefreshSoftwareEffects()
    {
        var modeDescriptor = new LightingEffectDescriptor(
            Id: "mode",
            DefaultName: LocalizationService.Get("Mode"),
            Category: LightingCategoryIds.Basic,
            UsesColor: false,
            UsesColor2: false,
            IsHardwareEffect: true,
            HardwareTag: "MODE",
            SupportsSpeed: false);

        var effects = _host.GetEffects(Topology);
        bool matches = AllKeyboardEffects.Count == effects.Count + 1
            && string.Equals(AllKeyboardEffects[0].Id, modeDescriptor.Id, StringComparison.Ordinal)
            && string.Equals(AllKeyboardEffects[0].DefaultName, modeDescriptor.DefaultName, StringComparison.Ordinal);
        if (matches)
        {
            for (int i = 0; i < effects.Count; i++)
            {
                if (!string.Equals(AllKeyboardEffects[i + 1].Id, effects[i].Id, StringComparison.Ordinal)
                    || !string.Equals(AllKeyboardEffects[i + 1].DefaultName, effects[i].DefaultName, StringComparison.Ordinal))
                {
                    matches = false;
                    break;
                }
            }
        }

        if (!matches)
        {
            AllKeyboardEffects.Clear();
            AllKeyboardEffects.Add(modeDescriptor);
            foreach (var fx in effects)
                AllKeyboardEffects.Add(fx);
        }

        SoftwareEffects.Clear();
        foreach (var fx in effects)
        {
            if (!fx.IsHardwareEffect)
                SoftwareEffects.Add(fx);
        }
    }

    public void SyncFromMainViewModel()
    {
        if (_isSyncing) return;
        _isSyncing = true;
        try
        {
            RefreshCatalog();

            var c1 = LightingRgb.ParseOrDefault(_main.IsPerKeyKeyboard && !MainViewModel.IsSoftwareEffectTag(_main.LightingEffectTag)
                ? _main.DeviceLightingColorHex
                : _main.SelectedHexColor, LightingRgb.PredatorTeal);
            var c2 = LightingRgb.ParseOrDefault(_main.SecondaryHexColor, LightingRgb.SecondaryPink);
            _host.Settings.Color = c1;
            _host.Settings.Color2 = c2;
            _host.Settings.AutoColor = _main.IsLightingAutoColor;
            _host.Settings.Brightness = _main.IsPerKeyKeyboard ? _main.DeviceLightingBrightness : _main.RgbBrightness;
            int spd = _main.IsPerKeyKeyboard && !MainViewModel.IsSoftwareEffectTag(_main.LightingEffectTag)
                ? _main.DeviceLightingSpeed
                : _main.RgbSpeed;
            _host.Settings.Speed = Math.Clamp(0.2 + (spd / 100.0) * 2.8, 0.1, 4.0);

            string mappedId = MapMainStateToEffectId();
            var matched = AllKeyboardEffects.FirstOrDefault(e => string.Equals(e.Id, mappedId, StringComparison.OrdinalIgnoreCase));
            if (matched == null && IsZoneKeyboard && !mappedId.StartsWith("nitro-", StringComparison.OrdinalIgnoreCase))
            {
                matched = AllKeyboardEffects.FirstOrDefault(e => string.Equals(e.Id, "nitro-" + mappedId, StringComparison.OrdinalIgnoreCase));
            }
            SelectedEffect = matched ?? AllKeyboardEffects.FirstOrDefault();
            if (SelectedEffect != null)
                _host.SelectEffect(SelectedEffect.Id);

            string? ovId = _main.LightingOverlayEffectId;
            _host.SetOverlayEffect(ovId);
            SelectedOverlay = string.IsNullOrWhiteSpace(ovId)
                ? OverlayEffects.FirstOrDefault()
                : OverlayEffects.FirstOrDefault(o => string.Equals(o.Id, ovId, StringComparison.OrdinalIgnoreCase))
                  ?? OverlayEffects.FirstOrDefault();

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
        OnPropertyChanged(nameof(IsModeSelected));
        OnPropertyChanged(nameof(ShowOverlaySelector));
        OnPropertyChanged(nameof(ShowColorControls));
        OnPropertyChanged(nameof(ShowColor2Slot));
        OnPropertyChanged(nameof(ShowAutoColor));
        OnPropertyChanged(nameof(ShowSpeedControl));
        OnPropertyChanged(nameof(ShowHardwareSpeedControl));
        OnPropertyChanged(nameof(ShowSoftwareSpeedControl));
        OnPropertyChanged(nameof(ShowDirectionSelector));
        OnPropertyChanged(nameof(ShowStaticZoneOptions));
        OnPropertyChanged(nameof(ShowPaintTools));
        OnPropertyChanged(nameof(ShowPaintActions));
        OnPropertyChanged(nameof(ShowAnimationQuickAction));
        OnPropertyChanged(nameof(IsSelectedEffectFavorite));
        OnPropertyChanged(nameof(CanFavoriteSelectedEffect));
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

        _main.SecondaryHexColor = color2.ToHex();
        _main.IsLightingAutoColor = autoColor;

        if (_main.IsPerKeyKeyboard && !MainViewModel.IsSoftwareEffectTag(_main.LightingEffectTag))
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
        if (effect.Id == "mode")
        {
            if (_main.IsPerKeyKeyboard && _main.LightingDeviceModes.FirstOrDefault(m => m.Value == PreySense.Rgb.ModeKeyLighting.FollowOperatingMode) is { } modeFollow)
                _main.SelectedLightingDeviceMode = modeFollow;
            _main.SetLightingEffect("MODE");
            return;
        }
        if (_main.IsPerKeyKeyboard)
        {
            if (effect.IsHardwareEffect && !string.IsNullOrWhiteSpace(effect.HardwareTag)
                && int.TryParse(effect.HardwareTag.AsSpan(3), out int hwModeId))
            {
                var mode = _main.LightingDeviceModes.FirstOrDefault(m => m.Value == hwModeId);
                if (mode != null)
                    _main.SelectedLightingDeviceMode = mode;
                _main.SetLightingEffect(effect.HardwareTag);
                return;
            }
            if (effect.Id == "static")
            {
                var direct = _main.LightingDeviceModes.FirstOrDefault(m => m.Value == -1);
                if (direct != null)
                    _main.SelectedLightingDeviceMode = direct;
                _main.SetLightingEffect("HW:0");
                return;
            }
            if (effect.Id == "custom")
            {
                var direct = _main.LightingDeviceModes.FirstOrDefault(m => m.Value == -1);
                if (direct != null)
                    _main.SelectedLightingDeviceMode = direct;
                _main.SetLightingEffect("RS:custom");
                return;
            }

            _main.SetLightingEffect("RS:" + effect.Id);
            return;
        }

        if (effect.IsHardwareEffect && !string.IsNullOrWhiteSpace(effect.HardwareTag))
        {
            _main.SetLightingEffect(effect.HardwareTag);
            return;
        }

        if (effect.Id is "static" or "custom")
        {
            _main.IsRgbSyncZonesEnabled = effect.Id == "static";
            _main.SetLightingEffect("HW:0");
            return;
        }

        _main.SetLightingEffect("RS:" + effect.Id);
    }

    private string MapMainStateToEffectId()
    {
        string tag = _main.LightingEffectTag ?? "MODE";
        if (tag.StartsWith("RS:", StringComparison.OrdinalIgnoreCase))
            return tag[3..];
        if (tag.StartsWith("DYN:", StringComparison.OrdinalIgnoreCase))
            return LegacyDynToEffectId(tag[4..], IsZoneKeyboard);

        if (_main.IsPerKeyKeyboard)
        {
            if (_main.IsModeKeyFollowMode) return "mode";
            if (_main.IsDirectLightingDeviceMode)
                return _main.DeviceLightingIndividualColors ? "custom" : "static";
            int modeVal = _main.SelectedLightingDeviceMode?.Value ?? 0;
            return modeVal switch
            {
                1 => "kb-static",
                2 => "kb-breathing",
                3 => "kb-wave",
                5 => "kb-snake",
                6 => "kb-ripple",
                8 => "kb-neon",
                10 => "kb-raindrop",
                18 => "kb-lightning",
                37 => "kb-spot",
                38 => "kb-star",
                39 => "kb-fireball",
                40 => "kb-snow",
                41 => "kb-heartbeat",
                _ => "static"
            };
        }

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

        return "static";
    }

    internal static string LegacyDynToEffectId(string legacyName, bool isZone) => legacyName switch
    {
        "RainbowCycle" => isZone ? "nitro-drift" : "rainbow",
        "PoliceStrobe" => isZone ? "nitro-siren" : "sci-glitch",
        "FireEmber" => isZone ? "nitro-embers" : "fire",
        "MatrixCascade" => isZone ? "nitro-forest" : "matrix",
        "CylonScanner" => isZone ? "nitro-scanner" : "radar",
        "AuroraDrift" => isZone ? "nitro-aurora" : "aurora",
        "Heartbeat" => isZone ? "nitro-breathe-wave" : "heartbeat",
        "LightningStorm" => isZone ? "nitro-party" : "lightning",
        "Starlight" => isZone ? "nitro-stars" : "stars",
        "NeonPulse" => isZone ? "nitro-comet" : "neon",
        "PlasmaOrb" => isZone ? "nitro-lava" : "pat-plasma",
        "GlitchStorm" => isZone ? "nitro-siren" : "sci-glitch",
        "BioHazard" => isZone ? "nitro-forest" : "sci-dna",
        "SolarFlare" => isZone ? "nitro-embers" : "spc-solar",
        _ => isZone ? "nitro-drift" : "rainbow"
    };

    private static bool IsFollowModeTag(string? tag) =>
        string.Equals(tag, "MODE", StringComparison.OrdinalIgnoreCase)
        || string.Equals(tag, "HW:Mode", StringComparison.OrdinalIgnoreCase);

    private void OnHostFavoritesChanged(object? sender, EventArgs e)
    {
        RefreshFavorites();
        OnPropertyChanged(nameof(IsSelectedEffectFavorite));
    }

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
