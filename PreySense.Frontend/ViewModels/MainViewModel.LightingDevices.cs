using System;
using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Linq;
using System.Text.Json;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;
using PreySense.Rgb;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    public ObservableCollection<LightingDeviceInfo> LightingDevices { get; } = new();
    public ObservableCollection<LightingModeInfo> LightingDeviceModes { get; } = new();
    public ObservableCollection<LightingLedEditor> LightingLedEditors { get; } = new();
    public ObservableCollection<LightingLedEditor> SelectedLightingKeys { get; } = new();
    private UiDebouncer? _deviceLightingDebouncer;
    private bool _loadingDeviceEditor, _propagatingKeyColor, _deviceLightingEditPending;
    private readonly bool _autoDeviceLightingEnabled = true;

    private void ScheduleDeviceLighting()
    {
        if (!_autoDeviceLightingEnabled || _loadingDeviceEditor || _disposed || SelectedLightingDevice == null) return;
        NoteUserLightingSelectionChanged();
        _deviceLightingEditPending = true;
        _deviceLightingDebouncer ??= new(TimeSpan.FromMilliseconds(80));
        _deviceLightingDebouncer.Debounce(() => { _deviceLightingEditPending = false; _ = ApplySelectedLightingDeviceAsync(); });
    }

    internal void RequestDeviceLightingApply() => ScheduleDeviceLighting();

    private void OnLightingLedColorEdited(object? sender, PropertyChangedEventArgs e)
    {
        if (_loadingDeviceEditor || _propagatingKeyColor || e.PropertyName != nameof(LightingLedEditor.ColorHex)) return;
        if (SyncAllBarLeds && ShowSyncAllBarLeds && sender is LightingLedEditor changed)
            SynchronizeBarLeds(changed.ColorHex);
        if (ReferenceEquals(sender, SelectedLightingKey) && SelectedLightingKeys?.Count > 1)
        {
            _propagatingKeyColor = true;
            try { foreach (var key in SelectedLightingKeys) key.ColorHex = SelectedLightingKey!.ColorHex; }
            finally { _propagatingKeyColor = false; }
        }
        NotifySecondaryLightingState();
        ScheduleDeviceLighting();
    }

    private void ClearLightingLedEditors()
    {
        foreach (var key in LightingLedEditors) key.PropertyChanged -= OnLightingLedColorEdited;
        SelectedLightingKeys?.Clear();
        LightingLedEditors.Clear();
    }

    internal void SetSelectedLightingKeysColor(string color)
    {
        bool changed = false;
        _propagatingKeyColor = true;
        try
        {
            IEnumerable<LightingLedEditor> keys = SyncAllBarLeds && ShowSyncAllBarLeds ? LightingLedEditors
                : SelectedLightingKeys is { Count: > 0 } ? SelectedLightingKeys
                : SelectedLightingKey is { } single ? [single] : Array.Empty<LightingLedEditor>();
            foreach (var key in keys)
            {
                if (key.ColorHex == color) continue;
                key.ColorHex = color; changed = true;
            }
        }
        finally { _propagatingKeyColor = false; }
        if (changed)
        {
            NotifySecondaryLightingState();
            ScheduleDeviceLighting();
        }
    }
    private LightingDeviceInfo? _selectedLightingDevice;
    public LightingDeviceInfo? SelectedLightingDevice
    {
        get => _selectedLightingDevice;
        set
        {
            if (ReferenceEquals(_selectedLightingDevice, value)) return;
            if (_deviceLightingEditPending && !_loadingDeviceEditor) _ = FlushExtendedLightingEditsAsync();
            if (!SetProperty(ref _selectedLightingDevice, value)) return;
            SyncLightingTabFromSelectedDevice();
            NotifyLightingEditorVisibility();
            LoadSelectedLightingDevice();
        }
    }

    private void SyncLightingTabFromSelectedDevice()
    {
        if (SelectedLightingDevice == null) return;
        if (SelectedLightingDevice.Kind.Equals("Keyboard", StringComparison.OrdinalIgnoreCase))
            SelectedLightingTab = 0;
        else if (SelectedLightingDevice.IsCoverLogo)
            SelectedLightingTab = 1;
    }

    private void NotifyLightingEditorVisibility()
    {
        OnPropertyChanged(nameof(ShowLightingDeviceTabs));
        OnPropertyChanged(nameof(ShowLegacyTargetTabs));
        OnPropertyChanged(nameof(IsLogoLightingDevice));
        OnPropertyChanged(nameof(IsLegacyKeyboardEditorVisible));
        OnPropertyChanged(nameof(IsLegacyCoverEditorVisible));
        OnPropertyChanged(nameof(IsDeviceLightingEditorVisible));
        OnPropertyChanged(nameof(IsUnifiedKeyboardEditorVisible));
        OnPropertyChanged(nameof(IsAuxiliaryDeviceEditorVisible));
        OnPropertyChanged(nameof(IsSecondaryDeviceEditorVisible));
        OnPropertyChanged(nameof(IsWideLightingWindow));
        OnPropertyChanged(nameof(PreviewKeyboardZoneCount));
        OnPropertyChanged(nameof(PreviewKeyboardLeds));
        OnPropertyChanged(nameof(HasKeyboardNumpad));
        OnPropertyChanged(nameof(ShowBacklightTimeout));
        OnPropertyChanged(nameof(DeviceLightingBrightnessStep));
        OnPropertyChanged(nameof(LightingDeviceTabColumns));
        OnPropertyChanged(nameof(ShowDeviceIndividualColors));
        OnPropertyChanged(nameof(ShowDeviceColorFields));
        OnPropertyChanged(nameof(ShowDeviceColorWheel));
        OnPropertyChanged(nameof(IsModeKeyFollowMode));
        OnPropertyChanged(nameof(IsModeKeyLightingDevice));
        OnPropertyChanged(nameof(ShowModeKeyIndependentControls));
        OnPropertyChanged(nameof(ShowSyncAllBarLeds));
        RebuildSecondaryLightingModes();
    }

    private LightingModeInfo? _selectedLightingDeviceMode;
    public LightingModeInfo? SelectedLightingDeviceMode
    {
        get => _selectedLightingDeviceMode;
        set
        {
            if (!SetProperty(ref _selectedLightingDeviceMode, value)) return;
            _deviceLightingNativeSpeed = null;
            _updatingDeviceSpeedRange = true;
            try
            {
                OnPropertyChanged(nameof(DeviceLightingSpeedMinimum));
                OnPropertyChanged(nameof(DeviceLightingSpeedMaximum));
                OnPropertyChanged(nameof(DeviceLightingSpeedLevel));
            }
            finally { _updatingDeviceSpeedRange = false; }
            if (value?.Value == -1)
            {
                DeviceLightingIndividualColors = true;
                if (SelectedLightingKey == null) SelectedLightingKey = LightingLedEditors.FirstOrDefault();
            }
            OnPropertyChanged(nameof(IsDirectLightingDeviceMode));
            OnPropertyChanged(nameof(ShowIndividualLightingEditors));
            OnPropertyChanged(nameof(ShowDeviceIndividualColors));
            OnPropertyChanged(nameof(ShowKeyboardLayout));
            OnPropertyChanged(nameof(ShowIndividualLedGrid));
            OnPropertyChanged(nameof(ShowSyncAllBarLeds));
            OnPropertyChanged(nameof(ShowDeviceColorFields));
            OnPropertyChanged(nameof(ShowDeviceColorWheel));
            OnPropertyChanged(nameof(IsModeKeyFollowMode));
            OnPropertyChanged(nameof(ShowModeKeyIndependentControls));
            OnPropertyChanged(nameof(HasDeviceLightingSpeed));
            OnPropertyChanged(nameof(HasDeviceLightingRandomColors));
            OnPropertyChanged(nameof(DeviceLightingDirections));
            OnPropertyChanged(nameof(HasDeviceLightingDirection));
            _deviceLightingDirection = value?.ResolveDirection(null) ?? 0;
            OnPropertyChanged(nameof(DeviceLightingDirection));
            // Preserve independent mode selection while synced.
            if (!_loadingDeviceEditor && IsModeKeySyncWithKeyboard)
            {
                IsModeKeySyncWithKeyboard = false;
                return;
            }
            NotifySecondaryLightingState();
            ScheduleDeviceLighting();
        }
    }
    public bool HasDeviceLightingSpeed =>
        !IsModeKeySyncWithKeyboard && SelectedLightingDeviceMode?.SupportsSpeed == true;
    public bool HasDeviceLightingRandomColors =>
        !IsModeKeySyncWithKeyboard && SelectedLightingDeviceMode?.SupportsRandomColors == true;
    public IReadOnlyList<LightingDirectionInfo> DeviceLightingDirections => SelectedLightingDeviceMode?.Directions ?? [];
    public bool HasDeviceLightingDirection => !IsModeKeySyncWithKeyboard && SelectedLightingDeviceMode?.SupportsDirection == true;
    private int _deviceLightingDirection;
    public int DeviceLightingDirection
    {
        get => _deviceLightingDirection;
        set
        {
            int selected = SelectedLightingDeviceMode?.ResolveDirection(value) ?? 0;
            if (SetProperty(ref _deviceLightingDirection, selected))
            {
                NotifySecondaryLightingState();
                ScheduleDeviceLighting();
            }
        }
    }
    private bool _deviceLightingRandomColors;
    public bool DeviceLightingRandomColors
    {
        get => _deviceLightingRandomColors;
        set
        {
            if (SetProperty(ref _deviceLightingRandomColors, value))
            {
                _lightingStudio?.NotifyAutoColorChanged();
                NotifySecondaryLightingState();
                ScheduleDeviceLighting();
            }
        }
    }
    private bool _deviceLightingEnabled = true;
    public bool DeviceLightingEnabled
    {
        get => _deviceLightingEnabled;
        set
        {
            if (!SetProperty(ref _deviceLightingEnabled, value)) return;
            NotifySecondaryLightingState();
            ScheduleDeviceLighting();
        }
    }
    public bool IsDirectLightingDeviceMode => SelectedLightingDeviceMode?.Value == -1;
    // Direct/custom modes edit LEDs directly; hardware Static already covers a single shared color.
    public bool ShowIndividualLightingEditors => IsDirectLightingDeviceMode;
    public bool ShowDeviceIndividualColors =>
        IsDirectLightingDeviceMode && (SelectedLightingDevice?.Leds.Count ?? 0) > 1;
    public bool IsPerKeyKeyboard => SelectedLightingDevice?.EditorKind == LightingEditorKind.PerKeyKeyboard;
    public bool ShowLegacyLightingControls => !LightingDevices.Any(d => d.EditorKind == LightingEditorKind.PerKeyKeyboard);
    public bool ShowLightingDeviceTabs => HasLightingDevices;
    public int LightingDeviceTabColumns => Math.Max(1, LightingDevices.Count);
    public bool ShowLegacyTargetTabs => !HasLightingDevices && HasCoverLighting;
    public bool IsLogoLightingDevice => SelectedLightingDevice?.IsCoverLogo == true;
    public bool IsLegacyKeyboardEditorVisible =>
        (!HasLightingDevices && IsKeyboardTabSelected)
        || (ShowLegacyLightingControls && SelectedLightingDevice?.EditorKind == LightingEditorKind.FourZoneKeyboard);
    public bool IsLegacyCoverEditorVisible =>
        (!HasLightingDevices && IsCoverTabSelected)
        || (ShowLegacyLightingControls && IsLogoLightingDevice && HasCoverLighting);
    public bool IsDeviceLightingEditorVisible =>
        HasLightingDevices && SelectedLightingDevice != null
        && !IsLegacyKeyboardEditorVisible && !IsLegacyCoverEditorVisible;
    // One shared EC keyboard idle timeout (WMI 0x88402). Cover Logo has no separate timeout.
    public bool ShowBacklightTimeout =>
        IsLegacyKeyboardEditorVisible
        || (IsDeviceLightingEditorVisible
            && SelectedLightingDevice?.Kind.Equals("Keyboard", StringComparison.OrdinalIgnoreCase) == true);
    /// <summary>
    /// All lighting brightness sliders standardize on 5% increments (21 levels), while preserving
    /// full 0–100% precision internally for hardware readbacks and saved values.
    /// </summary>
    public int DeviceLightingBrightnessStep => 5;
    // Static and Breathing take a base color. Neon is a hardware color cycle — no color UI.
    // Mode uses the five performance-mode color slots instead.
    public bool IsModeKeyLightingDevice => SelectedLightingDevice?.IsModeKey == true;
    public bool CanDeviceSyncWithKeyboard => SelectedLightingDevice is { IsModeKey: true } or { IsCoverLogo: true } or { IsBaseLogo: true } or { IsLightBar: true };
    private bool _isModeKeySyncWithKeyboard;
    public bool IsModeKeySyncWithKeyboard
    {
        get => _isModeKeySyncWithKeyboard;
        set
        {
            if (!SetProperty(ref _isModeKeySyncWithKeyboard, value)) return;
            OnPropertyChanged(nameof(IsModeKeyFollowMode));
            OnPropertyChanged(nameof(ShowModeKeyIndependentControls));
            OnPropertyChanged(nameof(ShowDeviceColorFields));
            OnPropertyChanged(nameof(ShowDeviceColorWheel));
            OnPropertyChanged(nameof(HasDeviceLightingSpeed));
            OnPropertyChanged(nameof(HasDeviceLightingRandomColors));
            OnPropertyChanged(nameof(HasDeviceLightingDirection));
            NotifySecondaryLightingState();
            if (_loadingDeviceEditor) return;
            ScheduleDeviceLighting();
            if (_hw is ProductionHardwareService prod)
                prod.SyncAuxiliarySinkConfigs(ConfigurationService.Instance.GetCurrent().Lighting);
        }
    }
    public bool IsModeKeyFollowMode =>
        !IsModeKeySyncWithKeyboard
        && SelectedLightingDeviceMode?.Value == ModeKeyLighting.FollowOperatingMode;
    public bool ShowModeKeyIndependentControls => IsModeKeyLightingDevice && !IsModeKeySyncWithKeyboard;
    public bool ShowDeviceColorFields =>
        !IsModeKeySyncWithKeyboard
        && !ShowKeyboardLayout
        && SelectedLightingDeviceMode?.SupportsColorFields == true;
    public bool ShowDeviceColorWheel =>
        ShowDeviceColorFields
        && !ShowIndividualLedGrid
        && SelectedLightingDeviceMode?.SupportsColorWheel == true;
    public bool ShowKeyboardLayout => IsPerKeyKeyboard && IsDirectLightingDeviceMode;
    public bool ShowIndividualLedGrid => ShowIndividualLightingEditors && !IsPerKeyKeyboard;
    private LightingLedEditor? _selectedLightingKey;
    public bool HasSelectedLightingKey => SelectedLightingKey != null;
    public LightingLedEditor? SelectedLightingKey
    {
        get => _selectedLightingKey;
        set
        {
            if (!SetProperty(ref _selectedLightingKey, value)) return;
            OnPropertyChanged(nameof(HasSelectedLightingKey));
            if (value is null) return;
            if (ShowIndividualLightingEditors
                && !IsLegacyKeyboardEditorVisible
                && !IsSoftwareEffectTag(_lightingEffectTag)
                && (!IsPerKeyKeyboard || IsDirectLightingDeviceMode)
                && !DeviceLightingIndividualColors)
            {
                foreach (var key in LightingLedEditors) key.ColorHex = DeviceLightingColorHex;
                DeviceLightingIndividualColors = true;
            }
            NotifySecondaryLightingState();
        }
    }
    private string _deviceLightingColorHex = "#00E5FF";
    public string DeviceLightingColorHex { get => _deviceLightingColorHex; set { if (SetProperty(ref _deviceLightingColorHex, value)) { NotifySecondaryLightingState(); ScheduleDeviceLighting(); } } }
    private string? _activeSecondarySoftwareEffectId;
    private string _secondaryColor2Hex = "#FF0080";
    public string SecondaryColor2Hex
    {
        get => _secondaryColor2Hex;
        set
        {
            string normalized = NormalizeHex(value);
            if (SetProperty(ref _secondaryColor2Hex, normalized)) { NotifySecondaryLightingState(); ScheduleDeviceLighting(); }
        }
    }
    private string _secondaryColor3Hex = "#8C00FF";
    public string SecondaryColor3Hex
    {
        get => _secondaryColor3Hex;
        set
        {
            string normalized = NormalizeHex(value);
            if (SetProperty(ref _secondaryColor3Hex, normalized)) { NotifySecondaryLightingState(); ScheduleDeviceLighting(); }
        }
    }
    private string _secondaryColor4Hex = "#00FF3C";
    public string SecondaryColor4Hex
    {
        get => _secondaryColor4Hex;
        set
        {
            string normalized = NormalizeHex(value);
            if (SetProperty(ref _secondaryColor4Hex, normalized)) { NotifySecondaryLightingState(); ScheduleDeviceLighting(); }
        }
    }
    private bool _isSecondaryAutoColor;
    public bool IsSecondaryAutoColor
    {
        get => _isSecondaryAutoColor;
        set
        {
            if (SetProperty(ref _isSecondaryAutoColor, value)) { NotifySecondaryLightingState(); ScheduleDeviceLighting(); }
        }
    }
    private int _deviceLightingBrightness = 100, _deviceLightingSpeed = 50;
    public int DeviceLightingBrightness
    {
        get => _deviceLightingBrightness;
        set
        {
            int next = _loadingDeviceEditor
                ? Math.Clamp(value, 0, 100)
                : Math.Clamp((int)Math.Round(value / (double)DeviceLightingBrightnessStep) * DeviceLightingBrightnessStep, 0, 100);
            if (SetProperty(ref _deviceLightingBrightness, next))
            {
                NotifySecondaryLightingState();
                ScheduleDeviceLighting();
            }
        }
    }
    private int? _deviceLightingNativeSpeed;
    private bool _updatingDeviceSpeedRange;
    public int DeviceLightingSpeedMinimum => SelectedLightingDeviceMode?.SpeedMinimum ?? 1;
    public int DeviceLightingSpeedMaximum => Math.Max(DeviceLightingSpeedMinimum, SelectedLightingDeviceMode?.SpeedMaximum ?? 1);
    public int DeviceLightingSpeedLevel
    {
        get => Math.Clamp(_deviceLightingNativeSpeed ?? SelectedLightingDeviceMode?.NativeSpeed(DeviceLightingSpeed) ?? 1,
            DeviceLightingSpeedMinimum, DeviceLightingSpeedMaximum);
        set
        {
            if (_loadingDeviceEditor || _updatingDeviceSpeedRange || !HasDeviceLightingSpeed) return;
            int level = Math.Clamp(value, DeviceLightingSpeedMinimum, DeviceLightingSpeedMaximum);
            if (_deviceLightingNativeSpeed == level) return;
            _deviceLightingNativeSpeed = level;
            SetProperty(ref _deviceLightingSpeed, SelectedLightingDeviceMode?.SpeedPercent(level) ?? 0, nameof(DeviceLightingSpeed));
            OnPropertyChanged();
            NotifySecondaryLightingState();
            ScheduleDeviceLighting();
        }
    }
    public int DeviceLightingSpeed
    {
        get => _deviceLightingSpeed;
        set
        {
            if (!SetProperty(ref _deviceLightingSpeed, Math.Clamp(value, 0, 100))) return;
            _deviceLightingNativeSpeed = null;
            OnPropertyChanged(nameof(DeviceLightingSpeedLevel));
            NotifySecondaryLightingState();
            ScheduleDeviceLighting();
        }
    }
    private bool _deviceLightingIndividualColors, _isRefreshingLightingDevices;
    public bool DeviceLightingIndividualColors
    {
        get => _deviceLightingIndividualColors;
        set
        {
            if (!SetProperty(ref _deviceLightingIndividualColors, value)) return;
            OnPropertyChanged(nameof(ShowIndividualLightingEditors));
            OnPropertyChanged(nameof(ShowIndividualLedGrid));
            OnPropertyChanged(nameof(ShowDeviceIndividualColors));
            ScheduleDeviceLighting();
        }
    }
    public bool IsRefreshingLightingDevices { get => _isRefreshingLightingDevices; private set => SetProperty(ref _isRefreshingLightingDevices, value); }
    private string _lightingDeviceStatus = "Detecting lighting devices…";
    public string LightingDeviceStatus { get => _lightingDeviceStatus; private set => SetProperty(ref _lightingDeviceStatus, value); }
    public bool HasLightingDevices => LightingDevices.Count != 0;
    public PreySense.Core.Services.CapabilitySupportState KeyboardLightingCapabilityState => _hw.KeyboardLightingCapabilityState;
    public bool IsKeyboardLightingDetecting =>
        KeyboardLightingCapabilityState is PreySense.Core.Services.CapabilitySupportState.Unknown
            or PreySense.Core.Services.CapabilitySupportState.Detecting;
    private bool _lightingCapabilitiesHooked;

    private void EnsureLightingCapabilitiesHooked()
    {
        if (_lightingCapabilitiesHooked || _disposed) return;
        _lightingCapabilitiesHooked = true;
        _hw.CapabilitiesChanged += OnHardwareCapabilitiesChanged;
        _ = EnsureLightingCapabilitiesReadyAsync();
    }

    private void OnHardwareCapabilitiesChanged(object? sender, EventArgs e)
    {
        if (_disposed)
        {
            _hw.CapabilitiesChanged -= OnHardwareCapabilitiesChanged;
            return;
        }
        _ = _dispatcher.InvokeAsync(async () =>
        {
            if (_disposed) return;
            OnPropertyChanged(nameof(KeyboardLightingCapabilityState));
            OnPropertyChanged(nameof(IsKeyboardLightingDetecting));
            await DetectLightingDevicesAsync();
        });
    }

    public async Task EnsureLightingCapabilitiesReadyAsync()
    {
        if (_disposed) return;
        OnPropertyChanged(nameof(KeyboardLightingCapabilityState));
        OnPropertyChanged(nameof(IsKeyboardLightingDetecting));
        await _hw.EnsureLightingCapabilitiesDiscoveredAsync().ConfigureAwait(false);
        if (_disposed) return;
        await _dispatcher.InvokeAsync(async () =>
        {
            if (_disposed) return;
            OnPropertyChanged(nameof(KeyboardLightingCapabilityState));
            OnPropertyChanged(nameof(IsKeyboardLightingDetecting));
            if (_hw is IExtendedLightingHardware)
                await DetectLightingDevicesAsync();
        }).Task.Unwrap();
    }
    private bool _hasCoverLighting;
    public bool HasCoverLighting { get => _hasCoverLighting; private set => SetProperty(ref _hasCoverLighting, value); }
    private LatestBackgroundWorker<Dictionary<string, ExtendedLightingRequest>>? _extendedLightingWorker;
    private Task? _deviceLightingSubmissions;
    private sealed record ExtendedLightingRequest(
        string DeviceId,
        string SettingsJson,
        bool DisableCoverSync,
        bool IsLightBar = false,
        LightingDeviceInfo? TargetDevice = null,
        IReadOnlyList<LightingModeInfo>? PerKeyKeyboardModes = null);

    private bool _lightingDeviceDetectionPending;
    public async Task DetectLightingDevicesAsync()
    {
        if (!_dispatcher.CheckAccess()) { await _dispatcher.InvokeAsync(DetectLightingDevicesAsync).Task.Unwrap(); return; }
        if (_disposed) return;
        if (IsRefreshingLightingDevices) { _lightingDeviceDetectionPending = true; return; }
        if (_hw is not IExtendedLightingHardware hardware)
        {
            LightingDeviceStatus = "Additional lighting devices are unavailable with this hardware provider.";
            return;
        }
        IsRefreshingLightingDevices = true;
        LightingDeviceStatus = "Discovering lighting devices…";
        try
        {
            var detected = await Task.Run(() => (Devices: hardware.DiscoverLightingDevices(), Cover: _hw.IsCoverLightingAvailable));
            var devices = LightingDeviceInfo.UniqueTargets(detected.Devices);
            if (_disposed) return;
            HasCoverLighting = detected.Cover;
            if (!HasCoverLighting && IsCoverTabSelected) SelectedLightingTab = 0;
            string? previous = SelectedLightingDevice?.Id;
            var draft = SelectedLightingDevice == null ? null : CaptureDeviceLightingSettings();
            int? selectedKey = SelectedLightingKey?.Index;
            if (!LightingDevices.Select(d => d.Id).SequenceEqual(devices.Select(d => d.Id), StringComparer.Ordinal))
            {
                LightingDevices.Clear();
                foreach (var device in devices) LightingDevices.Add(device);
            }
            SelectedLightingDevice = LightingDevices.FirstOrDefault(device => device.Id == previous)
                ?? LightingDevices.FirstOrDefault(device => device.Kind.Equals("Keyboard", StringComparison.OrdinalIgnoreCase))
                ?? LightingDevices.FirstOrDefault();
            if (SelectedLightingDevice?.Id == previous && draft != null)
            {
                LoadDeviceLightingSettings(draft);
                if (draft.IndividualColors) SelectedLightingKey = LightingLedEditors.FirstOrDefault(k => k.Index == selectedKey);
            }
            OnPropertyChanged(nameof(HasLightingDevices));
            OnPropertyChanged(nameof(KeyboardLightingCapabilityState));
            OnPropertyChanged(nameof(IsKeyboardLightingDetecting));
            OnPropertyChanged(nameof(ShowLegacyLightingControls));
            OnPropertyChanged(nameof(LightingDeviceTabColumns));
            RefreshKeyboardZoneChoices();
            NotifyKeyboardLightingDirection();
            NotifyLightingEditorVisibility();
            LightingDeviceStatus = devices.Count == 0
                ? "Using built-in keyboard lighting."
                : (SelectedLightingDevice?.Details ?? $"{devices.Count} lighting device(s) detected.");
        }
        catch (Exception ex) { LightingDeviceStatus = $"Lighting discovery failed: {ex.Message}"; }
        finally
        {
            IsRefreshingLightingDevices = false;
            if (_lightingDeviceDetectionPending) { _lightingDeviceDetectionPending = false; _ = DetectLightingDevicesAsync(); }
        }
    }

    private void LoadSelectedLightingDevice()
    {
        bool wasLoading = _loadingDeviceEditor;
        _loadingDeviceEditor = true;
        try
        {
            LightingDeviceModes.Clear();
            ClearLightingLedEditors();
            SelectedLightingKey = null;
            OnPropertyChanged(nameof(IsPerKeyKeyboard));
            OnPropertyChanged(nameof(ShowKeyboardLayout));
            OnPropertyChanged(nameof(ShowIndividualLedGrid));
            var device = SelectedLightingDevice;
            if (device is null) { SelectedLightingDeviceMode = null; return; }
            var lighting = ConfigurationService.Instance.GetCurrent().Lighting;
            var saved = lighting.Devices;
            var settings = saved.TryGetValue(device.Id, out var profile) ? profile : new DeviceLightingConfig();
            if (!saved.ContainsKey(device.Id) && device.Kind == "Keyboard" && device.Leds.Count == 4 && _zoneHexColors is { Length: 4 })
            {
                settings.Brightness = RgbBrightness;
                settings.Speed = RgbSpeed;
                settings.ColorHex = _zoneHexColors[0];
                settings.IndividualColors = !IsRgbSyncZonesEnabled;
                settings.LedColors = device.Leds.Select((led, index) => (led.Index, Color: _zoneHexColors[index]))
                    .ToDictionary(item => item.Index, item => item.Color);
            }
            // Missing profiles use the same Mode default for every physical lighting target.
            foreach (var mode in device.GetEditorModes()) LightingDeviceModes.Add(mode);
            LoadDeviceLightingSettings(settings, lighting);
            LightingDeviceStatus = device.Details;
            NotifyLightingEditorVisibility();
            RebuildSecondaryLightingModes();
            _lightingStudio?.SyncFromMainViewModel();
        }
        finally { _loadingDeviceEditor = wasLoading; }
    }

    private void LoadDeviceLightingSettings(DeviceLightingConfig settings, LightingConfig? lightingConfig = null)
    {
        bool wasLoading = _loadingDeviceEditor;
        _loadingDeviceEditor = true;
        try
        {
            var device = SelectedLightingDevice;
            if (device == null) return;
            var lighting = lightingConfig ?? ConfigurationService.Instance.GetCurrent().Lighting;
            ClearLightingLedEditors();
            DeviceLightingEnabled = settings.Enabled;
            SelectedLightingDeviceMode = LightingDeviceModes.FirstOrDefault(mode => mode.Value == settings.Mode)
                ?? (device.Modes.Any(m => ModeKeyLighting.IsFollowMode(m.Value))
                    ? LightingDeviceModes.FirstOrDefault(m => ModeKeyLighting.IsFollowMode(m.Value)) : null)
                ?? LightingDeviceModes.FirstOrDefault();
            int brightness = settings.Brightness;
            if (settings.Enabled && !ModeKeyLighting.IsFollowMode(settings.Mode) && !settings.SyncWithKeyboard
                && _hw.TryGetLightingDeviceBrightness(device.Id) is int liveBrightness)
            {
                brightness = liveBrightness;
            }
            DeviceLightingBrightness = brightness;
            DeviceLightingSpeed = settings.Speed;
            DeviceLightingDirection = SelectedLightingDeviceMode?.ResolveDirection(settings.Direction) ?? 0;
            _deviceLightingNativeSpeed = settings.AnimationSpeedLevel;
            OnPropertyChanged(nameof(DeviceLightingSpeedLevel));
            DeviceLightingColorHex = settings.ColorHex;
            SecondaryColor2Hex = settings.SecondaryColorHex;
            SecondaryColor3Hex = settings.ThirdColorHex;
            SecondaryColor4Hex = settings.FourthColorHex;
            IsSecondaryAutoColor = settings.AutoColor;
            _activeSecondarySoftwareEffectId = device.IsLightBar && !settings.SyncWithKeyboard && !string.IsNullOrWhiteSpace(settings.SoftwareEffectId)
                ? settings.SoftwareEffectId
                : null;
            DeviceLightingIndividualColors = SelectedLightingDeviceMode?.Value == -1 || settings.IndividualColors;
            DeviceLightingRandomColors = settings.RandomColors;
            SyncAllBarLeds = device.IsLightBar && settings.SyncLeds;
            IsModeKeySyncWithKeyboard = (device.IsModeKey || device.IsCoverLogo || device.IsBaseLogo || device.IsLightBar) && settings.SyncWithKeyboard;
            foreach (var led in device.Leds)
            {
                var editor = new LightingLedEditor(led, settings.LedColors.TryGetValue(led.Index, out var color) ? color : settings.ColorHex);
                editor.PropertyChanged += OnLightingLedColorEdited;
                LightingLedEditors.Add(editor);
            }
            if (IsDirectLightingDeviceMode && !IsPerKeyKeyboard)
                SelectedLightingKey = LightingLedEditors.FirstOrDefault();
            RebuildSecondaryLightingModes();
        }
        finally { _loadingDeviceEditor = wasLoading; }
    }

    public Task ApplySelectedLightingDeviceAsync()
    {
        if (!_dispatcher.CheckAccess()) return _dispatcher.InvokeAsync(ApplySelectedLightingDeviceAsync).Task.Unwrap();
        if (_disposed || SelectedLightingDevice is null || _hw is not IExtendedLightingHardware) return Task.CompletedTask;
        if (!_loadingDeviceEditor) NoteUserLightingSelectionChanged();
        var settings = CaptureDeviceLightingSettings();
        try
        {
            OemLightingController.Validate(settings);
        }
        catch { LightingDeviceStatus = "Enter valid colors such as #00E5FF before applying."; return Task.CompletedTask; }
        bool disableCoverSync = SelectedLightingDevice.Id.EndsWith("-83", StringComparison.OrdinalIgnoreCase);
        if (disableCoverSync && IsCoverSyncWithKeyboard)
        {
            _isApplyingLighting = true;
            try { IsCoverSyncWithKeyboard = false; _pendingLightingWork &= ~LightingWork.Cover; }
            finally { _isApplyingLighting = false; }
        }
        _extendedLightingWorker ??= new(
            batch => { foreach (var item in batch.Values) ApplyExtendedLightingRequest(item); },
            (pending, latest) =>
            {
                var merged = new Dictionary<string, ExtendedLightingRequest>(pending);
                foreach (var item in latest) merged[item.Key] = item.Value;
                return merged;
            });
        LightingDeviceStatus = "Applying lighting…";
        var request = new ExtendedLightingRequest(
            SelectedLightingDevice.Id,
            JsonSerializer.Serialize(settings),
            disableCoverSync,
            SelectedLightingDevice.IsLightBar,
            SelectedLightingDevice,
            LightingDevices.FirstOrDefault(d => d.Kind == "Keyboard" && d.HasNamedKeys)?.Modes);
        Task submitted = SubmitExtendedAfterLegacyAsync(request, _lightingWorker?.WhenIdleAsync() ?? Task.CompletedTask);
        _deviceLightingSubmissions = _deviceLightingSubmissions is { IsCompleted: false } previous
            ? Task.WhenAll(previous, submitted) : submitted;
        return submitted;
    }

    private DeviceLightingConfig CaptureDeviceLightingSettings()
    {
        bool sync = CanDeviceSyncWithKeyboard && IsModeKeySyncWithKeyboard;
        string? softwareId = SelectedLightingDevice?.IsLightBar == true && !sync
            ? _activeSecondarySoftwareEffectId
            : null;
        var settings = new DeviceLightingConfig
        {
            Enabled = DeviceLightingEnabled,
            Mode = SelectedLightingDeviceMode?.Value ?? -1,
            Brightness = DeviceLightingBrightness,
            Speed = DeviceLightingSpeed,
            AnimationSpeedLevel = HasDeviceLightingSpeed ? DeviceLightingSpeedLevel : null,
            Direction = HasDeviceLightingDirection ? DeviceLightingDirection : null,
            ColorHex = DeviceLightingColorHex,
            SecondaryColorHex = SecondaryColor2Hex,
            ThirdColorHex = SecondaryColor3Hex,
            FourthColorHex = SecondaryColor4Hex,
            AutoColor = IsSecondaryAutoColor,
            SoftwareEffectId = softwareId,
            IndividualColors = IsDirectLightingDeviceMode,
            RandomColors = HasDeviceLightingRandomColors && DeviceLightingRandomColors,
            SyncLeds = SelectedLightingDevice?.IsLightBar == true && SyncAllBarLeds,
            SyncWithKeyboard = sync,
            LedColors = IsDirectLightingDeviceMode
                ? LightingLedEditors.ToDictionary(led => led.Index, led => led.ColorHex) : new()
        };
        return settings;
    }

    internal static string NormalizeHardwareEffectKey(string? name)
    {
        if (string.IsNullOrWhiteSpace(name)) return string.Empty;
        string clean = name.Trim();
        if (clean.EndsWith("(Hardware)", StringComparison.OrdinalIgnoreCase))
            clean = clean[..^"(Hardware)".Length].Trim();
        return clean.ToLowerInvariant() switch
        {
            "mode" => "mode",
            "static" or "static / individual keys" or "custom colors" or "custom" => "static",
            "breathing" or "breath" => "breathing",
            "neon" or "neon wave" or "color cycle" or "color_cycle" => "neon",
            "wave" or "color wave" or "rowwave" or "row wave" => "wave",
            "ripple" => "ripple",
            "zoom" => "zoom",
            "snake" => "snake",
            "disco" => "disco",
            "rainbow" or "rainbow wave" => "rainbow",
            "raindrop" => "raindrop",
            "scanner" => "scanner",
            "strobe" => "strobe",
            "shifting" or "sweep" => "shifting",
            "meteor" => "meteor",
            "twinkling" or "sparkle" => "twinkling",
            _ => clean.ToLowerInvariant()
        };
    }

    internal static (string EffectKey, bool IsFollowMode, bool IsStatic) ResolveKeyboardHardwareEffectKey(
        string effectTag,
        IReadOnlyList<LightingModeInfo>? perKeyKeyboardModes = null)
    {
        if (string.Equals(effectTag, "MODE", StringComparison.OrdinalIgnoreCase)
            || string.Equals(effectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase))
            return ("mode", true, false);

        if (IsSoftwareEffectTag(effectTag))
        {
            bool isStaticSw = string.Equals(effectTag, "RS:static", StringComparison.OrdinalIgnoreCase)
                || string.Equals(effectTag, "RS:custom", StringComparison.OrdinalIgnoreCase);
            return isStaticSw ? ("static", false, true) : ("neon", false, false);
        }

        if (effectTag.StartsWith("HW:", StringComparison.Ordinal)
            && int.TryParse(effectTag.AsSpan(3), out int hwModeId))
        {
            if (hwModeId == 0)
                return ("static", false, true);

            if (perKeyKeyboardModes is { Count: > 0 })
            {
                if (hwModeId == ModeKeyLighting.FollowOperatingMode)
                    return ("mode", true, false);
                var matched = perKeyKeyboardModes.FirstOrDefault(m => m.Value == hwModeId);
                string key = NormalizeHardwareEffectKey(matched?.Name);
                if (string.IsNullOrEmpty(key) || key == "static")
                    return ("static", false, true);
                return (key, false, false);
            }

            string zoneKey = hwModeId switch
            {
                1 => "breathing",
                2 => "neon",
                3 => "wave",
                4 => "ripple",
                5 => "zoom",
                6 => "snake",
                7 => "disco",
                _ => "neon",
            };
            return (zoneKey, false, false);
        }

        return ("static", false, true);
    }

    internal static LightingModeInfo? ResolveSyncedTargetMode(
        IReadOnlyList<LightingModeInfo>? targetModes,
        string effectTag,
        IReadOnlyList<LightingModeInfo>? perKeyKeyboardModes = null)
    {
        if (targetModes is not { Count: > 0 }) return null;
        var (effectKey, isFollowMode, isStatic) = ResolveKeyboardHardwareEffectKey(effectTag, perKeyKeyboardModes);
        if (isFollowMode)
        {
            return targetModes.FirstOrDefault(m => ModeKeyLighting.IsFollowMode(m.Value))
                ?? targetModes.FirstOrDefault(m => NormalizeHardwareEffectKey(m.Name) == "static")
                ?? targetModes.FirstOrDefault();
        }
        if (isStatic)
        {
            return targetModes.FirstOrDefault(m => m.Value == -1)
                ?? targetModes.FirstOrDefault(m => NormalizeHardwareEffectKey(m.Name) == "static")
                ?? targetModes.FirstOrDefault();
        }

        return targetModes.FirstOrDefault(m => NormalizeHardwareEffectKey(m.Name) == effectKey)
            ?? targetModes.FirstOrDefault(m => NormalizeHardwareEffectKey(m.Name) == "neon")
            ?? targetModes.FirstOrDefault(m => NormalizeHardwareEffectKey(m.Name) is "rainbow" or "breathing")
            ?? targetModes.FirstOrDefault(m => NormalizeHardwareEffectKey(m.Name) == "static")
            ?? targetModes.FirstOrDefault();
    }

    /// <summary>Acer HID: Static=2, Breathing=4, Neon=5. Other dynamic effects sync as Neon.</summary>
    internal static int SyncedModeKeyModeFromKeyboardEffect(string effectTag) => effectTag switch
    {
        "MODE" or "HW:Mode" => ModeKeyLighting.FollowOperatingMode,
        "HW:1" => 4,
        "HW:2" => 5,
        _ when IsDynamicNeonSyncEffect(effectTag) => 5,
        _ => 2,
    };

    private static string ModeKeyColorFromKeyboardConfig(KeyboardLightingConfig keyboard)
    {
        // Match Cover: average only for Static and software; Breathing/Neon/other HW use selected color.
        bool average = keyboard.EffectTag.Equals("HW:0", StringComparison.Ordinal)
            || IsSoftwareEffectTag(keyboard.EffectTag);
        if (average)
            return AverageZoneHexColor(
                keyboard.Zone1ColorHex, keyboard.Zone2ColorHex, keyboard.Zone3ColorHex, keyboard.Zone4ColorHex);
        return string.IsNullOrWhiteSpace(keyboard.SelectedColorHex) ? "#00E5FF" : keyboard.SelectedColorHex;
    }

    private static DeviceLightingConfig BuildSyncedDeviceSettings(
        LightingDeviceInfo device,
        KeyboardLightingConfig keyboard,
        IReadOnlyList<LightingModeInfo>? perKeyKeyboardModes = null)
    {
        var resolved = ResolveSyncedTargetMode(device.Modes, keyboard.EffectTag, perKeyKeyboardModes);
        int mode = resolved?.Value ?? (device.IsLightBar
            ? BuildSyncedLightBarSettings(keyboard).Mode
            : SyncedModeKeyModeFromKeyboardEffect(keyboard.EffectTag));
        return new DeviceLightingConfig
        {
            Enabled = keyboard.Enabled,
            Mode = mode,
            Brightness = keyboard.Enabled ? keyboard.Brightness : 0,
            Speed = (resolved?.SupportsSpeed ?? mode > 0) ? keyboard.Speed : 0,
            Direction = resolved?.SupportsDirection == true ? keyboard.Direction : null,
            ColorHex = ModeKeyColorFromKeyboardConfig(keyboard),
            IndividualColors = false,
            SyncLeds = device.IsLightBar,
            SyncWithKeyboard = true,
        };
    }

    private static DeviceLightingConfig BuildSyncedLightBarSettings(KeyboardLightingConfig keyboard)
    {
        int ecMode = keyboard.EffectTag switch
        {
            "MODE" or "HW:Mode" => ModeKeyLighting.FollowOperatingMode,
            "HW:1" => 1, // Breathing
            "HW:2" => 2, // Neon
            "HW:3" => 4, // Wave
            "HW:4" => 5, // Ripple
            "HW:5" or "HW:6" or "HW:7" => 3, // Rainbow
            _ => -1 // Custom static color
        };
        return new DeviceLightingConfig
        {
            Enabled = keyboard.Enabled,
            Mode = ecMode,
            Brightness = keyboard.Enabled ? keyboard.Brightness : 0,
            Speed = ecMode > 0 ? keyboard.Speed : 0,
            ColorHex = ModeKeyColorFromKeyboardConfig(keyboard),
            IndividualColors = false,
            SyncLeds = true,
            SyncWithKeyboard = true,
        };
    }

    private bool ApplySyncedModeKeyDevices(KeyboardLightingConfig keyboard)
    {
        if (_disposed || _hw is not IExtendedLightingHardware hardware) return false;
        lock (ExtendedLightingWriteGate)
        {
            var lighting = ConfigurationService.Instance.GetCurrent().Lighting;
            var profiles = lighting.Devices;
            var devices = hardware.DiscoverLightingDevices();
            var perKeyKeyboard = devices.FirstOrDefault(d => d.Kind == "Keyboard" && d.HasNamedKeys);
            bool useLegacyEditors = perKeyKeyboard is null;
            bool engineDrivesSoftware = _hw is ProductionHardwareService
                && IsSoftwareEffectTag(keyboard.EffectTag)
                && keyboard.Enabled;
            bool wroteSharedHid = false;
            // Discover() is a cached snapshot after the one-time startup probe (no HID re-scan).
            foreach (var device in devices)
            {
                if (!device.IsModeKey && !device.IsCoverLogo && !device.IsBaseLogo && !device.IsLightBar) continue;
                if (device.IsCoverLogo && _hw.IsCoverLightingAvailable && useLegacyEditors) continue;
                if (engineDrivesSoftware) continue;
                profiles.TryGetValue(device.Id, out var saved);
                if (saved?.Enabled == false) continue;
                bool sync = saved?.SyncWithKeyboard == true
                    || (SelectedLightingDevice?.Id == device.Id && IsModeKeySyncWithKeyboard);
                if (!sync) continue;
                var settings = BuildSyncedDeviceSettings(device, keyboard, perKeyKeyboard?.Modes);
                try
                {
                    OemLightingController.Validate(settings);
                    hardware.ApplyLightingDevice(device.Id, ModeKeyLighting.ResolveForApply(settings, ActivePowerMode,
                        lighting.PowerModeColors, lighting.ModeBrightness));
                    wroteSharedHid |= IsAcerHidLightingDevice(device.Id);
                }
                catch (Exception ex)
                {
                    AppLogger.Log($"Mode Key sync with keyboard failed ({device.Name}): {ex.Message}");
                }
            }
            return wroteSharedHid;
        }
    }

    private bool AnyModeKeySyncWithKeyboard()
    {
        if (IsModeKeySyncWithKeyboard) return true;
        if (_hw is not IExtendedLightingHardware hardware) return false;
        var profiles = ConfigurationService.Instance.GetCurrent().Lighting.Devices;
        foreach (var device in hardware.DiscoverLightingDevices())
        {
            if (!device.IsModeKey && !device.IsCoverLogo && !device.IsBaseLogo && !device.IsLightBar) continue;
            if (profiles.TryGetValue(device.Id, out var saved) && saved.Enabled && saved.SyncWithKeyboard)
                return true;
        }
        return false;
    }
}
