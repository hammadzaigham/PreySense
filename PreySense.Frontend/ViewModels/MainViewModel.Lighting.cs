using System;
using System.Drawing;
using System.Linq;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using PreySense;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;
using PreySense.Rgb;

namespace PreySense.Frontend.ViewModels
{
    public partial class MainViewModel
    {
        // RGB Lighting
        [ObservableProperty] private int _selectedRgbZone = 1;
        [ObservableProperty] private string _selectedHexColor = "#00AEC7";
        private readonly string[] _zoneHexColors = { "#00AEC7", "#00AEC7", "#00E5FF", "#00E5FF" };
        private readonly string[] _zoneBaseHexColors = { "#00AEC7", "#00AEC7", "#00E5FF", "#00E5FF" };
        private readonly int[] _zoneBrightnessLevels = { 100, 100, 100, 100 };
        private bool _isSyncingZoneColor;
        private LightingLedEditor[]? _zoneColorChoices;
        public int KeyboardZoneCount =>
            LightingDevices?.FirstOrDefault(d => string.Equals(d.Kind, "Keyboard", StringComparison.OrdinalIgnoreCase))?.Leds?.Count is int count
            && count is >= 1 and <= 4
                ? count
                : 4;
        public IReadOnlyList<LightingLedEditor> ZoneColorChoices => _zoneColorChoices ??=
            Enumerable.Range(0, KeyboardZoneCount).Select(i => new LightingLedEditor(new LightingLedInfo(i, $"Zone {i + 1}"), _zoneHexColors[i])).ToArray();
        public int SelectedZoneColorIndex
        {
            get => SelectedRgbZone - 1;
            set { if (value >= 0 && value < KeyboardZoneCount) SelectedRgbZone = value + 1; }
        }

        public int SelectedZoneBrightness
        {
            get
            {
                int idx = Math.Clamp(SelectedRgbZone - 1, 0, 3);
                return _zoneBrightnessLevels is { Length: > 0 } ? _zoneBrightnessLevels[idx] : 100;
            }
            set
            {
                if (_zoneBrightnessLevels is null || _zoneBaseHexColors is null || _zoneHexColors is null)
                    return;

                int idx = Math.Clamp(SelectedRgbZone - 1, 0, 3);
                int snapped = SnapBrightness(value);
                if (_zoneBrightnessLevels[idx] == snapped)
                    return;

                _zoneBrightnessLevels[idx] = snapped;
                string scaled = ScaleZoneHex(_zoneBaseHexColors[idx], snapped);
                _zoneHexColors[idx] = scaled;
                NotifyZoneColorProperties(idx);
                _isSyncingZoneColor = true;
                SelectedHexColor = scaled;
                _isSyncingZoneColor = false;
                OnPropertyChanged(nameof(SelectedZoneBrightness));
                ScheduleKeyboardLightingCommit();
                NotifySecondaryLightingState();
            }
        }

        public string SelectedZoneBrightnessLabel =>
            LocalizationService.Format("Lighting_Zone_Brightness_0", SelectedRgbZone);

        public void PreviewSelectedZoneBrightness(int brightnessPercent)
        {
            if (_zoneBaseHexColors is null)
                return;
            int idx = Math.Clamp(SelectedRgbZone - 1, 0, 3);
            int snapped = SnapBrightness(brightnessPercent);
            string scaled = ScaleZoneHex(_zoneBaseHexColors[idx], snapped);
            if (_zoneColorChoices is { } choices && idx < choices.Length)
                choices[idx].ColorHex = scaled;
        }

        private string ScaleZoneHex(string baseHex, int brightnessPercent)
        {
            int pct = SnapBrightness(brightnessPercent);
            if (pct <= 0)
                return "#000000";
            string normalized = NormalizeHex(baseHex);
            if (pct >= 100)
                return normalized;
            Color c = ParseColorOrDefault(normalized);
            return $"#{(int)Math.Round(c.R * pct / 100.0):X2}{(int)Math.Round(c.G * pct / 100.0):X2}{(int)Math.Round(c.B * pct / 100.0):X2}";
        }

        private LightingEditorViewModel? _lightingStudio;
        public LightingEditorViewModel LightingStudio
        {
            get
            {
                if (_lightingStudio is null)
                {
                    var host = new Controls.Lighting.LocalLightingEditorHost(
                        _hw is ProductionHardwareService prod ? prod.LightingEngine : null);
                    _lightingStudio = new LightingEditorViewModel(this, host);
                }
                else if (_hw is ProductionHardwareService prod
                    && _lightingStudio.Host is Controls.Lighting.LocalLightingEditorHost localHost)
                {
                    localHost.AttachEngine(prod.LightingEngine);
                }
                return _lightingStudio;
            }
        }

        public bool IsUnifiedKeyboardEditorVisible =>
            IsLegacyKeyboardEditorVisible || (IsDeviceLightingEditorVisible && IsPerKeyKeyboard);

        public bool IsAuxiliaryDeviceEditorVisible =>
            IsDeviceLightingEditorVisible && !IsPerKeyKeyboard;

        public bool IsSecondaryDeviceEditorVisible =>
            IsLegacyCoverEditorVisible || IsAuxiliaryDeviceEditorVisible;

        public bool IsWideLightingWindow => true;

        public int PreviewKeyboardZoneCount => IsPerKeyKeyboard ? 0 : KeyboardZoneCount;

        public IReadOnlyList<LightingLedEditor> PreviewKeyboardLeds =>
            IsPerKeyKeyboard ? LightingLedEditors : ZoneColorChoices;

        public bool HasKeyboardNumpad
        {
            get
            {
                if (SelectedLightingDevice is { Kind: var kind } selected
                    && string.Equals(kind, "Keyboard", StringComparison.OrdinalIgnoreCase)
                    && selected.HasNamedKeys)
                    return selected.HasNumpad;
                if (LightingDevices.FirstOrDefault(d =>
                        string.Equals(d.Kind, "Keyboard", StringComparison.OrdinalIgnoreCase) && d.HasNamedKeys) is { } kbd)
                    return kbd.HasNumpad;
                return !LightingDeviceInfo.IsTenkeylessModel(_hw.GetFanReferenceIdentity()?.Model);
            }
        }

        internal void RefreshKeyboardZoneChoices()
        {
            int count = KeyboardZoneCount;
            if (_zoneColorChoices?.Length == count)
                return;

            _zoneColorChoices = null;
            if (SelectedRgbZone > count)
                SelectedRgbZone = count;
            OnPropertyChanged(nameof(KeyboardZoneCount));
            OnPropertyChanged(nameof(ZoneColorChoices));
            OnPropertyChanged(nameof(SelectedZoneColorIndex));
            OnPropertyChanged(nameof(PreviewKeyboardZoneCount));
            OnPropertyChanged(nameof(PreviewKeyboardLeds));
            OnPropertyChanged(nameof(HasKeyboardNumpad));
            _lightingStudio?.RefreshCatalog();
        }
        public string Zone1HexColor => _zoneHexColors[0];
        public string Zone2HexColor => _zoneHexColors[1];
        public string Zone3HexColor => _zoneHexColors[2];
        public string Zone4HexColor => _zoneHexColors[3];
        public string Zone1Foreground => ContrastForegroundHex(_zoneHexColors[0]);
        public string Zone2Foreground => ContrastForegroundHex(_zoneHexColors[1]);
        public string Zone3Foreground => ContrastForegroundHex(_zoneHexColors[2]);
        public string Zone4Foreground => ContrastForegroundHex(_zoneHexColors[3]);
        [ObservableProperty] private int _rgbBrightness = 100;
        [ObservableProperty] private bool _isKeyboardLightingEnabled = true;
        public bool IsKeyboardLightingOff
        {
            get => !IsKeyboardLightingEnabled;
            set => IsKeyboardLightingEnabled = !value;
        }
        [ObservableProperty] private int _rgbSpeed = 50;
        [ObservableProperty] private string _activeEffectName = "Mode";
        [ObservableProperty] private bool _isRgbSyncZonesEnabled = false;
        [ObservableProperty] private string _secondaryHexColor = "#FF0080";
        [ObservableProperty] private string _thirdHexColor = "#8C00FF";
        [ObservableProperty] private string _fourthHexColor = "#00FF3C";
        [ObservableProperty] private bool _isLightingAutoColor = false;
        [ObservableProperty] private string? _lightingOverlayEffectId;
        [ObservableProperty] private string _overlayHexColor = "#FF0080";
        [ObservableProperty] private string _overlaySecondaryHexColor = "#00AEC7";
        [ObservableProperty] private string _overlayThirdHexColor = "#8C00FF";
        [ObservableProperty] private string _overlayFourthHexColor = "#00FF3C";
        [ObservableProperty] private bool _isOverlayAutoColor = false;
        [ObservableProperty] private string? _lightingAnimationName;

        // Lighting Target Tabs (0 = Keyboard, 1 = Cover)
        [ObservableProperty] private int _selectedLightingTab = 0;
        public bool IsKeyboardTabSelected
        {
            get => SelectedLightingTab == 0;
            set
            {
                if (value) SelectedLightingTab = 0;
            }
        }
        public bool IsCoverTabSelected
        {
            get => SelectedLightingTab == 1;
            set
            {
                if (value) SelectedLightingTab = 1;
            }
        }

        // Cover / Top Backlight Controls
        [ObservableProperty] private bool _isCoverLightingEnabled = true;
        [ObservableProperty] private int _coverLightingMode = 4; // 1 = Static, 2 = Breathing, 3 = Neon, 4 = Mode
        [ObservableProperty] private string _coverHexColor = "#00AEC7";
        [ObservableProperty] private int _coverBrightness = 100;
        [ObservableProperty] private int _coverSpeed = 50;
        [ObservableProperty] private bool _isCoverSyncWithKeyboard = false;
        [ObservableProperty] private string _coverModeName = "Mode";

        // Keyboard Backlight Timeout
        [NotifyPropertyChangedFor(nameof(KbdTimeoutDisplay))]
        [ObservableProperty] private int _kbdTimeoutSeconds = 30; // 0 = ON, 10..120
        public string KbdTimeoutDisplay => KbdTimeoutSeconds == 0 ? "OFF" : $"{KbdTimeoutSeconds}s";

        private bool _isSyncingRgbBrightness;
        private bool _isLoadingLighting;
        private bool _isApplyingLighting;
        private LightingWork _pendingLightingWork;
        private Color[]? _pendingZonePreset;
        private string _selectedZonePreset = "Mode";
        public string SelectedZonePreset
        {
            get => _selectedZonePreset;
            set
            {
                if (!string.Equals(_selectedZonePreset, value, StringComparison.Ordinal))
                {
                    _selectedZonePreset = value;
                    OnPropertyChanged(nameof(SelectedZonePreset));
                }
            }
        }
        private volatile string _lightingEffectTag = "MODE";
        public string LightingEffectTag => _lightingEffectTag;
        private readonly UiDebouncer _lightingDebouncer = new(TimeSpan.FromMilliseconds(80));
        // HID/EC keyboard brightness is a 0–100 byte; step matches hardware resolution.
        private const int BrightnessStep = 1;

        private static int SnapBrightness(int value) =>
            Math.Clamp((int)Math.Round(value / (double)BrightnessStep) * BrightnessStep, 0, 100);

        public int KeyboardAnimationSpeedLevel
        {
            get => ToHidKeyboardSpeed(RgbSpeed);
            set => RgbSpeed = Math.Clamp(value, 1, 10) * 10;
        }
        public int LogoAnimationSpeedLevel
        {
            get => ToHidLogoSpeed(CoverSpeed);
            set => CoverSpeed = Math.Clamp(value, 1, 5) * 20;
        }

        private static byte ToHidKeyboardSpeed(int percent) =>
            (byte)Math.Clamp((int)Math.Round(Math.Max(percent, 1) / 10.0), 1, 10);

        private static byte ToHidLogoSpeed(int percent) =>
            (byte)Math.Clamp((int)Math.Round(Math.Max(percent, 1) / 20.0), 1, 5);

        partial void OnSelectedLightingTabChanged(int value)
        {
            OnPropertyChanged(nameof(IsKeyboardTabSelected));
            OnPropertyChanged(nameof(IsCoverTabSelected));
            NotifyLightingEditorVisibility();
            if (!HasLightingDevices) return;
            // Keep the detected-device tabs aligned with the legacy Keyboard/Logo selection.
            if (value == 0)
            {
                var keyboard = LightingDevices.FirstOrDefault(d => d.Kind.Equals("Keyboard", StringComparison.OrdinalIgnoreCase));
                if (keyboard != null && !ReferenceEquals(SelectedLightingDevice, keyboard))
                    SelectedLightingDevice = keyboard;
            }
            else if (value == 1)
            {
                var logo = LightingDevices.FirstOrDefault(d => d.IsCoverLogo);
                if (logo != null && !ReferenceEquals(SelectedLightingDevice, logo))
                    SelectedLightingDevice = logo;
            }
        }

        partial void OnCoverLightingModeChanged(int value)
        {
            if (value is > 0 and <= 4)
                _lastActiveCoverLightingMode = value;
            CoverModeName = ResolveCoverModeName(value);
            IsCoverLightingEnabled = value != 0 && (value == 4 || CoverBrightness > 0);
            ScheduleCoverLightingCommit();
            NotifySecondaryLightingState();
        }

        private static string ResolveCoverModeName(int value) => value switch
        {
            0 => LocalizationService.Get("Off"),
            4 => LocalizationService.Get("Mode"),
            2 => LocalizationService.Get("Breathing"),
            3 => LocalizationService.Get("Neon_Wave"),
            _ => LocalizationService.Get("Static")
        };

        partial void OnCoverBrightnessChanged(int value)
        {
            int snapped = SnapBrightness(value);
            if (snapped != value)
            {
                CoverBrightness = snapped;
                return;
            }

            IsCoverLightingEnabled = CoverLightingMode != 0 && (CoverLightingMode == 4 || snapped > 0);
            ScheduleCoverLightingCommit();
            NotifySecondaryLightingState();
        }

        partial void OnCoverSpeedChanged(int value)
        {
            int snapped = SnapBrightness(value);
            if (snapped != value)
            {
                CoverSpeed = snapped;
                return;
            }

            OnPropertyChanged(nameof(LogoAnimationSpeedLevel));
            ScheduleCoverLightingCommit();
            NotifySecondaryLightingState();
        }

        partial void OnCoverHexColorChanged(string value)
        {
            string normalized = NormalizeHex(value);
            if (!string.Equals(value, normalized, StringComparison.Ordinal))
            {
                CoverHexColor = normalized;
                return;
            }

            ScheduleCoverLightingCommit();
            NotifySecondaryLightingState();
        }

        partial void OnIsCoverSyncWithKeyboardChanged(bool value)
        {
            if (_hw is ProductionHardwareService prod)
            {
                var lighting = ConfigurationService.Instance.GetLightingSettings();
                lighting.Cover.SyncWithKeyboard = value;
                prod.SyncAuxiliarySinkConfigs(lighting);
            }
            ScheduleCoverLightingCommit();
            NotifySecondaryLightingState();
        }

        partial void OnSecondaryHexColorChanged(string value)
        {
            string normalized = NormalizeHex(value);
            if (!string.Equals(value, normalized, StringComparison.Ordinal))
            {
                SecondaryHexColor = normalized;
                return;
            }
            ScheduleKeyboardLightingCommit();
            NotifySecondaryLightingState();
        }

        partial void OnThirdHexColorChanged(string value)
        {
            string normalized = NormalizeHex(value);
            if (value != normalized) { ThirdHexColor = normalized; return; }
            ScheduleKeyboardLightingCommit();
            NotifySecondaryLightingState();
        }

        partial void OnFourthHexColorChanged(string value)
        {
            string normalized = NormalizeHex(value);
            if (value != normalized) { FourthHexColor = normalized; return; }
            ScheduleKeyboardLightingCommit();
            NotifySecondaryLightingState();
        }

        partial void OnIsLightingAutoColorChanged(bool value)
        {
            _lightingStudio?.NotifyAutoColorChanged();
            ScheduleKeyboardLightingCommit();
            NotifySecondaryLightingState();
        }
        partial void OnLightingOverlayEffectIdChanged(string? value) => ScheduleKeyboardLightingCommit();

        partial void OnOverlayHexColorChanged(string value)
        {
            string normalized = NormalizeHex(value);
            if (!string.Equals(value, normalized, StringComparison.Ordinal)) { OverlayHexColor = normalized; return; }
            ScheduleKeyboardLightingCommit();
        }

        partial void OnOverlaySecondaryHexColorChanged(string value)
        {
            string normalized = NormalizeHex(value);
            if (!string.Equals(value, normalized, StringComparison.Ordinal)) { OverlaySecondaryHexColor = normalized; return; }
            ScheduleKeyboardLightingCommit();
        }

        partial void OnOverlayThirdHexColorChanged(string value)
        {
            string normalized = NormalizeHex(value);
            if (!string.Equals(value, normalized, StringComparison.Ordinal)) { OverlayThirdHexColor = normalized; return; }
            ScheduleKeyboardLightingCommit();
        }

        partial void OnOverlayFourthHexColorChanged(string value)
        {
            string normalized = NormalizeHex(value);
            if (!string.Equals(value, normalized, StringComparison.Ordinal)) { OverlayFourthHexColor = normalized; return; }
            ScheduleKeyboardLightingCommit();
        }

        partial void OnIsOverlayAutoColorChanged(bool value)
        {
            _lightingStudio?.NotifyOverlayColorChanged();
            ScheduleKeyboardLightingCommit();
        }

        partial void OnLightingAnimationNameChanged(string? value) => ScheduleKeyboardLightingCommit();

        partial void OnIsRgbSyncZonesEnabledChanged(bool value)
        {
            if (value && !string.IsNullOrEmpty(SelectedHexColor))
            {
                RememberZoneColor(SelectedHexColor, allZones: true);
                SetZoneColor(SelectedHexColor);
            }
            _lightingStudio?.NotifyZoneSyncChanged();
            ScheduleKeyboardLightingCommit();
        }

        partial void OnKbdTimeoutSecondsChanged(int value)
        {
            ScheduleLightingCommit(LightingWork.Timeout);
        }

        partial void OnRgbSpeedChanged(int value)
        {
            int snapped = SnapBrightness(value);
            if (snapped != value)
            {
                RgbSpeed = snapped;
                return;
            }

            if (_lightingStudio is not null)
                _lightingStudio.Host.Settings.Speed = 0.2 + (snapped / 100.0) * 2.8;
            OnPropertyChanged(nameof(KeyboardAnimationSpeedLevel));
            ScheduleKeyboardLightingCommit();
            NotifySecondaryLightingState();
        }

        partial void OnSelectedHexColorChanged(string value)
        {
            string normalized = NormalizeHex(value);
            if (!string.Equals(value, normalized, StringComparison.Ordinal))
            {
                SelectedHexColor = normalized;
                return;
            }

            if (_isSyncingZoneColor || _isLoadingLighting)
                return;

            RememberZoneColor(normalized, allZones: IsRgbSyncZonesEnabled);
            ScheduleKeyboardLightingCommit();
            NotifySecondaryLightingState();
        }

        partial void OnSelectedRgbZoneChanged(int value)
        {
            OnPropertyChanged(nameof(SelectedZoneColorIndex));
            OnPropertyChanged(nameof(SelectedZoneBrightness));
            OnPropertyChanged(nameof(SelectedZoneBrightnessLabel));
            if (_isSyncingZoneColor || _isLoadingLighting)
                return;

            _isSyncingZoneColor = true;
            SelectedHexColor = _zoneHexColors[Math.Clamp(value - 1, 0, 3)];
            _isSyncingZoneColor = false;
        }

        partial void OnIsKeyboardLightingEnabledChanged(bool value)
        {
            OnPropertyChanged(nameof(IsKeyboardLightingOff));
            if (_isLoadingLighting)
                return;

            if (SelectedLightingDevice?.Kind == "Keyboard" && IsPerKeyKeyboard)
            {
                bool wasLoading = _loadingDeviceEditor;
                _loadingDeviceEditor = true;
                try { DeviceLightingEnabled = value; }
                finally { _loadingDeviceEditor = wasLoading; }
            }

            if (_hw is ProductionHardwareService prod)
            {
                var lighting = ConfigurationService.Instance.GetLightingSettings();
                var previewKeyboard = lighting.Keyboard.Clone();
                previewKeyboard.Enabled = value;
                prod.SyncAuxiliarySinkConfigs(lighting, previewKeyboard);
            }

            ScheduleKeyboardLightingCommit();
            NotifySecondaryLightingState();
        }

        partial void OnRgbBrightnessChanged(int value)
        {
            if (_isSyncingRgbBrightness)
                return;

            int snapped = SnapBrightness(value);
            if (snapped != value)
            {
                _isSyncingRgbBrightness = true;
                RgbBrightness = snapped;
                _isSyncingRgbBrightness = false;
            }

            ScheduleKeyboardLightingCommit();
            NotifySecondaryLightingState();
        }

        [RelayCommand]
        public void SetZoneColor(string hexColor)
        {
            _pendingZonePreset = null;
            SelectedZonePreset = "Custom";
            ActiveEffectName = GetEffectDisplayName(_lightingEffectTag, "Custom");
            SelectedHexColor = hexColor;
            ScheduleKeyboardLightingCommit();
            NotifySecondaryLightingState();
        }

        public void DiscardPendingZonePreset()
        {
            _pendingZonePreset = null;
            SelectedZonePreset = "Custom";
            ActiveEffectName = GetEffectDisplayName(_lightingEffectTag, "Custom");
        }

        internal bool IsKeyboardModeFollowForFn(LightingConfig lighting, LightingDeviceInfo? keyboardDevice)
        {
            if (IsSoftwareEffectTag(_lightingEffectTag))
                return false;

            if (SelectedLightingDevice is not null
                && keyboardDevice is not null
                && SelectedLightingDevice.Id == keyboardDevice.Id)
            {
                return IsModeKeyFollowMode
                    || string.Equals(_lightingEffectTag, "MODE", StringComparison.OrdinalIgnoreCase)
                    || string.Equals(_lightingEffectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase);
            }

            if (keyboardDevice?.HasNamedKeys == true)
                return !lighting.Devices.TryGetValue(keyboardDevice.Id, out var keyboardProfile)
                    || ModeKeyLighting.IsFollowMode(keyboardProfile.Mode);

            return string.Equals(_lightingEffectTag, "MODE", StringComparison.OrdinalIgnoreCase)
                || string.Equals(_lightingEffectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase);
        }

        [RelayCommand]
        public void StepKeyboardBrightness(int delta)
        {
            if (delta == 0)
                return;

            _dispatcher.InvokeAsync(() =>
            {
                if (_disposed)
                    return;

                var lighting = ConfigurationService.Instance.GetLightingSettings();
                var keyboardDevice = LightingDevices?.FirstOrDefault(d => d.Kind.Equals("Keyboard", StringComparison.OrdinalIgnoreCase));
                if (IsKeyboardModeFollowForFn(lighting, keyboardDevice))
                {
                    StepSharedModeBrightness(delta);
                    DiagnosticMessage = $"Mode Lighting Brightness: {ModeLightingBrightness}%";
                    return;
                }

                int current = KeyboardBrightnessForFn(lighting, keyboardDevice);
                int next = TryReadFnHardwareBrightness(delta, current, out int confirmed)
                    ? confirmed
                    : StepFnBrightness(current, delta);
                _isSyncingRgbBrightness = true;
                RgbBrightness = next;
                _isSyncingRgbBrightness = false;
                if (_lightingStudio is not null)
                    _lightingStudio.Host.Settings.Brightness = next;
                if (SelectedLightingDevice?.Kind == "Keyboard")
                {
                    // Reflect the firmware rung exactly, even on a USB editor whose
                    // ordinary slider uses two-percent increments.
                    _deviceLightingBrightness = next;
                    OnPropertyChanged(nameof(DeviceLightingBrightness));
                }

                LightingWork work = LightingWork.Brightness | LightingWork.Save;
                if (!IsKeyboardLightingEnabled && delta > 0 && next > 0)
                {
                    _isLoadingLighting = true;
                    try { IsKeyboardLightingEnabled = true; }
                    finally { _isLoadingLighting = false; }
                    work = LightingWork.Keyboard | LightingWork.Save;
                }

                NoteUserLightingSelectionChanged();
                _fnKeyboardBrightnessSave = QueueLighting(work);
                DiagnosticMessage = $"Keyboard Brightness: {next}%";
                AppLogger.Log($"TurboKey: Fn brightness {next}% saved");
            });
        }

        internal bool TryReadFnHardwareBrightness(int delta, int fallbackCurrent, out int confirmed)
        {
            confirmed = fallbackCurrent;
            if (!_hw.TryGetKeyboardBacklightStatus(out var ecStatus))
                return false;
            if (ecStatus.Brightness is < 0 or > 100)
                return false;
            // If the keyboard is idle-dimmed off (Enabled=false, Brightness=0) while pressing Fn Up,
            // do not treat idle-off as 0%; fall back to stepping from the last confirmed value.
            if (!ecStatus.Enabled && ecStatus.Brightness == 0 && delta > 0)
                return false;
            // If KeyboardHook intercepted Fn+F11/F12 before EC processed it, hardware readback stays
            // unchanged at fallbackCurrent; step explicitly instead of cancelling the user press.
            if ((delta < 0 && ecStatus.Brightness >= fallbackCurrent && fallbackCurrent > 0)
                || (delta > 0 && ecStatus.Brightness <= fallbackCurrent && fallbackCurrent < 100))
                return false;
            confirmed = ecStatus.Brightness;
            return true;
        }

        private Task? _fnKeyboardBrightnessSave;

        internal int KeyboardBrightnessForFn(LightingConfig lighting, LightingDeviceInfo? keyboardDevice)
        {
            if (IsSoftwareEffectTag(_lightingEffectTag))
                return RgbBrightness;
            if (SelectedLightingDevice?.Kind == "Keyboard" && IsDeviceLightingEditorVisible)
                return DeviceLightingBrightness;
            // The per-key profile remains authoritative while another device's editor is open.
            if (keyboardDevice?.HasNamedKeys == true && lighting.Devices.TryGetValue(keyboardDevice.Id, out var profile))
                return _fnKeyboardBrightnessSave is { IsCompleted: false } ? RgbBrightness : profile.Brightness;
            return RgbBrightness;
        }

        private readonly FnBrightnessEventFilter _fnBrightnessEvents = new();
        public void HandleFnBrightness(int delta, string source)
        {
            if (_fnBrightnessEvents.Accept(source, delta, Environment.TickCount64))
                StepKeyboardBrightness(delta);
        }

        internal static int StepFnBrightness(int brightness, int steps)
        {
            int current = Math.Clamp(brightness, 0, 100);
            if (steps == 0) return current;
            // Fn uses the firmware's 0/25/50/75/100 ladder. The first press
            // reaches the next rung in that direction, even from a slider value.
            long rung = steps > 0 ? current / 25L + steps
                : (current + 24L) / 25L + steps;
            return (int)Math.Clamp(rung * 25, 0, 100);
        }

        public static bool TryGetZonePresetColors(string? presetName, out Color[] colors, out string displayName)
        {
            Color z1, z2, z3, z4;
            switch (presetName?.ToLowerInvariant())
            {
                case "mode":
                    var (mz1, mz2, mz3, mz4) = ModeKeyLighting.GetZoneColors(0x01); // Balanced default
                    z1 = ColorTranslator.FromHtml(mz1);
                    z2 = ColorTranslator.FromHtml(mz2);
                    z3 = ColorTranslator.FromHtml(mz3);
                    z4 = ColorTranslator.FromHtml(mz4);
                    displayName = "Mode Preset";
                    break;
                case "predator":
                    z1 = z2 = z3 = z4 = ColorTranslator.FromHtml("#00AEC7");
                    displayName = "Predator Preset";
                    break;
                case "stealth":
                    z1 = Color.White; z2 = Color.White; z3 = Color.White; z4 = Color.White;
                    displayName = "Stealth White Preset";
                    break;
                case "nord":
                    z1 = ColorTranslator.FromHtml("#88C0D0");
                    z2 = ColorTranslator.FromHtml("#81A1C1");
                    z3 = ColorTranslator.FromHtml("#5E81AC");
                    z4 = ColorTranslator.FromHtml("#BF616A");
                    displayName = "Nord Preset";
                    break;
                case "gruvbox":
                    z1 = ColorTranslator.FromHtml("#FB4934");
                    z2 = ColorTranslator.FromHtml("#FE8019");
                    z3 = ColorTranslator.FromHtml("#FABD2F");
                    z4 = ColorTranslator.FromHtml("#B8BB26");
                    displayName = "Gruvbox Preset";
                    break;
                case "fireice":
                    z1 = ColorTranslator.FromHtml("#00E5FF");
                    z2 = ColorTranslator.FromHtml("#0077B6");
                    z3 = ColorTranslator.FromHtml("#FFB703");
                    z4 = ColorTranslator.FromHtml("#E71D36");
                    displayName = "Fire & Ice Preset";
                    break;
                case "synthwave":
                    z1 = ColorTranslator.FromHtml("#FF79C6");
                    z2 = ColorTranslator.FromHtml("#9D4EDD");
                    z3 = ColorTranslator.FromHtml("#36F9F6");
                    z4 = ColorTranslator.FromHtml("#FEDE5D");
                    displayName = "Synthwave Preset";
                    break;
                case "sakura":
                    z1 = ColorTranslator.FromHtml("#FF8FAB");
                    z2 = ColorTranslator.FromHtml("#FFB3C6");
                    z3 = ColorTranslator.FromHtml("#FFFFFF");
                    z4 = ColorTranslator.FromHtml("#FB6F92");
                    displayName = "Sakura Preset";
                    break;
                case "aurora":
                    z1 = ColorTranslator.FromHtml("#00FFCC");
                    z2 = ColorTranslator.FromHtml("#00B4D8");
                    z3 = ColorTranslator.FromHtml("#5E60CE");
                    z4 = ColorTranslator.FromHtml("#7209B7");
                    displayName = "Aurora Preset";
                    break;
                default:
                    colors = Array.Empty<Color>();
                    displayName = string.Empty;
                    return false;
            }

            colors = new[] { z1, z2, z3, z4 };
            return true;
        }

        [RelayCommand]
        public void ApplyZonePreset(string presetName)
        {
            if (!TryGetZonePresetColors(presetName, out var colors, out var displayName))
                return;

            _pendingZonePreset = colors;
            SelectedZonePreset = presetName;
            IsRgbSyncZonesEnabled = false;
            for (int i = 0; i < 4; i++)
            {
                string hex = ToRgbHex(colors[i]);
                _zoneHexColors[i] = hex;
                _zoneBaseHexColors[i] = hex;
                _zoneBrightnessLevels[i] = string.Equals(hex, "#000000", StringComparison.OrdinalIgnoreCase) ? 0 : 100;
            }
            NotifyZoneColorProperties();
            _isSyncingZoneColor = true;
            SelectedHexColor = _zoneHexColors[Math.Clamp(SelectedRgbZone - 1, 0, 3)];
            _isSyncingZoneColor = false;
            OnPropertyChanged(nameof(SelectedZoneBrightness));
            ActiveEffectName = displayName;
            ScheduleKeyboardLightingCommit();
        }

        public void SetLightingEffect(string tag)
        {
            if (string.IsNullOrWhiteSpace(tag))
                return;
            bool switchingToStatic = string.Equals(tag, "HW:0", StringComparison.OrdinalIgnoreCase) &&
                                     !string.Equals(_lightingEffectTag, "HW:0", StringComparison.OrdinalIgnoreCase);
            _lightingEffectTag = tag;
            if (switchingToStatic)
            {
                _pendingZonePreset = null;
                SelectedZonePreset = "Custom";
            }
            NotifyKeyboardLightingDirection();
            UpdateKeyboardForMode(ActivePowerMode);
            OnPropertyChanged(nameof(LightingEffectTag));
            ActiveEffectName = GetEffectDisplayName(_lightingEffectTag, _selectedZonePreset);
            _lightingStudio?.SyncFromMainViewModel();
            ScheduleKeyboardLightingCommit();
            NotifySecondaryLightingState();
        }

        internal void ScheduleKeyboardPaintedCommit() => ScheduleKeyboardLightingCommit();

        internal void ActivateAnimationPlayback(string animationName)
        {
            LightingAnimationName = animationName;
            PreySense.Helpers.KeyboardActivity.NoteActivity();
            if (_hw is ProductionHardwareService prod)
                prod.LightingEngine.WakeFromInput();
            ScheduleKeyboardLightingCommit();
        }

        private void ScheduleKeyboardLightingCommit() => ScheduleLightingCommit(LightingWork.Keyboard);

        private void ScheduleCoverLightingCommit() => ScheduleLightingCommit(LightingWork.Cover);

        private void ScheduleLightingCommit(LightingWork work, bool isUserEdit = true)
        {
            if (_disposed || _isRestoringSession || _isLoadingLighting || _isApplyingLighting)
                return;
            if (isUserEdit)
                NoteUserLightingSelectionChanged();
            _pendingLightingWork |= work;
            _lightingDebouncer?.Debounce(FlushLightingCommits);
        }

        private void FlushLightingCommits()
        {
            if (_disposed || _isRestoringSession || _isLoadingLighting || _isApplyingLighting)
                return;

            var work = _pendingLightingWork;
            _pendingLightingWork = LightingWork.None;
            if (work != LightingWork.None)
                _ = QueueLighting(work | LightingWork.Save);
        }

        private int _startupLightingRan;

        public Task ApplyStartupLightingAsync()
        {
            if (_disposed)
                return Task.CompletedTask;

            if (Interlocked.CompareExchange(ref _startupLightingRan, 1, 0) != 0)
                return Task.CompletedTask;

            return Task.Run(async () =>
            {
                AppLogger.Log("ApplyStartupLighting: applying lighting from JSON once.");

                bool clientConnected = false;
                try
                {
                    if (_hw.IsRgbAvailable)
                    {
                        clientConnected = true;
                    }
                    else
                    {
                        // Prefer WM_DEVICECHANGE; pulse every 2s only until first open or timeout
                        // (covers late CreateFile without re-enumerating SetupDi at 2 Hz).
                        using var cts = new System.Threading.CancellationTokenSource(TimeSpan.FromSeconds(15));
                        while (!_disposed && !cts.IsCancellationRequested)
                        {
                            var arrival = PreySense.Core.Hardware.HidArrivalHub.WaitAsync(cts.Token);
                            var pulse = Task.Delay(2000, cts.Token);
                            try
                            {
                                await Task.WhenAny(arrival, pulse).ConfigureAwait(false);
                            }
                            catch (OperationCanceledException)
                            {
                                break;
                            }

                            if (_disposed) return;
                            if (_hw.IsRgbAvailable)
                            {
                                clientConnected = true;
                                break;
                            }
                        }
                    }
                }
                catch (Exception ex)
                {
                    AppLogger.Log($"ApplyStartupLighting: RGB wait failed: {ex.Message}");
                }

                if (_disposed)
                    return;

                try
                {
                    if (!clientConnected)
                    {
                        AppLogger.Log("ApplyStartupLighting: keyboard RGB unavailable.");
                        if (_hw.IsCoverLightingAvailable)
                            await _dispatcher.InvokeAsync(() => IsCoverSyncWithKeyboard
                                ? QueueLighting(LightingWork.Cover) : Task.CompletedTask).Task.Unwrap();
                        await RestoreExtendedLightingAfterAsync(Task.CompletedTask);
                        return;
                    }

                    await ApplySavedLightingAsync().ConfigureAwait(false);
                    AppLogger.Log("ApplyStartupLighting: applied once from JSON.");
                }
                catch (Exception ex)
                {
                    AppLogger.Log($"ApplyStartupLighting error: {ex.Message}");
                    await RestoreExtendedLightingAfterAsync(Task.CompletedTask);
                }
            });
        }

        public bool TryGetKeyboardBacklightStatusForDiagnostics(out PreySense.Core.Hardware.AcerEcHidBacklight.Status status) =>
            _hw.TryGetKeyboardBacklightStatus(out status);

        public string BacklightTimeoutOwnerForDiagnostics => _hw.BacklightTimeoutOwner;

        internal Task ApplySavedLightingAsync()
        {
            if (_disposed) return Task.CompletedTask;
            if (_dispatcher != null && !_dispatcher.CheckAccess())
                return _dispatcher.InvokeAsync(ApplySavedLightingAsync).Task.Unwrap();
            return RestoreExtendedLightingAfterAsync(
                QueueLighting(LightingWork.Keyboard | LightingWork.Cover | LightingWork.Restore), primaryIncluded: true);
        }

        public void LoadRgbSettings(PreySenseConfig? initialConfig = null)
        {
            _isLoadingLighting = true;
            try
            {
                var lighting = initialConfig?.Lighting ?? PreySense.Core.Configuration.ConfigurationService.Instance.GetLightingSettings();
                var kbd = lighting.Keyboard;
                bool isModeEffect = string.Equals(kbd.EffectTag, "MODE", StringComparison.OrdinalIgnoreCase)
                    || string.Equals(kbd.EffectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase);
                _hw.NoteKeyboardBrightness((byte)Math.Clamp(isModeEffect ? lighting.ModeBrightness : SnapBrightness(kbd.Brightness), 0, 100));
                LoadKeyboardModeColors(lighting.PowerModeColors);
                _keyboardLightingDirection = kbd.Direction;
                OnPropertyChanged(nameof(KeyboardLightingDirection));
                _isSyncingRgbBrightness = true;
                RgbBrightness = SnapBrightness(kbd.Brightness);
                _isSyncingRgbBrightness = false;
                IsKeyboardLightingEnabled = kbd.Enabled;
                RgbSpeed = SnapBrightness(kbd.Speed);
                KbdTimeoutSeconds = Math.Clamp(kbd.BacklightTimeoutSeconds, 0, 120);
                SelectedRgbZone = Math.Clamp(kbd.SelectedZone, 1, 4);
                IsRgbSyncZonesEnabled = kbd.SyncZones;
                _zoneHexColors[0] = NormalizeHex(kbd.Zone1ColorHex);
                _zoneHexColors[1] = NormalizeHex(kbd.Zone2ColorHex);
                _zoneHexColors[2] = NormalizeHex(kbd.Zone3ColorHex);
                _zoneHexColors[3] = NormalizeHex(kbd.Zone4ColorHex);
                for (int i = 0; i < 4; i++)
                {
                    bool hasBase = kbd.ZoneBaseColors is { Length: >= 4 } && !string.IsNullOrWhiteSpace(kbd.ZoneBaseColors[i]);
                    _zoneBaseHexColors[i] = hasBase ? NormalizeHex(kbd.ZoneBaseColors![i]) : _zoneHexColors[i];
                    _zoneBrightnessLevels[i] = kbd.ZoneBrightness is { Length: >= 4 }
                        ? SnapBrightness(kbd.ZoneBrightness[i])
                        : (string.Equals(_zoneHexColors[i], "#000000", StringComparison.OrdinalIgnoreCase) ? 0 : 100);
                }
                NotifyZoneColorProperties();
                OnPropertyChanged(nameof(SelectedZoneBrightness));
                OnPropertyChanged(nameof(SelectedZoneBrightnessLabel));
                SelectedHexColor = _zoneHexColors[Math.Clamp(SelectedRgbZone - 1, 0, 3)];
                SecondaryHexColor = NormalizeHex(kbd.SecondaryColorHex);
                ThirdHexColor = NormalizeHex(kbd.ThirdColorHex);
                FourthHexColor = NormalizeHex(kbd.FourthColorHex);
                IsLightingAutoColor = kbd.AutoColor;
                LightingOverlayEffectId = kbd.OverlayEffectId;
                OverlayHexColor = NormalizeHex(kbd.OverlayColorHex);
                OverlaySecondaryHexColor = NormalizeHex(kbd.OverlaySecondaryColorHex);
                OverlayThirdHexColor = NormalizeHex(kbd.OverlayThirdColorHex);
                OverlayFourthHexColor = NormalizeHex(kbd.OverlayFourthColorHex);
                IsOverlayAutoColor = kbd.OverlayAutoColor;
                LightingAnimationName = kbd.AnimationName;
                if (kbd.PaintedKeys is { Count: > 0 })
                {
                    PreySense.Lighting.Effects.Painted.Fill(PreySense.Lighting.Rgb.Black);
                    foreach (var (keyLabel, hex) in kbd.PaintedKeys)
                    {
                        if (PreySense.Lighting.Layout.KeyMap.Find(keyLabel) is { } key
                            && PreySense.Lighting.Rgb.TryParse(hex, out var rgb))
                        {
                            PreySense.Lighting.Effects.Painted[key.Cell] = rgb;
                        }
                    }
                }
                _lightingEffectTag = string.IsNullOrWhiteSpace(kbd.EffectTag) ? "MODE" : kbd.EffectTag;
                string preset = string.IsNullOrWhiteSpace(kbd.PresetTheme) ? "Mode" : kbd.PresetTheme;
                if (string.Equals(preset, "None", StringComparison.OrdinalIgnoreCase))
                    preset = "Custom";
                bool isStaticEffect = string.Equals(_lightingEffectTag, "HW:0", StringComparison.OrdinalIgnoreCase);
                string fallbackPreset = isStaticEffect ? "Custom" : "Mode";
                SelectedZonePreset = IsValidZonePreset(preset) &&
                    !(isStaticEffect && string.Equals(preset, "Mode", StringComparison.OrdinalIgnoreCase))
                    ? preset
                    : fallbackPreset;
                _pendingZonePreset = null;
                ActiveEffectName = GetEffectDisplayName(_lightingEffectTag, _selectedZonePreset);
                OnPropertyChanged(nameof(LightingEffectTag));
                NotifyKeyboardLightingDirection();
                EnsureLightingCapabilitiesHooked();
            }
            catch (Exception ex)
            {
                AppLogger.Log($"LoadRgbSettings: {ex.Message}");
            }
            finally
            {
                _isLoadingLighting = false;
            }
        }

        private void RememberZoneColor(string hex, bool allZones)
        {
            string normalized = NormalizeHex(hex);
            bool isBlack = string.Equals(normalized, "#000000", StringComparison.OrdinalIgnoreCase);
            if (allZones)
            {
                for (int i = 0; i < 4; i++)
                {
                    _zoneHexColors[i] = normalized;
                    if (!isBlack || string.Equals(_zoneBaseHexColors[i], "#000000", StringComparison.OrdinalIgnoreCase))
                        _zoneBaseHexColors[i] = normalized;
                    _zoneBrightnessLevels[i] = isBlack ? 0 : 100;
                }
                NotifyZoneColorProperties();
                OnPropertyChanged(nameof(SelectedZoneBrightness));
                return;
            }

            int idx = Math.Clamp(SelectedRgbZone - 1, 0, 3);
            _zoneHexColors[idx] = normalized;
            if (!isBlack || string.Equals(_zoneBaseHexColors[idx], "#000000", StringComparison.OrdinalIgnoreCase))
                _zoneBaseHexColors[idx] = normalized;
            _zoneBrightnessLevels[idx] = isBlack ? 0 : 100;
            NotifyZoneColorProperties(idx);
            OnPropertyChanged(nameof(SelectedZoneBrightness));
        }

        private void NotifyZoneColorProperties(int? zoneIndex = null)
        {
            if (_zoneColorChoices is { } choices)
                for (int i = 0; i < choices.Length; i++)
                    if (zoneIndex is null || zoneIndex == i) choices[i].ColorHex = _zoneHexColors[i];
            if (zoneIndex is null)
            {
                OnPropertyChanged(nameof(Zone1HexColor));
                OnPropertyChanged(nameof(Zone2HexColor));
                OnPropertyChanged(nameof(Zone3HexColor));
                OnPropertyChanged(nameof(Zone4HexColor));
                OnPropertyChanged(nameof(Zone1Foreground));
                OnPropertyChanged(nameof(Zone2Foreground));
                OnPropertyChanged(nameof(Zone3Foreground));
                OnPropertyChanged(nameof(Zone4Foreground));
                return;
            }

            switch (zoneIndex.Value)
            {
                case 0:
                    OnPropertyChanged(nameof(Zone1HexColor));
                    OnPropertyChanged(nameof(Zone1Foreground));
                    break;
                case 1:
                    OnPropertyChanged(nameof(Zone2HexColor));
                    OnPropertyChanged(nameof(Zone2Foreground));
                    break;
                case 2:
                    OnPropertyChanged(nameof(Zone3HexColor));
                    OnPropertyChanged(nameof(Zone3Foreground));
                    break;
                default:
                    OnPropertyChanged(nameof(Zone4HexColor));
                    OnPropertyChanged(nameof(Zone4Foreground));
                    break;
            }
        }

        private static string ToRgbHex(Color color) => $"#{color.R:X2}{color.G:X2}{color.B:X2}";

        private static Color ParseColorOrDefault(string? hex)
        {
            if (string.IsNullOrWhiteSpace(hex))
                return Color.FromArgb(0x00, 0xAE, 0xC7);

            string value = hex.Trim();
            if (value.Length == 6 && !value.StartsWith('#'))
                value = "#" + value;

            try
            {
                return ColorTranslator.FromHtml(value);
            }
            catch
            {
                return Color.FromArgb(0x00, 0xAE, 0xC7);
            }
        }

        private static string NormalizeHex(string? hex) => ToRgbHex(ParseColorOrDefault(hex));

        internal static string ContrastForegroundHex(string hex)
        {
            try
            {
                var c = ColorTranslator.FromHtml(hex);
                static double Linear(byte channel)
                {
                    double value = channel / 255.0;
                    return value <= 0.04045 ? value / 12.92 : Math.Pow((value + 0.055) / 1.055, 2.4);
                }
                double luminance = 0.2126 * Linear(c.R) + 0.7152 * Linear(c.G) + 0.0722 * Linear(c.B);
                return luminance > 0.179 ? "#111111" : "#F5F5F5";
            }
            catch
            {
                return "#F5F5F5";
            }
        }

        public void UpdateKeyboardForMode(byte mode)
        {
            if (_disposed || _zoneHexColors == null || _lightingEffectTag == null) return;
            if (_lightingEffectTag.Equals("MODE", StringComparison.OrdinalIgnoreCase) ||
                _lightingEffectTag.Equals("HW:Mode", StringComparison.OrdinalIgnoreCase))
            {
                var (z1, z2, z3, z4) = ModeKeyLighting.GetZoneColors(mode, _keyboardPowerModeColors);
                _zoneHexColors[0] = z1;
                _zoneHexColors[1] = z2;
                _zoneHexColors[2] = z3;
                _zoneHexColors[3] = z4;
                NotifyZoneColorProperties();
                _isSyncingZoneColor = true;
                SelectedHexColor = _zoneHexColors[Math.Clamp(SelectedRgbZone - 1, 0, 3)];
                _isSyncingZoneColor = false;
                ActiveEffectName = LocalizationService.Get("Mode");
                if (IsCoverSyncWithKeyboard || CoverLightingMode == 4)
                    NotifySecondaryLightingState();
                ScheduleLightingCommit(LightingWork.Keyboard, isUserEdit: false);
            }
            else if (CoverLightingMode == 4)
            {
                NotifySecondaryLightingState();
                ScheduleLightingCommit(LightingWork.Cover, isUserEdit: false);
            }
        }

        private static bool IsValidZonePreset(string preset) => preset is
            "Mode" or "Custom" or "None" or "Predator" or "Stealth" or
            "Nord" or "Gruvbox" or "FireIce" or "Synthwave" or "Sakura" or "Aurora";

        private string GetEffectDisplayName(string effectTag, string preset)
        {
            if (effectTag.Equals("MODE", StringComparison.OrdinalIgnoreCase) ||
                effectTag.Equals("HW:Mode", StringComparison.OrdinalIgnoreCase))
                return LocalizationService.Get("Mode");

            if (effectTag.StartsWith("RS:", StringComparison.Ordinal))
            {
                string effectId = effectTag[3..];
                if (Controls.Lighting.LocalLightingEditorHost.ResourceKeyForEffectId(effectId) is { } key)
                {
                    string localized = LocalizationService.Get(key);
                    if (!string.Equals(localized, key, StringComparison.Ordinal))
                        return localized;
                }
                string raw = PreySense.Lighting.Effects.Find(effectId)?.Name ?? effectId;
                return Controls.Lighting.LocalLightingEditorHost.TitleCaseEffectName(raw);
            }

            if (effectTag.StartsWith("DYN:", StringComparison.Ordinal))
            {
                string mapped = LightingEditorViewModel.LegacyDynToEffectId(effectTag[4..], isZone: false);
                if (Controls.Lighting.LocalLightingEditorHost.ResourceKeyForEffectId(mapped) is { } key)
                {
                    string localized = LocalizationService.Get(key);
                    if (!string.Equals(localized, key, StringComparison.Ordinal))
                        return localized;
                }
                string raw = PreySense.Lighting.Effects.Find(mapped)?.Name ?? effectTag[4..];
                return Controls.Lighting.LocalLightingEditorHost.TitleCaseEffectName(raw);
            }

            if (effectTag.StartsWith("HW:", StringComparison.Ordinal) &&
                int.TryParse(effectTag[3..], out int mode))
            {
                var perKey = LightingDevices.FirstOrDefault(d => d.EditorKind == LightingEditorKind.PerKeyKeyboard);
                if (perKey != null)
                {
                    if (mode == 0) return LocalizationService.Get("Static");
                    if (perKey.Modes.FirstOrDefault(m => m.Value == mode) is { } selected)
                        return LocalizeSecondaryModeName(selected.Name);
                }
                string[] hwNames = { "Static", "Breathing", "Neon", "Wave", "Ripple", "Zoom", "Snake", "Disco" };
                if (mode == 0 && !string.IsNullOrWhiteSpace(preset) &&
                    !preset.Equals("None", StringComparison.OrdinalIgnoreCase) &&
                    !preset.Equals("Custom", StringComparison.OrdinalIgnoreCase))
                {
                    return TryGetZonePresetColors(preset, out _, out var name)
                        ? name
                        : System.Globalization.CultureInfo.CurrentCulture.TextInfo.ToTitleCase(preset.ToLowerInvariant()) + " Preset";
                }
                return mode >= 0 && mode < hwNames.Length ? LocalizeSecondaryModeName(hwNames[mode]) : $"Hardware ({mode})";
            }

            return LocalizationService.Get("Static");
        }

    }
}
