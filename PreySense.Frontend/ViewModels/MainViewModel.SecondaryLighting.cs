using System;
using System.Collections.ObjectModel;
using System.Linq;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Frontend.Services;
using PreySense.Rgb;

namespace PreySense.Frontend.ViewModels;

public enum SecondaryDevicePreviewKind
{
    TurboKey = 0,
    CoverLogo = 1,
    LightBar = 2,
    Generic = 3,
    BaseLogo = 4
}

public enum SecondaryPreviewEffectKind
{
    Off = 0,
    Static = 1,
    Breathing = 2,
    Neon = 3,
    Animated = 4
}

public enum SecondaryLightingModeKind
{
    FollowMode = 0,
    SyncWithKeyboard = 1,
    DeviceMode = 2,
    Off = 3,
    SoftwareEffect = 4
}

public sealed record SecondaryLightingModeOption(
    SecondaryLightingModeKind Kind,
    int Value,
    string Name,
    bool SupportsSpeed = false,
    bool SupportsColorFields = false,
    bool SupportsDirection = false,
    bool SupportsRandomColors = false,
    int SpeedMin = 1,
    int SpeedMax = 5,
    string? SoftwareEffectId = null,
    bool SupportsAutoColor = false,
    int ColorSlotCount = 1)
{
    public override string ToString() => Name;
}

public partial class MainViewModel
{
    private const int SyncWithKeyboardOptionValue = -3;
    private const int OffOptionValue = -4;

    private bool _rebuildingSecondaryModes;
    private SecondaryLightingModeOption? _selectedSecondaryLightingMode;
    private ObservableCollection<SecondaryLightingModeOption>? _secondaryLightingModes;

    public ObservableCollection<SecondaryLightingModeOption> SecondaryLightingModes => _secondaryLightingModes ??= new();

    public SecondaryLightingModeOption? SelectedSecondaryLightingMode
    {
        get => _selectedSecondaryLightingMode;
        set
        {
            if (ReferenceEquals(_selectedSecondaryLightingMode, value)) return;
            if (!SetProperty(ref _selectedSecondaryLightingMode, value)) return;
            if (!_rebuildingSecondaryModes && value is not null)
                ApplySecondaryModeOption(value);
            NotifySecondaryLightingState();
        }
    }

    public SecondaryDevicePreviewKind SecondaryPreviewKind =>
        SelectedLightingDevice is { IsBaseLogo: true }
            ? SecondaryDevicePreviewKind.BaseLogo
            : IsLegacyCoverEditorVisible || SelectedLightingDevice is { IsCoverLogo: true }
                ? SecondaryDevicePreviewKind.CoverLogo
                : SelectedLightingDevice?.IsModeKey == true
                    ? SecondaryDevicePreviewKind.TurboKey
                    : SelectedLightingDevice?.IsLightBar == true
                        ? SecondaryDevicePreviewKind.LightBar
                        : SecondaryDevicePreviewKind.Generic;

    public string SecondaryDeviceTitle =>
        IsLegacyCoverEditorVisible
            ? (SelectedLightingDevice is { IsCoverLogo: true } or { IsBaseLogo: true }
                ? LocalizationService.Get(SelectedLightingDevice.DisplayName)
                : LocalizationService.Get("Cover_Logo"))
            : SelectedLightingDevice is { } dev
                ? LocalizationService.Get(dev.DisplayName)
                : LocalizationService.Get("Lighting");

    private string? ResolveLightingHardwareModel() =>
        _cachedFanIdentity?.Model ?? _hw?.GetFanReferenceIdentity().Model ?? AcerModel.ProductName;

    public bool IsNeoCoverLogo =>
        AcerModel.IsNeoModel(ResolveLightingHardwareModel());

    public bool IsContinuousHeliosLightBar =>
        AcerModel.IsContinuousHeliosLightBarModel(ResolveLightingHardwareModel());

    public bool ShowSecondaryBrightness =>
        SelectedSecondaryLightingMode?.Kind is SecondaryLightingModeKind.FollowMode
            or SecondaryLightingModeKind.DeviceMode
            or SecondaryLightingModeKind.SoftwareEffect;

    public int SecondaryBrightness
    {
        get => SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.FollowMode
            ? ModeLightingBrightness
            : IsLegacyCoverEditorVisible
                ? CoverBrightness
                : DeviceLightingBrightness;
        set
        {
            if (SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.FollowMode)
            {
                int snapped = Math.Clamp((int)Math.Round(value / 5.0) * 5, 0, 100);
                ModeLightingBrightness = snapped;
            }
            else if (IsLegacyCoverEditorVisible)
            {
                int snapped = Math.Clamp((int)Math.Round(value / 5.0) * 5, 0, 100);
                CoverBrightness = snapped;
            }
            else
            {
                DeviceLightingBrightness = value;
            }
            OnPropertyChanged();
            NotifySecondaryLightingState();
        }
    }

    public bool ShowSecondarySpeed =>
        SelectedSecondaryLightingMode is { Kind: SecondaryLightingModeKind.DeviceMode or SecondaryLightingModeKind.SoftwareEffect, SupportsSpeed: true };

    public int SecondarySpeedMinimum =>
        IsLegacyCoverEditorVisible ? 1
        : SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SoftwareEffect ? 0
        : DeviceLightingSpeedMinimum;

    public int SecondarySpeedMaximum =>
        IsLegacyCoverEditorVisible ? 5
        : SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SoftwareEffect ? 100
        : DeviceLightingSpeedMaximum;

    public int SecondarySpeedLevel
    {
        get => IsLegacyCoverEditorVisible ? LogoAnimationSpeedLevel
            : SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SoftwareEffect ? DeviceLightingSpeed
            : DeviceLightingSpeedLevel;
        set
        {
            if (IsLegacyCoverEditorVisible)
                LogoAnimationSpeedLevel = value;
            else if (SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SoftwareEffect)
                DeviceLightingSpeed = value;
            else
                DeviceLightingSpeedLevel = value;
            OnPropertyChanged();
            NotifySecondaryLightingState();
        }
    }

    public bool ShowSecondaryDirection =>
        !IsLegacyCoverEditorVisible
        && SelectedSecondaryLightingMode is { Kind: SecondaryLightingModeKind.DeviceMode, SupportsDirection: true }
        && HasDeviceLightingDirection;

    public bool ShowSecondaryRandomColors =>
        !IsLegacyCoverEditorVisible
        && SelectedSecondaryLightingMode is { Kind: SecondaryLightingModeKind.DeviceMode, SupportsRandomColors: true }
        && HasDeviceLightingRandomColors;

    public bool ShowSecondarySyncAllLeds =>
        !IsLegacyCoverEditorVisible
        && SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.DeviceMode
        && ShowSyncAllBarLeds;

    public bool ShowSecondaryIndividualLedGrid =>
        !IsLegacyCoverEditorVisible
        && SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.DeviceMode
        && ShowIndividualLedGrid;

    public bool ShowSecondaryColorAutoToggle =>
        SelectedSecondaryLightingMode is { Kind: SecondaryLightingModeKind.SoftwareEffect, SupportsAutoColor: true };

    public bool ShowSecondaryPrimaryColor =>
        SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SoftwareEffect
            ? SelectedSecondaryLightingMode.ColorSlotCount >= 1
            : (SelectedSecondaryLightingMode is { Kind: SecondaryLightingModeKind.DeviceMode, SupportsColorFields: true }
                && SecondaryPreviewEffect != SecondaryPreviewEffectKind.Neon
                && !(SecondaryPreviewKind == SecondaryDevicePreviewKind.CoverLogo
                    && SelectedLightingDevice?.IsBaseLogo != true
                    && SecondaryPreviewEffect != SecondaryPreviewEffectKind.Static));

    public bool ShowSecondarySecondaryColor =>
        SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SoftwareEffect
        && SelectedSecondaryLightingMode.ColorSlotCount >= 2;

    public int SecondaryColorSlotCount =>
        SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SoftwareEffect
            ? SelectedSecondaryLightingMode.ColorSlotCount
            : (ShowSecondaryPrimaryColor ? 1 : 0);

    public bool ShowSecondaryColorEditor =>
        ShowSecondaryPrimaryColor || ShowSecondarySecondaryColor || ShowSecondaryColorAutoToggle;

    public bool ShowLightBarGradientAction =>
        !IsLegacyCoverEditorVisible
        && SelectedLightingDevice?.IsLightBar == true
        && SelectedSecondaryLightingMode is { Kind: SecondaryLightingModeKind.DeviceMode, Value: -1 }
        && LightingLedEditors.Count >= 2;

    private int _lastActiveCoverLightingMode = 1;

    public bool IsSecondaryLightingEnabled
    {
        get => IsLegacyCoverEditorVisible ? IsCoverLightingEnabled : DeviceLightingEnabled;
        set
        {
            if (IsLegacyCoverEditorVisible)
            {
                if (value)
                {
                    if (CoverLightingMode == 0)
                    {
                        IsCoverLightingEnabled = true;
                        CoverLightingMode = _lastActiveCoverLightingMode is > 0 and <= 4 ? _lastActiveCoverLightingMode : 1;
                    }
                    else
                    {
                        IsCoverLightingEnabled = true;
                        if (CoverLightingMode != 4 && CoverBrightness == 0)
                            CoverBrightness = 100;
                        ScheduleCoverLightingCommit();
                    }
                }
                else
                {
                    if (CoverLightingMode is > 0 and <= 4)
                        _lastActiveCoverLightingMode = CoverLightingMode;
                    IsCoverLightingEnabled = false;
                    CoverLightingMode = 0;
                }
            }
            else
            {
                if (value && DeviceLightingBrightness == 0 && SelectedSecondaryLightingMode?.Kind != SecondaryLightingModeKind.FollowMode)
                    DeviceLightingBrightness = 100;
                DeviceLightingEnabled = value;
            }
            OnPropertyChanged(nameof(IsSecondaryLightingEnabled));
            OnPropertyChanged(nameof(IsSecondaryLightingOff));
            NotifySecondaryLightingState();
        }
    }

    public bool IsSecondaryLightingOff
    {
        get => !IsSecondaryLightingEnabled;
        set => IsSecondaryLightingEnabled = !value;
    }

    internal string? ResolveSyncedKeyboardSoftwareEffectId()
    {
        if (!IsSoftwareEffectTag(_lightingEffectTag))
            return null;
        if (_lightingEffectTag.StartsWith("RS:", StringComparison.Ordinal))
        {
            string id = _lightingEffectTag[3..];
            return string.Equals(id, "custom", StringComparison.OrdinalIgnoreCase) ? "static" : id;
        }
        if (_lightingEffectTag.StartsWith("DYN:", StringComparison.Ordinal))
            return LightingEditorViewModel.LegacyDynToEffectId(_lightingEffectTag[4..], ShowLegacyLightingControls);
        return null;
    }

    public string? SecondaryPreviewSoftwareEffectId =>
        !IsSecondaryLightingEnabled
            ? null
            : SelectedSecondaryLightingMode?.Kind switch
            {
                SecondaryLightingModeKind.SoftwareEffect => SelectedSecondaryLightingMode.SoftwareEffectId,
                SecondaryLightingModeKind.SyncWithKeyboard when IsSoftwareEffectTag(_lightingEffectTag)
                    => ResolveSyncedKeyboardSoftwareEffectId(),
                _ => null
            };

    public string SecondaryPreviewColor2Hex =>
        SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SyncWithKeyboard
            ? SecondaryHexColor
            : SecondaryColor2Hex;

    public string SecondaryPreviewColor3Hex =>
        SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SyncWithKeyboard
            ? ThirdHexColor
            : SecondaryColor3Hex;

    public string SecondaryPreviewColor4Hex =>
        SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SyncWithKeyboard
            ? FourthHexColor
            : SecondaryColor4Hex;

    public bool SecondaryPreviewAutoColor =>
        SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SyncWithKeyboard
            ? IsLightingAutoColor
            : IsSecondaryAutoColor;

    public bool SecondaryPreviewUsesColor =>
        SelectedSecondaryLightingMode?.Kind != SecondaryLightingModeKind.DeviceMode
        || SelectedSecondaryLightingMode.SupportsColorFields;

    public void ApplyLightBarGradient()
    {
        if (LightingLedEditors.Count < 2)
            return;

        var start = Controls.Lighting.LightingRgb.ParseOrDefault(LightingLedEditors[0].ColorHex, Controls.Lighting.LightingRgb.PredatorTeal);
        var end = Controls.Lighting.LightingRgb.ParseOrDefault(LightingLedEditors[^1].ColorHex, Controls.Lighting.LightingRgb.SecondaryPink);
        if (start == end)
        {
            var alt = Controls.Lighting.LightingRgb.ParseOrDefault(SecondaryColor2Hex, Controls.Lighting.LightingRgb.SecondaryPink);
            end = alt != start ? alt : Controls.Lighting.LightingRgb.SecondaryPink;
        }

        _loadingDeviceEditor = true;
        try
        {
            SyncAllBarLeds = false;
            DeviceLightingIndividualColors = true;
            int last = LightingLedEditors.Count - 1;
            for (int i = 0; i <= last; i++)
            {
                double t = i / (double)last;
                LightingLedEditors[i].ColorHex = Controls.Lighting.LightingRgb.Lerp(start, end, t).ToHex();
            }
            if (SelectedLightingKey is { } selected)
                OnPropertyChanged(nameof(SecondaryColorHex));
        }
        finally
        {
            _loadingDeviceEditor = false;
        }
        NotifySecondaryLightingState();
        ScheduleDeviceLighting();
    }

    public string SecondaryColorHex
    {
        get
        {
            if (IsLegacyCoverEditorVisible)
                return CoverHexColor;
            if (ShowIndividualLightingEditors && SelectedLightingKey is not null)
                return SelectedLightingKey.ColorHex;
            return DeviceLightingColorHex;
        }
        set
        {
            string normalized = NormalizeHex(value);
            if (IsLegacyCoverEditorVisible)
            {
                CoverHexColor = normalized;
            }
            else if (ShowIndividualLightingEditors && SelectedLightingKey is not null)
            {
                SetSelectedLightingKeysColor(normalized);
            }
            else
            {
                DeviceLightingColorHex = normalized;
            }
            OnPropertyChanged();
            NotifySecondaryLightingState();
        }
    }

    public string SecondaryPreviewColorHex
    {
        get
        {
            var mode = SelectedSecondaryLightingMode;
            if (!IsSecondaryLightingEnabled || mode is null || mode.Kind == SecondaryLightingModeKind.Off)
                return "#000000";

            if (mode.Kind == SecondaryLightingModeKind.FollowMode)
                return ModeKeyLighting.SharedColorFor(
                    ConfigurationService.Instance.GetCurrent().Lighting.PowerModeColors,
                    ActivePowerMode);

            if (mode.Kind == SecondaryLightingModeKind.SyncWithKeyboard)
            {
                if (!IsKeyboardLightingEnabled)
                    return "#000000";
                if (string.Equals(_lightingEffectTag, "MODE", StringComparison.OrdinalIgnoreCase)
                    || string.Equals(_lightingEffectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase)
                    || (IsPerKeyKeyboard && IsModeKeyFollowMode))
                {
                    return ModeKeyLighting.SharedColorFor(
                        ConfigurationService.Instance.GetCurrent().Lighting.PowerModeColors,
                        ActivePowerMode);
                }
                if (IsSoftwareEffectTag(_lightingEffectTag) && SecondaryPreviewEffect == SecondaryPreviewEffectKind.Animated)
                    return SelectedHexColor;
                return UsesAveragedCoverColor() ? AverageZoneHexColor() : SelectedHexColor;
            }

            return SecondaryColorHex;
        }
    }

    public int SecondaryPreviewBrightness
    {
        get
        {
            var mode = SelectedSecondaryLightingMode;
            if (!IsSecondaryLightingEnabled || mode is null || mode.Kind == SecondaryLightingModeKind.Off)
                return 0;

            if (mode.Kind == SecondaryLightingModeKind.FollowMode)
                return ModeLightingBrightness;

            if (mode.Kind == SecondaryLightingModeKind.SyncWithKeyboard)
            {
                if (!IsKeyboardLightingEnabled)
                    return 0;
                bool kbdMode = string.Equals(_lightingEffectTag, "MODE", StringComparison.OrdinalIgnoreCase)
                    || string.Equals(_lightingEffectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase)
                    || (IsPerKeyKeyboard && IsModeKeyFollowMode);
                return kbdMode ? ModeLightingBrightness : (IsPerKeyKeyboard ? DeviceLightingBrightness : RgbBrightness);
            }

            return SecondaryBrightness;
        }
    }

    private static readonly LightingModeInfo[] LegacyCoverPreviewModes =
    [
        new(ModeKeyLighting.FollowOperatingMode, "Mode"),
        new(1, "Static"),
        new(2, "Breathing", SupportsSpeed: true, SpeedMinimum: 1, SpeedMaximum: 5),
        new(3, "Neon", SupportsSpeed: true, SpeedMinimum: 1, SpeedMaximum: 5)
    ];

    private static SecondaryPreviewEffectKind PreviewEffectFromMode(string? rawName, bool supportsSpeed)
    {
        if (string.IsNullOrWhiteSpace(rawName))
            return supportsSpeed ? SecondaryPreviewEffectKind.Animated : SecondaryPreviewEffectKind.Static;
        if (rawName.Contains("Breathing", StringComparison.OrdinalIgnoreCase))
            return SecondaryPreviewEffectKind.Breathing;
        if (rawName.Contains("Neon", StringComparison.OrdinalIgnoreCase)
            || rawName.Contains("Rainbow", StringComparison.OrdinalIgnoreCase)
            || rawName.Contains("Color Cycle", StringComparison.OrdinalIgnoreCase))
            return SecondaryPreviewEffectKind.Neon;
        if (rawName.Contains("Static", StringComparison.OrdinalIgnoreCase)
            || rawName.Contains("Custom", StringComparison.OrdinalIgnoreCase)
            || string.Equals(rawName, "Mode", StringComparison.OrdinalIgnoreCase))
            return SecondaryPreviewEffectKind.Static;
        return supportsSpeed ? SecondaryPreviewEffectKind.Animated : SecondaryPreviewEffectKind.Static;
    }

    public SecondaryPreviewEffectKind SecondaryPreviewEffect
    {
        get
        {
            var mode = SelectedSecondaryLightingMode;
            if (!IsSecondaryLightingEnabled || mode is null || mode.Kind == SecondaryLightingModeKind.Off)
                return SecondaryPreviewEffectKind.Off;
            if (mode.Kind == SecondaryLightingModeKind.FollowMode)
                return SecondaryPreviewEffectKind.Static;
            if (mode.Kind == SecondaryLightingModeKind.SyncWithKeyboard)
            {
                if (IsSoftwareEffectTag(_lightingEffectTag))
                {
                    string? effectId = ResolveSyncedKeyboardSoftwareEffectId();
                    return string.IsNullOrWhiteSpace(effectId)
                        || string.Equals(effectId, "static", StringComparison.OrdinalIgnoreCase)
                        ? SecondaryPreviewEffectKind.Static
                        : SecondaryPreviewEffectKind.Animated;
                }

                var perKeyKbd = LightingDevices?.FirstOrDefault(d => d.Kind == "Keyboard" && d.HasNamedKeys);
                var targetModes = IsLegacyCoverEditorVisible
                    ? (IReadOnlyList<LightingModeInfo>)LegacyCoverPreviewModes
                    : LightingDeviceModes;
                var resolved = ResolveSyncedTargetMode(targetModes, _lightingEffectTag, perKeyKbd?.Modes);
                if (resolved is not null)
                    return PreviewEffectFromMode(resolved.Name, resolved.SupportsSpeed);

                return SyncedModeKeyModeFromKeyboardEffect(_lightingEffectTag) switch
                {
                    4 => SecondaryPreviewEffectKind.Breathing,
                    5 => SecondaryPreviewEffectKind.Neon,
                    _ => SecondaryPreviewEffectKind.Static
                };
            }

            string rawName = IsLegacyCoverEditorVisible
                ? mode.Value switch { 2 => "Breathing", 3 => "Neon", _ => "Static" }
                : SelectedLightingDeviceMode?.Name ?? mode.Name;

            if (mode.Kind == SecondaryLightingModeKind.SoftwareEffect)
                return SecondaryPreviewEffectKind.Animated;

            return PreviewEffectFromMode(rawName, mode.SupportsSpeed);
        }
    }

    public double SecondaryPreviewSpeed
    {
        get
        {
            int pct = SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SyncWithKeyboard
                ? RgbSpeed
                : IsLegacyCoverEditorVisible ? CoverSpeed : DeviceLightingSpeed;
            if (SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SoftwareEffect
                || (SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SyncWithKeyboard && IsSoftwareEffectTag(_lightingEffectTag)))
                return Math.Clamp(0.2 + (pct / 100.0) * 2.8, 0.1, 4.0);
            return Math.Clamp(0.4 + (pct / 100.0) * 2.2, 0.25, 3.0);
        }
    }

    internal void RebuildSecondaryLightingModes()
    {
        _rebuildingSecondaryModes = true;
        try
        {
            SecondaryLightingModes.Clear();

            if (IsLegacyCoverEditorVisible)
            {
                SecondaryLightingModes.Add(new(SecondaryLightingModeKind.FollowMode, 4, LocalizationService.Get("Mode")));
                SecondaryLightingModes.Add(new(SecondaryLightingModeKind.SyncWithKeyboard, SyncWithKeyboardOptionValue, LocalizationService.Get("Sync_With_Keyboard")));
                SecondaryLightingModes.Add(new(SecondaryLightingModeKind.DeviceMode, 1, LocalizationService.Get("Static"), SupportsSpeed: false, SupportsColorFields: true));
                SecondaryLightingModes.Add(new(SecondaryLightingModeKind.DeviceMode, 2, LocalizationService.Get("Breathing"), SupportsSpeed: true, SupportsColorFields: false, SpeedMin: 1, SpeedMax: 5));
                SecondaryLightingModes.Add(new(SecondaryLightingModeKind.DeviceMode, 3, LocalizationService.Get("Neon"), SupportsSpeed: true, SupportsColorFields: false, SpeedMin: 1, SpeedMax: 5));

                int coverTargetMode = CoverLightingMode != 0 ? CoverLightingMode : _lastActiveCoverLightingMode;
                _selectedSecondaryLightingMode = IsCoverSyncWithKeyboard
                    ? SecondaryLightingModes.FirstOrDefault(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard)
                    : SecondaryLightingModes.FirstOrDefault(m => m.Kind != SecondaryLightingModeKind.SyncWithKeyboard && m.Value == coverTargetMode)
                      ?? SecondaryLightingModes.FirstOrDefault(m => m.Value == 1)
                      ?? SecondaryLightingModes.FirstOrDefault();
            }
            else if (SelectedLightingDevice is { } device && !IsPerKeyKeyboard)
            {
                if (LightingDeviceModes is null)
                    return;

                var follow = LightingDeviceModes.FirstOrDefault(m => ModeKeyLighting.IsFollowMode(m.Value));
                if (follow is not null)
                    SecondaryLightingModes.Add(new(SecondaryLightingModeKind.FollowMode, follow.Value, LocalizationService.Get("Mode")));

                if (CanDeviceSyncWithKeyboard)
                    SecondaryLightingModes.Add(new(SecondaryLightingModeKind.SyncWithKeyboard, SyncWithKeyboardOptionValue, LocalizationService.Get("Sync_With_Keyboard")));

                foreach (var mode in LightingDeviceModes)
                {
                    if (ModeKeyLighting.IsFollowMode(mode.Value)) continue;
                    SecondaryLightingModes.Add(new(
                        SecondaryLightingModeKind.DeviceMode,
                        mode.Value,
                        LocalizeSecondaryModeName(mode.Name),
                        SupportsSpeed: mode.SupportsSpeed,
                        SupportsColorFields: mode.SupportsColorFields,
                        SupportsDirection: mode.SupportsDirection,
                        SupportsRandomColors: mode.SupportsRandomColors,
                        SpeedMin: mode.SpeedMinimum,
                        SpeedMax: mode.SpeedMaximum));
                }

                if (device.IsLightBar)
                {
                    foreach (var fx in Controls.Lighting.LocalLightingEditorHost.GetDynamicBarEffects())
                    {
                        SecondaryLightingModes.Add(new(
                            SecondaryLightingModeKind.SoftwareEffect,
                            -100,
                            fx.LocalizedName,
                            SupportsSpeed: fx.SupportsSpeed,
                            SupportsColorFields: fx.ColorCount > 0,
                            SpeedMin: 0,
                            SpeedMax: 100,
                            SoftwareEffectId: fx.Id,
                            SupportsAutoColor: fx.SupportsAutoColor,
                            ColorSlotCount: fx.ColorCount));
                    }
                }

                _selectedSecondaryLightingMode = (CanDeviceSyncWithKeyboard && IsModeKeySyncWithKeyboard)
                    ? SecondaryLightingModes.FirstOrDefault(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard)
                    : !string.IsNullOrWhiteSpace(_activeSecondarySoftwareEffectId)
                        ? SecondaryLightingModes.FirstOrDefault(m => m.Kind == SecondaryLightingModeKind.SoftwareEffect
                            && string.Equals(m.SoftwareEffectId, _activeSecondarySoftwareEffectId, StringComparison.OrdinalIgnoreCase))
                          ?? SecondaryLightingModes.FirstOrDefault(m =>
                              m.Kind is SecondaryLightingModeKind.FollowMode or SecondaryLightingModeKind.DeviceMode
                              && m.Value == SelectedLightingDeviceMode?.Value)
                        : SecondaryLightingModes.FirstOrDefault(m =>
                            m.Kind is SecondaryLightingModeKind.FollowMode or SecondaryLightingModeKind.DeviceMode
                            && m.Value == SelectedLightingDeviceMode?.Value)
                          ?? SecondaryLightingModes.FirstOrDefault();
            }
            else
            {
                _selectedSecondaryLightingMode = null;
            }

            OnPropertyChanged(nameof(SelectedSecondaryLightingMode));
            NotifySecondaryLightingState();
        }
        finally
        {
            _rebuildingSecondaryModes = false;
        }
    }

    private void ApplySecondaryModeOption(SecondaryLightingModeOption option)
    {
        if (IsLegacyCoverEditorVisible)
        {
            switch (option.Kind)
            {
                case SecondaryLightingModeKind.SyncWithKeyboard:
                    IsCoverSyncWithKeyboard = true;
                    break;
                case SecondaryLightingModeKind.Off:
                    IsCoverSyncWithKeyboard = false;
                    CoverLightingMode = 0;
                    IsCoverLightingEnabled = false;
                    break;
                case SecondaryLightingModeKind.FollowMode:
                    IsCoverSyncWithKeyboard = false;
                    IsCoverLightingEnabled = true;
                    CoverLightingMode = 4;
                    break;
                case SecondaryLightingModeKind.DeviceMode:
                    bool wasCoverOff = CoverLightingMode == 0;
                    IsCoverSyncWithKeyboard = false;
                    IsCoverLightingEnabled = true;
                    if (wasCoverOff && CoverBrightness == 0)
                        CoverBrightness = 100;
                    CoverLightingMode = option.Value;
                    break;
            }
            return;
        }

        if (SelectedLightingDevice is null) return;

        switch (option.Kind)
        {
            case SecondaryLightingModeKind.SyncWithKeyboard:
                _activeSecondarySoftwareEffectId = null;
                _loadingDeviceEditor = true;
                try { DeviceLightingEnabled = true; }
                finally { _loadingDeviceEditor = false; }
                IsModeKeySyncWithKeyboard = true;
                break;

            case SecondaryLightingModeKind.Off:
                _activeSecondarySoftwareEffectId = null;
                _loadingDeviceEditor = true;
                try { IsModeKeySyncWithKeyboard = false; }
                finally { _loadingDeviceEditor = false; }
                DeviceLightingEnabled = false;
                break;

            case SecondaryLightingModeKind.SoftwareEffect:
                bool wasBarOff = !DeviceLightingEnabled;
                _activeSecondarySoftwareEffectId = option.SoftwareEffectId;
                _loadingDeviceEditor = true;
                try
                {
                    IsModeKeySyncWithKeyboard = false;
                    DeviceLightingEnabled = true;
                    if (wasBarOff && DeviceLightingBrightness == 0)
                        DeviceLightingBrightness = 100;
                }
                finally { _loadingDeviceEditor = false; }
                ScheduleDeviceLighting();
                break;

            case SecondaryLightingModeKind.FollowMode:
            case SecondaryLightingModeKind.DeviceMode:
                var target = LightingDeviceModes.FirstOrDefault(m => m.Value == option.Value);
                bool wasDeviceOff = !DeviceLightingEnabled;
                _activeSecondarySoftwareEffectId = null;
                _loadingDeviceEditor = true;
                try
                {
                    IsModeKeySyncWithKeyboard = false;
                    DeviceLightingEnabled = true;
                    if (wasDeviceOff && option.Kind == SecondaryLightingModeKind.DeviceMode && DeviceLightingBrightness == 0)
                        DeviceLightingBrightness = 100;
                    if (target is not null)
                        SelectedLightingDeviceMode = target;
                }
                finally { _loadingDeviceEditor = false; }
                ScheduleDeviceLighting();
                if (_hw is ProductionHardwareService prod)
                    prod.SyncAuxiliarySinkConfigs(ConfigurationService.Instance.GetCurrent().Lighting);
                break;
        }
    }

    internal void NotifySecondaryLightingState()
    {
        OnPropertyChanged(nameof(SecondaryPreviewKind));
        OnPropertyChanged(nameof(IsSecondaryLightingEnabled));
        OnPropertyChanged(nameof(IsSecondaryLightingOff));
        OnPropertyChanged(nameof(IsNeoCoverLogo));
        OnPropertyChanged(nameof(IsContinuousHeliosLightBar));
        OnPropertyChanged(nameof(SecondaryDeviceTitle));
        OnPropertyChanged(nameof(ShowSecondaryBrightness));
        OnPropertyChanged(nameof(SecondaryBrightness));
        OnPropertyChanged(nameof(ShowSecondarySpeed));
        OnPropertyChanged(nameof(SecondarySpeedMinimum));
        OnPropertyChanged(nameof(SecondarySpeedMaximum));
        OnPropertyChanged(nameof(SecondarySpeedLevel));
        OnPropertyChanged(nameof(ShowSecondaryDirection));
        OnPropertyChanged(nameof(ShowSecondaryRandomColors));
        OnPropertyChanged(nameof(ShowSecondarySyncAllLeds));
        OnPropertyChanged(nameof(ShowSecondaryIndividualLedGrid));
        OnPropertyChanged(nameof(ShowLightBarGradientAction));
        OnPropertyChanged(nameof(ShowSecondaryColorAutoToggle));
        OnPropertyChanged(nameof(ShowSecondaryPrimaryColor));
        OnPropertyChanged(nameof(ShowSecondarySecondaryColor));
        OnPropertyChanged(nameof(SecondaryColorSlotCount));
        OnPropertyChanged(nameof(ShowSecondaryColorEditor));
        OnPropertyChanged(nameof(SecondaryColorHex));
        OnPropertyChanged(nameof(SecondaryColor2Hex));
        OnPropertyChanged(nameof(SecondaryColor3Hex));
        OnPropertyChanged(nameof(SecondaryColor4Hex));
        OnPropertyChanged(nameof(SecondaryPreviewColorHex));
        OnPropertyChanged(nameof(SecondaryPreviewColor2Hex));
        OnPropertyChanged(nameof(SecondaryPreviewColor3Hex));
        OnPropertyChanged(nameof(SecondaryPreviewColor4Hex));
        OnPropertyChanged(nameof(SecondaryPreviewBrightness));
        OnPropertyChanged(nameof(SecondaryPreviewEffect));
        OnPropertyChanged(nameof(SecondaryPreviewSpeed));
        OnPropertyChanged(nameof(SecondaryPreviewSoftwareEffectId));
        OnPropertyChanged(nameof(SecondaryPreviewAutoColor));
        OnPropertyChanged(nameof(SecondaryPreviewUsesColor));
    }

    internal static string LocalizeSecondaryModeName(string rawName)
    {
        string trimmed = (rawName ?? string.Empty).Trim();
        if (trimmed.Length == 0)
            return string.Empty;

        return trimmed.ToUpperInvariant() switch
        {
            "MODE" => LocalizationService.Get("Mode"),
            "STATIC" or "STATIC / INDIVIDUAL KEYS" or "CUSTOM COLORS" => LocalizationService.Get("Static"),
            "BREATHING" => LocalizationService.Get("Breathing"),
            "NEON" => LocalizationService.Get("Neon"),
            "COLOR CYCLE" => LocalizationService.Get("Rainbow_Cycle"),
            "OFF" => LocalizationService.Get("Off"),
            "RIPPLE" => LocalizationService.Get("Ripple"),
            "ZOOM" => LocalizationService.Get("Zoom"),
            "WAVE" => LocalizationService.Get("Lighting_Mode_Wave"),
            "SHIFTING" => LocalizationService.Get("Lighting_Mode_Shifting"),
            "METEOR" => LocalizationService.Get("Lighting_Mode_Meteor"),
            "TWINKLING" => LocalizationService.Get("Lighting_Mode_Twinkling"),
            "FLASH" => LocalizationService.Get("Lighting_Mode_Flash"),
            "RAINBOW" => LocalizationService.Get("Lighting_Mode_Rainbow"),
            "SPECTRUM" => LocalizationService.Get("Lighting_Mode_Spectrum"),
            "MUSIC" => LocalizationService.Get("Lighting_Mode_Music"),
            "DIRECT" => LocalizationService.Get("Lighting_Mode_Direct"),
            "SNAKE" => LocalizationService.Get("Lighting_Mode_Snake"),
            "DISCO" => LocalizationService.Get("Lighting_Mode_Disco"),
            "SCANNER" => LocalizationService.Get("Lighting_Mode_Scanner"),
            "STROBE" => LocalizationService.Get("Lighting_Mode_Strobe"),
            "RAINDROP" or "RAIN DROP" => LocalizationService.Get("Lighting_Mode_Raindrop"),
            "LIGHTNING" => LocalizationService.Get("Lighting_Mode_Lightning"),
            "SPOT" => LocalizationService.Get("Lighting_Mode_Spot"),
            "STAR" => LocalizationService.Get("Lighting_Mode_Star"),
            "FIREBALL" => LocalizationService.Get("Lighting_Mode_Fireball"),
            "SNOW" => LocalizationService.Get("Lighting_Mode_Snow"),
            "HEARTBEAT" => LocalizationService.Get("Lighting_Mode_Heartbeat"),
            "DAZZLING" => LocalizationService.Get("Lighting_Mode_Dazzling"),
            "MATRIX" => LocalizationService.Get("Lighting_Mode_Matrix"),
            "SWIPING" => LocalizationService.Get("Lighting_Mode_Swiping"),
            "RACING" => LocalizationService.Get("Lighting_Mode_Racing"),
            "SPROUTING" => LocalizationService.Get("Lighting_Mode_Sprouting"),
            "PINGPONG" or "PING-PONG" => LocalizationService.Get("Lighting_Mode_PingPong"),
            "ROWWAVE" or "ROW WAVE" => LocalizationService.Get("Lighting_Mode_RowWave"),
            "LIGHT SHOW" or "LIGHT_SHOW" => LocalizationService.Get("Lighting_Mode_LightShow"),
            "SNAKE_RAINROW" or "SNAKE_RAINBOW" or "SNAKE RAINBOW" => LocalizationService.Get("Lighting_Mode_SnakeRainbow"),
            "STACK" => LocalizationService.Get("Lighting_Mode_Stack"),
            "MOTION_POINT" or "MOTION POINT" => LocalizationService.Get("Lighting_Mode_MotionPoint"),
            "ZOOM_IN" or "ZOOM IN" => LocalizationService.Get("Lighting_Mode_ZoomIn"),
            _ => FormatSecondaryModeFallback(trimmed)
        };
    }

    private static string FormatSecondaryModeFallback(string rawName)
    {
        string normalized = rawName.Replace('_', ' ').Trim();
        if (normalized.Length == 0)
            return string.Empty;

        var chars = normalized.ToCharArray();
        bool capitalizeNext = true;
        for (int i = 0; i < chars.Length; i++)
        {
            char c = chars[i];
            if (char.IsLetter(c))
            {
                chars[i] = capitalizeNext ? char.ToUpperInvariant(c) : char.ToLowerInvariant(c);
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
}
