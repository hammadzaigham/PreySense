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
    Generic = 3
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
    Off = 3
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
    int SpeedMax = 5)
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
        IsLegacyCoverEditorVisible || SelectedLightingDevice?.IsCoverLogo == true
            ? SecondaryDevicePreviewKind.CoverLogo
            : SelectedLightingDevice?.IsModeKey == true
                ? SecondaryDevicePreviewKind.TurboKey
                : SelectedLightingDevice?.IsLightBar == true
                    ? SecondaryDevicePreviewKind.LightBar
                    : SecondaryDevicePreviewKind.Generic;

    public string SecondaryDeviceTitle =>
        IsLegacyCoverEditorVisible
            ? (SelectedLightingDevice is { IsCoverLogo: true }
                ? LocalizationService.Get(SelectedLightingDevice.DisplayName)
                : LocalizationService.Get("Logo"))
            : SelectedLightingDevice is { } dev
                ? LocalizationService.Get(dev.DisplayName)
                : LocalizationService.Get("Lighting");

    public bool IsNeoCoverLogo =>
        AcerModel.IsNeoModel(_cachedFanIdentity?.Model ?? _hw?.GetFanReferenceIdentity().Model ?? AcerModel.ProductName);

    public bool ShowSecondaryBrightness =>
        SelectedSecondaryLightingMode?.Kind is SecondaryLightingModeKind.FollowMode or SecondaryLightingModeKind.DeviceMode;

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
        SelectedSecondaryLightingMode is { Kind: SecondaryLightingModeKind.DeviceMode, SupportsSpeed: true };

    public int SecondarySpeedMinimum =>
        IsLegacyCoverEditorVisible ? 1 : DeviceLightingSpeedMinimum;

    public int SecondarySpeedMaximum =>
        IsLegacyCoverEditorVisible ? 5 : DeviceLightingSpeedMaximum;

    public int SecondarySpeedLevel
    {
        get => IsLegacyCoverEditorVisible ? LogoAnimationSpeedLevel : DeviceLightingSpeedLevel;
        set
        {
            if (IsLegacyCoverEditorVisible)
                LogoAnimationSpeedLevel = value;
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

    public bool ShowSecondaryColorEditor =>
        SelectedSecondaryLightingMode is { Kind: SecondaryLightingModeKind.DeviceMode, SupportsColorFields: true }
        && !(ShowSecondaryRandomColors && DeviceLightingRandomColors)
        && (SecondaryPreviewEffect == SecondaryPreviewEffectKind.Static
            || (SecondaryPreviewEffect == SecondaryPreviewEffectKind.Breathing
                && SecondaryPreviewKind != SecondaryDevicePreviewKind.CoverLogo));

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
            if (mode is null || mode.Kind == SecondaryLightingModeKind.Off)
                return "#000000";

            if (mode.Kind == SecondaryLightingModeKind.FollowMode)
                return ModeKeyLighting.SharedColorFor(
                    ConfigurationService.Instance.GetCurrent().Lighting.PowerModeColors,
                    ActivePowerMode);

            if (mode.Kind == SecondaryLightingModeKind.SyncWithKeyboard)
            {
                if (string.Equals(_lightingEffectTag, "MODE", StringComparison.OrdinalIgnoreCase)
                    || string.Equals(_lightingEffectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase)
                    || (IsPerKeyKeyboard && IsModeKeyFollowMode))
                {
                    return ModeKeyLighting.SharedColorFor(
                        ConfigurationService.Instance.GetCurrent().Lighting.PowerModeColors,
                        ActivePowerMode);
                }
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
            if (mode is null || mode.Kind == SecondaryLightingModeKind.Off)
                return 0;

            if (mode.Kind == SecondaryLightingModeKind.FollowMode)
                return ModeLightingBrightness;

            if (mode.Kind == SecondaryLightingModeKind.SyncWithKeyboard)
            {
                bool kbdMode = string.Equals(_lightingEffectTag, "MODE", StringComparison.OrdinalIgnoreCase)
                    || string.Equals(_lightingEffectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase)
                    || (IsPerKeyKeyboard && IsModeKeyFollowMode);
                return kbdMode ? ModeLightingBrightness : (IsPerKeyKeyboard ? DeviceLightingBrightness : RgbBrightness);
            }

            return SecondaryBrightness;
        }
    }

    public SecondaryPreviewEffectKind SecondaryPreviewEffect
    {
        get
        {
            var mode = SelectedSecondaryLightingMode;
            if (mode is null || mode.Kind == SecondaryLightingModeKind.Off)
                return SecondaryPreviewEffectKind.Off;
            if (mode.Kind == SecondaryLightingModeKind.FollowMode)
                return SecondaryPreviewEffectKind.Static;
            if (mode.Kind == SecondaryLightingModeKind.SyncWithKeyboard)
            {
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

            if (rawName.Contains("Breathing", StringComparison.OrdinalIgnoreCase))
                return SecondaryPreviewEffectKind.Breathing;
            if (rawName.Contains("Neon", StringComparison.OrdinalIgnoreCase)
                || rawName.Contains("Rainbow", StringComparison.OrdinalIgnoreCase)
                || rawName.Contains("Color Cycle", StringComparison.OrdinalIgnoreCase))
                return SecondaryPreviewEffectKind.Neon;
            if (rawName.Contains("Static", StringComparison.OrdinalIgnoreCase)
                || rawName.Contains("Custom", StringComparison.OrdinalIgnoreCase))
                return SecondaryPreviewEffectKind.Static;
            if (mode.SupportsSpeed)
                return SecondaryPreviewEffectKind.Animated;
            return SecondaryPreviewEffectKind.Static;
        }
    }

    public double SecondaryPreviewSpeed
    {
        get
        {
            int pct = SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SyncWithKeyboard
                ? RgbSpeed
                : IsLegacyCoverEditorVisible ? CoverSpeed : DeviceLightingSpeed;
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
                SecondaryLightingModes.Add(new(SecondaryLightingModeKind.Off, 0, LocalizationService.Get("Off")));

                _selectedSecondaryLightingMode = IsCoverSyncWithKeyboard
                    ? SecondaryLightingModes.FirstOrDefault(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard)
                    : CoverLightingMode == 0
                        ? SecondaryLightingModes.FirstOrDefault(m => m.Kind == SecondaryLightingModeKind.Off)
                        : SecondaryLightingModes.FirstOrDefault(m => m.Kind != SecondaryLightingModeKind.SyncWithKeyboard && m.Value == CoverLightingMode)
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

                SecondaryLightingModes.Add(new(SecondaryLightingModeKind.Off, OffOptionValue, LocalizationService.Get("Off")));

                _selectedSecondaryLightingMode = !DeviceLightingEnabled
                    ? SecondaryLightingModes.FirstOrDefault(m => m.Kind == SecondaryLightingModeKind.Off)
                    : (CanDeviceSyncWithKeyboard && IsModeKeySyncWithKeyboard)
                        ? SecondaryLightingModes.FirstOrDefault(m => m.Kind == SecondaryLightingModeKind.SyncWithKeyboard)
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
                _loadingDeviceEditor = true;
                try { DeviceLightingEnabled = true; }
                finally { _loadingDeviceEditor = false; }
                IsModeKeySyncWithKeyboard = true;
                break;

            case SecondaryLightingModeKind.Off:
                _loadingDeviceEditor = true;
                try { IsModeKeySyncWithKeyboard = false; }
                finally { _loadingDeviceEditor = false; }
                DeviceLightingEnabled = false;
                break;

            case SecondaryLightingModeKind.FollowMode:
            case SecondaryLightingModeKind.DeviceMode:
                var target = LightingDeviceModes.FirstOrDefault(m => m.Value == option.Value);
                bool wasDeviceOff = !DeviceLightingEnabled;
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
        OnPropertyChanged(nameof(IsNeoCoverLogo));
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
        OnPropertyChanged(nameof(ShowSecondaryColorEditor));
        OnPropertyChanged(nameof(SecondaryColorHex));
        OnPropertyChanged(nameof(SecondaryPreviewColorHex));
        OnPropertyChanged(nameof(SecondaryPreviewBrightness));
        OnPropertyChanged(nameof(SecondaryPreviewEffect));
        OnPropertyChanged(nameof(SecondaryPreviewSpeed));
    }

    private static string LocalizeSecondaryModeName(string rawName) => rawName switch
    {
        "Mode" => LocalizationService.Get("Mode"),
        "Static" or "Static / individual keys" or "Custom colors" => LocalizationService.Get("Static"),
        "Breathing" => LocalizationService.Get("Breathing"),
        "Neon" => LocalizationService.Get("Neon"),
        "Off" => LocalizationService.Get("Off"),
        _ => Controls.Lighting.LocalLightingEditorHost.TitleCaseEffectName(rawName)
    };
}
