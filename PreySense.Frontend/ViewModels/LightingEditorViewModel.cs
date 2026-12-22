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
            NotifyVisibilityProperties();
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
            NotifyVisibilityProperties();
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

    public bool IsPerKeyHardwareMode =>
        _main.IsPerKeyKeyboard && !IsModeSelected && !MainViewModel.IsSoftwareEffectTag(_main.LightingEffectTag);

    public bool ShowPerKeyHardwareBrightnessControl => IsPerKeyHardwareMode;

    private LightingEffectDescriptor? ActiveOverlayDescriptor =>
        ShowOverlaySelector && SelectedOverlay is { Id: not "__NONE__" } overlay ? overlay : null;

    private bool IsOverlayAutoColorActive =>
        ShowOverlayAutoColor && _main.IsOverlayAutoColor;

    private bool BaseUsesPrimaryColor =>
        !IsModeSelected
        && (SelectedEffect?.Id is "static" or "kb-static"
            || (IsPerKeyHardwareMode && _main.SelectedLightingDeviceMode?.SupportsColorFields == true)
            || (IsZoneKeyboard && SelectedEffect is { IsHardwareEffect: true, UsesColor: true })
            || (SelectedEffect is { IsHardwareEffect: false, UsesColor: true }));

    private bool BaseUsesSecondaryColor =>
        !IsModeSelected
        && (SelectedEffect is { IsHardwareEffect: false, UsesColor2: true });

    public bool ShowPrimaryColor => BaseUsesPrimaryColor;

    public bool ShowSecondaryColor => BaseUsesSecondaryColor;

    public int ColorSlotCount => IsModeSelected ? 0 : Math.Max(
        (ShowPrimaryColor ? 1 : 0) + (ShowSecondaryColor ? 1 : 0),
        BaseUsesPrimaryColor || BaseUsesSecondaryColor ? (SelectedEffect?.PaletteColorCount ?? 0) : 0);

    public bool ShowColorControls => ShowPrimaryColor || ShowSecondaryColor || ShowAutoColor;

    public bool ShowAutoColor =>
        !IsModeSelected && ((SelectedEffect is { IsHardwareEffect: false, SupportsAutoColor: true })
            || (IsPerKeyHardwareMode && _main.HasDeviceLightingRandomColors
                && _main.SelectedLightingDeviceMode?.SupportsColorFields == true));

    public bool ShowOverlaySettingsButton =>
        ActiveOverlayDescriptor is { } ov
        && (ov.UsesColor || ov.UsesColor2 || ov.SupportsAutoColor);

    public bool ShowOverlayAutoColor =>
        ActiveOverlayDescriptor?.SupportsAutoColor == true;

    public bool ShowOverlayPrimaryColor =>
        ActiveOverlayDescriptor is { } ov
        && !IsOverlayAutoColorActive
        && (ov.UsesColor || ov.UsesColor2);

    public bool ShowOverlaySecondaryColor =>
        ActiveOverlayDescriptor is { } ov
        && !IsOverlayAutoColorActive
        && ov.ColorCount >= 2;

    public int OverlayColorSlotCount => ActiveOverlayDescriptor is null || IsOverlayAutoColorActive
        ? 0
        : ActiveOverlayDescriptor.PaletteColorCount > 0
            ? ActiveOverlayDescriptor.PaletteColorCount
            : (ShowOverlayPrimaryColor ? 1 : 0) + (ShowOverlaySecondaryColor ? 1 : 0);

    public bool ShowSpeedControl =>
        !IsModeSelected
        && SelectedEffect is { SupportsSpeed: true, UsesAudio: false, UsesKeys: false }
        && SelectedEffect.Category is not (LightingCategoryIds.Music or LightingCategoryIds.Typing)
        && !string.Equals(_main.LightingEffectTag, "HW:0", StringComparison.OrdinalIgnoreCase);

    public bool ShowHardwareSpeedControl =>
        ShowSpeedControl && SelectedEffect?.IsHardwareEffect == true && !_main.IsPerKeyKeyboard;

    public bool ShowPerKeyHardwareSpeedControl =>
        ShowSpeedControl && SelectedEffect?.IsHardwareEffect == true && _main.IsPerKeyKeyboard && _main.HasDeviceLightingSpeed;

    public bool ShowSoftwareSpeedControl =>
        ShowSpeedControl && SelectedEffect?.IsHardwareEffect == false;

    public bool ShowDirectionSelector =>
        !_main.IsPerKeyKeyboard
        && SelectedEffect?.IsHardwareEffect == true
        && SelectedEffect.SupportsDirection
        && _main.HasKeyboardLightingDirection;

    public bool ShowPerKeyHardwareDirectionSelector =>
        IsPerKeyHardwareMode && SelectedEffect?.IsHardwareEffect == true && _main.HasDeviceLightingDirection;

    public bool ShowStaticZoneOptions =>
        IsZoneKeyboard
        && !IsModeSelected
        && SelectedEffect?.Id is "static" or "kb-static";

    public bool ShowZoneBrightness =>
        IsZoneKeyboard
        && !IsModeSelected
        && SelectedEffect?.Id is "static" or "custom" or "kb-static"
        && !_main.IsRgbSyncZonesEnabled;

    public void NotifyZoneSyncChanged() =>
        OnPropertyChanged(nameof(ShowZoneBrightness));

    public void NotifyOverlayColorChanged()
    {
        OnPropertyChanged(nameof(ShowOverlaySettingsButton));
        OnPropertyChanged(nameof(ShowOverlayAutoColor));
        OnPropertyChanged(nameof(ShowOverlayPrimaryColor));
        OnPropertyChanged(nameof(ShowOverlaySecondaryColor));
        OnPropertyChanged(nameof(OverlayColorSlotCount));
    }

    public void NotifyAutoColorChanged()
    {
        OnPropertyChanged(nameof(ShowPrimaryColor));
        OnPropertyChanged(nameof(ShowSecondaryColor));
        OnPropertyChanged(nameof(ColorSlotCount));
        OnPropertyChanged(nameof(ShowColorControls));
        OnPropertyChanged(nameof(ShowPaintActions));
    }

    public bool ShowPaintTools =>
        !IsModeSelected
        && (SelectedEffect?.Id is "static" or "custom" || (_main.IsPerKeyKeyboard && _main.IsDirectLightingDeviceMode));

    public bool ShowPaintActions =>
        ShowColorControls && ShowPaintTools;

    public bool ShowEditEffectAsAnimation => !IsModeSelected && SelectedEffect?.CanEditAsAnimation == true;

    public bool ShowAnimationQuickAction =>
        SelectedEffect?.Id == "animation";

    public string ActiveEffectTitle
    {
        get
        {
            if (MainViewModel.IsSoftwareEffectTag(_main.LightingEffectTag))
                return SelectedEffect?.LocalizedName ?? _main.ActiveEffectName;
            if (_main.IsPerKeyKeyboard)
            {
                if (_main.IsModeKeyFollowMode) return LocalizationService.Get("Mode");
                if (_main.IsDirectLightingDeviceMode)
                    return SelectedEffect?.LocalizedName ?? LocalizationService.Get("Static");
                return _main.SelectedLightingDeviceMode is { } mode
                    ? MainViewModel.LocalizeSecondaryModeName(mode.Name)
                    : LocalizationService.Get("Static");
            }
            if (IsFollowModeTag(_main.LightingEffectTag))
                return LocalizationService.Get("Mode");
            return SelectedEffect?.LocalizedName ?? _main.ActiveEffectName;
        }
    }

    public void RefreshLocalization()
    {
        if (_isSyncing) return;
        _isSyncing = true;
        try
        {
            string? selectedId = _selectedEffect?.Id;
            string? overlayId = _selectedOverlay?.Id;
            RefreshSoftwareEffects(forceReset: true);
            ApplyQuickFilter();
            RefreshFavorites();
            RefreshOverlays(forceReset: true);

            if (!string.IsNullOrEmpty(selectedId))
            {
                _selectedEffect = AllKeyboardEffects.FirstOrDefault(e => string.Equals(e.Id, selectedId, StringComparison.OrdinalIgnoreCase))
                    ?? AllKeyboardEffects.FirstOrDefault();
                OnPropertyChanged(nameof(SelectedEffect));
            }

            if (!string.IsNullOrEmpty(overlayId))
            {
                _selectedOverlay = OverlayEffects.FirstOrDefault(e => string.Equals(e.Id, overlayId, StringComparison.OrdinalIgnoreCase))
                    ?? OverlayEffects.FirstOrDefault();
                OnPropertyChanged(nameof(SelectedOverlay));
            }
            OnPropertyChanged(nameof(TopologyBadgeText));
            OnPropertyChanged(nameof(ActiveEffectTitle));
        }
        finally
        {
            _isSyncing = false;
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

    private void RefreshSoftwareEffects(bool forceReset = false)
    {
        var modeDescriptor = new LightingEffectDescriptor(
            Id: "mode",
            DefaultName: "Mode",
            Category: LightingCategoryIds.Basic,
            LocalizationKey: "Mode",
            UsesColor: false,
            UsesColor2: false,
            IsHardwareEffect: true,
            HardwareTag: "MODE",
            SupportsSpeed: false);

        var effects = _host.GetEffects(Topology);
        bool matches = !forceReset && AllKeyboardEffects.Count == effects.Count + 1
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
            SyncExtendedColors();
            _host.Settings.AutoColor = IsPerKeyHardwareMode && _main.HasDeviceLightingRandomColors
                ? _main.DeviceLightingRandomColors
                : _main.IsLightingAutoColor;
            _host.Settings.Brightness = _main.IsPerKeyKeyboard && !MainViewModel.IsSoftwareEffectTag(_main.LightingEffectTag)
                ? _main.DeviceLightingBrightness
                : _main.RgbBrightness;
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
            SyncOverlayColors();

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
        OnPropertyChanged(nameof(IsPerKeyHardwareMode));
        OnPropertyChanged(nameof(ShowPerKeyHardwareBrightnessControl));
        OnPropertyChanged(nameof(ShowOverlaySelector));
        OnPropertyChanged(nameof(ShowOverlaySettingsButton));
        OnPropertyChanged(nameof(ShowOverlayAutoColor));
        OnPropertyChanged(nameof(ShowOverlayPrimaryColor));
        OnPropertyChanged(nameof(ShowOverlaySecondaryColor));
        OnPropertyChanged(nameof(OverlayColorSlotCount));
        OnPropertyChanged(nameof(ShowPrimaryColor));
        OnPropertyChanged(nameof(ShowSecondaryColor));
        OnPropertyChanged(nameof(ColorSlotCount));
        OnPropertyChanged(nameof(ShowColorControls));
        OnPropertyChanged(nameof(ShowAutoColor));
        OnPropertyChanged(nameof(ShowSpeedControl));
        OnPropertyChanged(nameof(ShowHardwareSpeedControl));
        OnPropertyChanged(nameof(ShowPerKeyHardwareSpeedControl));
        OnPropertyChanged(nameof(ShowSoftwareSpeedControl));
        OnPropertyChanged(nameof(ShowDirectionSelector));
        OnPropertyChanged(nameof(ShowPerKeyHardwareDirectionSelector));
        OnPropertyChanged(nameof(ShowStaticZoneOptions));
        OnPropertyChanged(nameof(ShowZoneBrightness));
        OnPropertyChanged(nameof(ShowPaintTools));
        OnPropertyChanged(nameof(ShowPaintActions));
        OnPropertyChanged(nameof(ShowAnimationQuickAction));
        OnPropertyChanged(nameof(ShowEditEffectAsAnimation));
        OnPropertyChanged(nameof(ActiveEffectTitle));
    }

    public void SelectEffectFromStudio(LightingEffectDescriptor effect)
    {
        SelectedEffect = effect;
    }

    public void SyncExtendedColors()
    {
        _host.Settings.Color3 = LightingRgb.ParseOrDefault(_main.ThirdHexColor, new(140, 0, 255));
        _host.Settings.Color4 = LightingRgb.ParseOrDefault(_main.FourthHexColor, new(0, 255, 60));
    }

    public void SyncOverlayColors()
    {
        _host.Settings.OverlayColor = LightingRgb.ParseOrDefault(_main.OverlayHexColor, LightingRgb.SecondaryPink);
        _host.Settings.OverlayColor2 = LightingRgb.ParseOrDefault(_main.OverlaySecondaryHexColor, LightingRgb.PredatorTeal);
        _host.Settings.OverlayColor3 = LightingRgb.ParseOrDefault(_main.OverlayThirdHexColor, new(140, 0, 255));
        _host.Settings.OverlayColor4 = LightingRgb.ParseOrDefault(_main.OverlayFourthHexColor, new(0, 255, 60));
        _host.Settings.OverlayAutoColor = _main.IsOverlayAutoColor;
    }

    public void UpdateOverlayColor(int slot, LightingRgb color)
    {
        string hex = color.ToHex();
        switch (slot)
        {
            case 1: _main.OverlaySecondaryHexColor = hex; break;
            case 2: _main.OverlayThirdHexColor = hex; break;
            case 3: _main.OverlayFourthHexColor = hex; break;
            default: _main.OverlayHexColor = hex; break;
        }
        SyncOverlayColors();
    }

    public void UpdateOverlayAutoColor(bool autoColor)
    {
        _main.IsOverlayAutoColor = autoColor;
        _host.Settings.OverlayAutoColor = autoColor;
        NotifyOverlayColorChanged();
    }

    public void UpdateExtendedColor(int slot, LightingRgb color)
    {
        if (slot == 2) _main.ThirdHexColor = color.ToHex();
        else if (slot == 3) _main.FourthHexColor = color.ToHex();
        SyncExtendedColors();
    }

    public void UpdateColors(LightingRgb color1, LightingRgb color2, bool autoColor)
    {
        _host.Settings.Color = color1;
        _host.Settings.Color2 = color2;
        _host.Settings.AutoColor = autoColor;

        _main.SecondaryHexColor = color2.ToHex();
        if (IsPerKeyHardwareMode && _main.HasDeviceLightingRandomColors)
            _main.DeviceLightingRandomColors = autoColor;
        else
            _main.IsLightingAutoColor = autoColor;
        NotifyAutoColorChanged();

        if (_main.IsPerKeyKeyboard && !MainViewModel.IsSoftwareEffectTag(_main.LightingEffectTag))
        {
            string hex = color1.ToHex();
            _main.DeviceLightingColorHex = hex;
            if (_main.IsDirectLightingDeviceMode)
            {
                if (!IsPaintMode && !IsEraseMode && (_main.SelectedLightingKey != null || _main.SelectedLightingKeys.Count > 0))
                {
                    _main.SetSelectedLightingKeysColor(hex);
                }
                else if (!_main.DeviceLightingIndividualColors)
                {
                    foreach (var led in _main.LightingLedEditors)
                        led.ColorHex = hex;
                }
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
            if (string.Equals(_main.LightingEffectTag, "RS:custom", StringComparison.OrdinalIgnoreCase))
                _main.ScheduleKeyboardPaintedCommit();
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

    private void ApplySelectedEffectToMain(LightingEffectDescriptor effect)
    {
        if (!_main.IsKeyboardLightingEnabled)
            _main.IsKeyboardLightingEnabled = true;
        bool wasSoftware = MainViewModel.IsSoftwareEffectTag(_main.LightingEffectTag);
        _host.SelectEffect(effect.Id);
        if (effect.Id == "mode")
        {
            if (_main.IsPerKeyKeyboard)
            {
                var modeFollow = _main.LightingDeviceModes.FirstOrDefault(m => m.Value == PreySense.Rgb.ModeKeyLighting.FollowOperatingMode);
                bool modeChanged = modeFollow != null && !ReferenceEquals(_main.SelectedLightingDeviceMode, modeFollow);
                if (modeFollow != null)
                    _main.SelectedLightingDeviceMode = modeFollow;
                _main.SetLightingEffect("MODE");
                if (wasSoftware || !modeChanged)
                    _main.RequestDeviceLightingApply();
                return;
            }
            _main.SetLightingEffect("MODE");
            return;
        }
        if (_main.IsPerKeyKeyboard)
        {
            if (effect.IsHardwareEffect && !string.IsNullOrWhiteSpace(effect.HardwareTag)
                && int.TryParse(effect.HardwareTag.AsSpan(3), out int hwModeId))
            {
                var mode = _main.LightingDeviceModes.FirstOrDefault(m => m.Value == hwModeId);
                bool modeChanged = mode != null && !ReferenceEquals(_main.SelectedLightingDeviceMode, mode);
                if (mode != null)
                    _main.SelectedLightingDeviceMode = mode;
                _main.SetLightingEffect(effect.HardwareTag);
                if (wasSoftware || !modeChanged)
                    _main.RequestDeviceLightingApply();
                return;
            }
            if (effect.Id is "static" or "custom")
            {
                var direct = _main.LightingDeviceModes.FirstOrDefault(m => m.Value == -1);
                bool modeChanged = direct != null && !ReferenceEquals(_main.SelectedLightingDeviceMode, direct);
                if (direct != null)
                    _main.SelectedLightingDeviceMode = direct;
                _main.SetLightingEffect("HW:0");
                if (wasSoftware || !modeChanged)
                    _main.RequestDeviceLightingApply();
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
            _main.SetLightingEffect("HW:0");
            return;
        }

        _main.SetLightingEffect("RS:" + effect.Id);
    }

    private string MapMainStateToEffectId()
    {
        string tag = _main.LightingEffectTag ?? "MODE";
        if (tag.StartsWith("RS:", StringComparison.OrdinalIgnoreCase))
        {
            string id = tag[3..];
            return string.Equals(id, "custom", StringComparison.OrdinalIgnoreCase) ? "static" : id;
        }
        if (tag.StartsWith("DYN:", StringComparison.OrdinalIgnoreCase))
            return LegacyDynToEffectId(tag[4..], IsZoneKeyboard);

        if (_main.IsPerKeyKeyboard)
        {
            if (_main.IsModeKeyFollowMode) return "mode";
            if (_main.IsDirectLightingDeviceMode)
                return "static";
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
                "HW:0" => "static",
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

    private void RefreshOverlays(bool forceReset = false)
    {
        if (forceReset || OverlayEffects.Count == 0)
        {
            OverlayEffects.Clear();
            OverlayEffects.Add(new LightingEffectDescriptor("__NONE__", "None", LightingCategoryIds.Basic, LocalizationKey: "None"));
            foreach (var ov in _host.GetOverlayEffects(Topology))
                OverlayEffects.Add(ov);
        }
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
            if (!fx.MatchesSearch(query))
                continue;
            QuickEffects.Add(fx);
        }
    }
}
