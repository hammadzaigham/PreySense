using System;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Controls.Lighting;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Views;

public partial class KeyboardWindow : Window
{
    private readonly DispatcherTimer _livePreviewTimer;
    private readonly Stopwatch _previewClock = Stopwatch.StartNew();
    private readonly LightingRgb[] _previewCells = new LightingRgb[LightingCellGeometry.CellCount];
    private object? _previewState;
    private string? _previewEffectId;
    private double _lastPreviewTime;

    private bool _isUpdatingHexText;
    private bool _isUpdatingCoverColorWheel;
    private bool _isLoaded;
    private bool _studioInitialized;
    private string _pendingLightingEffectTag = "HW:0";
    private MainViewModel? _boundVm;

    public KeyboardWindow()
    {
        InitializeComponent();

        _livePreviewTimer = new DispatcherTimer(DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(33) };
        _livePreviewTimer.Tick += (_, _) => TickLiveKeyboardPreview();

        Loaded += KeyboardWindow_Loaded;
        SourceInitialized += (_, _) =>
        {
            if (DataContext is MainViewModel vm)
                UpdateLightingWindowWidth(vm);
        };
        IsVisibleChanged += KeyboardWindow_IsVisibleChanged;
        StateChanged += (_, _) => UpdateActiveTimers();
        Closed += KeyboardWindow_Closed;
    }

    private async void KeyboardWindow_IsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (!IsVisible)
        {
            GalleryPanel.SetActive(false);
            AnimEditorPanel.FlushAndPause();
            UpdateActiveTimers();
            return;
        }

        if (!_isLoaded || DataContext is not MainViewModel vm)
            return;

        try
        {
            SyncFromViewModel(vm);
            await vm.DetectLightingDevicesAsync();
            UpdateLightingWindowWidth(vm);
            UpdateActiveTimers();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"KeyboardWindow_IsVisibleChanged: {ex}");
        }
    }

    private async void KeyboardWindow_Loaded(object sender, RoutedEventArgs e)
    {
        if (DataContext is not MainViewModel vm)
            return;

        try
        {
            BindLightingViewModel(vm);
            InitializeStudioPanels(vm);
            SyncFromViewModel(vm);
            UpdateLightingWindowWidth(vm);
            _isLoaded = true;
            PreySense.Core.Hardware.HidArrivalHub.Arrived += OnLightingDevicesChanged;
            await vm.DetectLightingDevicesAsync();
            SyncFromViewModel(vm);
            UpdateLightingWindowWidth(vm);
            UpdateActiveTimers();
        }
        catch (Exception ex)
        {
            AppLogger.Error($"KeyboardWindow_Loaded: {ex}");
        }
    }

    private void InitializeStudioPanels(MainViewModel vm)
    {
        if (_studioInitialized) return;
        _studioInitialized = true;

        var studio = vm.LightingStudio;
        var host = studio.Host;

        StudioColorEditor.AttachHost(host);
        StudioColorEditor.ColorChanged += (slot, rgb) =>
        {
            if (!_isLoaded || DataContext is not MainViewModel currentVm) return;
            var s = currentVm.LightingStudio.Host.Settings;
            currentVm.LightingStudio.UpdateColors(
                slot == 0 ? rgb : s.Color,
                slot == 1 ? rgb : s.Color2,
                s.AutoColor);
            UpdatePreviewSnapshot(currentVm);
        };
        StudioColorEditor.AutoColorChanged += auto =>
        {
            if (!_isLoaded || DataContext is not MainViewModel currentVm) return;
            var s = currentVm.LightingStudio.Host.Settings;
            currentVm.LightingStudio.UpdateColors(s.Color, s.Color2, auto);
        };
        StudioColorEditor.EyedropperToggled += active =>
        {
            if (DataContext is MainViewModel currentVm)
                currentVm.LightingStudio.IsEyedropperActive = active;
        };
        StudioColorEditor.FillAllRequested += rgb =>
        {
            if (DataContext is MainViewModel currentVm)
            {
                currentVm.LightingStudio.FillAllPainted(rgb);
                UpdatePreviewSnapshot(currentVm);
            }
        };
        StudioColorEditor.ClearAllRequested += () =>
        {
            if (DataContext is MainViewModel currentVm)
            {
                currentVm.LightingStudio.FillAllPainted(LightingRgb.Black);
                UpdatePreviewSnapshot(currentVm);
            }
        };

        PreviewKeyboard.KeyColorPicked += (_, mediaColor) =>
        {
            StudioColorEditor.ApplyPickedColor(mediaColor);
        };
        PreviewKeyboard.KeyPainted += (cell, keyName, erase) =>
        {
            if (!_isLoaded || DataContext is not MainViewModel currentVm) return;
            currentVm.LightingStudio.ApplyPaintedColor(cell, keyName, erase);
            UpdatePreviewSnapshot(currentVm);
        };

        GalleryPanel.Initialize(host, studio.Topology);
        GalleryPanel.EffectChosen += fx =>
        {
            if (DataContext is not MainViewModel currentVm) return;
            currentVm.LightingStudio.SelectEffectFromStudio(fx);
            RestoreLightingModeUi(currentVm);
            UpdateActiveTimers();
        };

        AnimEditorPanel.Initialize(host, studio.Topology);
        AnimEditorPanel.AnimationActivated += _ =>
        {
            if (DataContext is not MainViewModel currentVm) return;
            var animFx = currentVm.LightingStudio.Host.GetEffects(currentVm.LightingStudio.Topology)
                .FirstOrDefault(e => e.Id == "animation");
            if (animFx != null)
            {
                currentVm.LightingStudio.SelectEffectFromStudio(animFx);
                RestoreLightingModeUi(currentVm);
            }
        };

        ProfilesPanel.Initialize(
            host,
            name => vm.LightingStudio.CaptureProfile(name),
            profile =>
            {
                vm.LightingStudio.ApplyProfile(profile);
                SyncFromViewModel(vm);
                UpdateActiveTimers();
            });
    }

    private void SyncFromViewModel(MainViewModel vm)
    {
        bool wasLoaded = _isLoaded;
        _isLoaded = false;
        try
        {
            vm.LightingStudio.SyncFromMainViewModel();
            GalleryPanel.UpdateTopology(vm.LightingStudio.Topology);
            AnimEditorPanel.UpdateTopology(vm.LightingStudio.Topology);

            if (TabLightingTarget != null)
                TabLightingTarget.SelectedIndex = vm.IsCoverTabSelected ? 1 : 0;

            var s = vm.LightingStudio.Host.Settings;
            StudioColorEditor.SetColors(s.Color, s.Color2, s.AutoColor);

            switch (vm.CoverLightingMode)
            {
                case 4: ComboCoverMode.SelectedIndex = 0; break;
                case 2: ComboCoverMode.SelectedIndex = 2; break;
                case 3: ComboCoverMode.SelectedIndex = 3; break;
                default: ComboCoverMode.SelectedIndex = 1; break;
            }
            UpdateCoverModePanels(vm.CoverLightingMode);

            _isUpdatingCoverColorWheel = true;
            _isUpdatingHexText = true;
            try
            {
                var drawingColor = System.Drawing.ColorTranslator.FromHtml(vm.CoverHexColor);
                CoverColorWheel.SelectedColor = Color.FromRgb(drawingColor.R, drawingColor.G, drawingColor.B);
                if (TextCoverHexColorInput != null) TextCoverHexColorInput.Text = vm.CoverHexColor;
            }
            catch { }
            finally
            {
                _isUpdatingHexText = false;
                _isUpdatingCoverColorWheel = false;
            }

            SyncCoverPresetSelection(vm);
            RestoreLightingModeUi(vm);
            UpdatePreviewSnapshot(vm);
        }
        finally
        {
            _isLoaded = wasLoaded;
        }
    }

    private void OnLightingDevicesChanged()
    {
        _ = Dispatcher.InvokeAsync(async () =>
        {
            try
            {
                if (IsVisible && DataContext is MainViewModel vm)
                {
                    await vm.DetectLightingDevicesAsync();
                    UpdateLightingWindowWidth(vm);
                }
            }
            catch (Exception ex)
            {
                AppLogger.Error($"OnLightingDevicesChanged: {ex}");
            }
        });
    }

    private void UpdateLightingWindowWidth(MainViewModel vm)
    {
        double workWidth = GetMonitorWorkAreaWidthDip();
        Width = vm.IsWideLightingWindow ? Math.Min(1040, Math.Max(540, workWidth - 48)) : 540;
    }

    private void StudioTab_Checked(object sender, RoutedEventArgs e)
    {
        if (PanelTabLighting == null || PanelTabGallery == null || PanelTabAnimations == null)
            return;

        bool isLighting = ReferenceEquals(sender, TabBtnLighting);
        bool isGallery = ReferenceEquals(sender, TabBtnGallery);
        bool isAnimations = ReferenceEquals(sender, TabBtnAnimations);

        PanelTabLighting.Visibility = isLighting ? Visibility.Visible : Visibility.Collapsed;
        PanelTabGallery.Visibility = isGallery ? Visibility.Visible : Visibility.Collapsed;
        PanelTabAnimations.Visibility = isAnimations ? Visibility.Visible : Visibility.Collapsed;

        if (!isAnimations)
            AnimEditorPanel.FlushAndPause();

        UpdateActiveTimers();
    }

    private void UpdateActiveTimers()
    {
        bool windowVisible = IsVisible && WindowState != WindowState.Minimized;
        bool galleryTab = windowVisible && TabBtnGallery.IsChecked == true && DataContext is MainViewModel { IsUnifiedKeyboardEditorVisible: true };
        GalleryPanel.SetActive(galleryTab);

        bool shouldRunLivePreview = windowVisible
            && TabBtnLighting.IsChecked == true
            && DataContext is MainViewModel vm
            && vm.IsUnifiedKeyboardEditorVisible
            && IsAnimatedEffectActive(vm);

        if (shouldRunLivePreview)
        {
            if (!_livePreviewTimer.IsEnabled)
            {
                _lastPreviewTime = _previewClock.Elapsed.TotalSeconds;
                _livePreviewTimer.Start();
            }
        }
        else
        {
            _livePreviewTimer.Stop();
            if (DataContext is MainViewModel staticVm)
                UpdatePreviewSnapshot(staticVm);
        }
    }

    private static bool IsAnimatedEffectActive(MainViewModel vm)
    {
        if (vm.IsPerKeyKeyboard)
            return !vm.IsModeKeyFollowMode && !vm.IsDirectLightingDeviceMode;

        string tag = vm.LightingEffectTag ?? "MODE";
        if (tag.Equals("MODE", StringComparison.OrdinalIgnoreCase)
            || tag.Equals("HW:Mode", StringComparison.OrdinalIgnoreCase)
            || tag.Equals("HW:0", StringComparison.OrdinalIgnoreCase))
            return false;
        return true;
    }

    private void UpdatePreviewSnapshot(MainViewModel vm)
    {
        if (!vm.IsUnifiedKeyboardEditorVisible) return;

        string tag = vm.LightingEffectTag ?? "MODE";
        bool isFollowMode = vm.IsPerKeyKeyboard
            ? vm.IsModeKeyFollowMode
            : tag.Equals("MODE", StringComparison.OrdinalIgnoreCase) || tag.Equals("HW:Mode", StringComparison.OrdinalIgnoreCase);

        if (isFollowMode)
        {
            var modeHex = PreySense.Rgb.ModeKeyLighting.SharedColorFor(
                PreySense.Core.Configuration.ConfigurationService.Instance.GetCurrent().Lighting.PowerModeColors,
                vm.ActivePowerMode);
            var rgb = LightingRgb.ParseOrDefault(modeHex, LightingRgb.PredatorTeal);
            Array.Fill(_previewCells, rgb);
            PreviewKeyboard.UpdateLiveFrame(_previewCells);
            return;
        }

        if (!IsAnimatedEffectActive(vm))
        {
            PreviewKeyboard.ClearLiveFrame();
            return;
        }

        TickLiveKeyboardPreview();
    }

    private void TickLiveKeyboardPreview()
    {
        if (DataContext is not MainViewModel vm || !vm.IsUnifiedKeyboardEditorVisible)
            return;

        var studio = vm.LightingStudio;
        string effectId = studio.SelectedEffect?.Id ?? studio.Host.Settings.ActiveEffectId;
        if (!string.Equals(_previewEffectId, effectId, StringComparison.OrdinalIgnoreCase))
        {
            _previewEffectId = effectId;
            _previewState = studio.Host.CreatePreviewState(effectId);
        }

        double now = _previewClock.Elapsed.TotalSeconds;
        double dt = Math.Clamp(now - _lastPreviewTime, 0.0, 0.1);
        _lastPreviewTime = now;

        studio.Host.RenderEffectPreview(
            effectId,
            now,
            dt,
            studio.Host.Settings,
            studio.IsDemoAudioEnabled,
            Array.Empty<int>(),
            _previewCells,
            _previewState);

        PreviewKeyboard.UpdateLiveFrame(_previewCells);
    }

    private void RestoreLightingModeUi(MainViewModel vm)
    {
        string tag = vm.LightingEffectTag;
        bool isMode = tag.Equals("MODE", StringComparison.OrdinalIgnoreCase) || tag.Equals("HW:Mode", StringComparison.OrdinalIgnoreCase);
        bool isSoftwareEffect = tag.StartsWith("DYN:", StringComparison.Ordinal);
        bool isHardwareDyn = tag.StartsWith("HW:", StringComparison.Ordinal) && tag != "HW:0" && !isMode;

        int modeIndex = isMode ? 0 : (isSoftwareEffect ? 3 : (isHardwareDyn ? 2 : 1));
        bool wasLoaded = _isLoaded;
        _isLoaded = false;
        try
        {
            if (ComboLightingMode != null)
                ComboLightingMode.SelectedIndex = modeIndex;

            if (PanelModeFollowBanner != null)
                PanelModeFollowBanner.Visibility = modeIndex == 0 ? Visibility.Visible : Visibility.Collapsed;
            if (PanelStaticControls != null)
                PanelStaticControls.Visibility = modeIndex == 1 ? Visibility.Visible : Visibility.Collapsed;
            if (PanelDynamicControls != null)
                PanelDynamicControls.Visibility = modeIndex == 2 ? Visibility.Visible : Visibility.Collapsed;
            if (PanelSoftwareControls != null)
                PanelSoftwareControls.Visibility = modeIndex == 3 ? Visibility.Visible : Visibility.Collapsed;

            SyncStaticPresetSelection(vm);

            if (ComboDynamicSelect != null)
            {
                int defaultDynIndex = 0;
                for (int i = 0; i < ComboDynamicSelect.Items.Count; i++)
                {
                    if (ComboDynamicSelect.Items[i] is ComboBoxItem { Tag: string itemTag }
                        && string.Equals(itemTag, tag, StringComparison.Ordinal))
                    {
                        defaultDynIndex = i;
                        break;
                    }
                }
                ComboDynamicSelect.SelectedIndex = defaultDynIndex;
            }

            if (ComboSoftwareSelect != null)
            {
                int defaultAnimIndex = 0;
                for (int i = 0; i < ComboSoftwareSelect.Items.Count; i++)
                {
                    if (ComboSoftwareSelect.Items[i] is ComboBoxItem { Tag: string itemTag }
                        && string.Equals(itemTag, tag, StringComparison.Ordinal))
                    {
                        defaultAnimIndex = i;
                        break;
                    }
                }
                ComboSoftwareSelect.SelectedIndex = defaultAnimIndex;
            }

            _pendingLightingEffectTag = tag;
            vm.LightingStudio.NotifyVisibilityProperties();
        }
        finally
        {
            _isLoaded = wasLoaded;
        }
    }

    private void SyncStaticPresetSelection(MainViewModel vm)
    {
        if (ComboPresetStatic == null) return;

        int targetIndex = 0;
        string preset = vm.SelectedZonePreset;
        if (!string.IsNullOrWhiteSpace(preset) && !string.Equals(preset, "None", StringComparison.OrdinalIgnoreCase))
        {
            for (int i = 0; i < ComboPresetStatic.Items.Count; i++)
            {
                if (ComboPresetStatic.Items[i] is ComboBoxItem { Tag: string presetTag }
                    && string.Equals(presetTag, preset, StringComparison.OrdinalIgnoreCase))
                {
                    targetIndex = i;
                    break;
                }
            }
        }

        if (ComboPresetStatic.SelectedIndex != targetIndex)
        {
            bool wasLoaded = _isLoaded;
            _isLoaded = false;
            try { ComboPresetStatic.SelectedIndex = targetIndex; }
            finally { _isLoaded = wasLoaded; }
        }
    }

    private void BindLightingViewModel(MainViewModel vm)
    {
        if (_boundVm != null)
            _boundVm.PropertyChanged -= OnLightingVmPropertyChanged;
        _boundVm = vm;
        _boundVm.PropertyChanged += OnLightingVmPropertyChanged;
    }

    private void KeyboardWindow_Closed(object? sender, EventArgs e)
    {
        _livePreviewTimer.Stop();
        GalleryPanel.Shutdown();
        AnimEditorPanel.FlushAndPause();
        PreySense.Core.Hardware.HidArrivalHub.Arrived -= OnLightingDevicesChanged;
        if (_boundVm == null) return;
        _boundVm.PropertyChanged -= OnLightingVmPropertyChanged;
        _boundVm = null;
        DataContext = null;
    }

    private void OnLightingVmPropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (DataContext is not MainViewModel vm) return;

        if (e.PropertyName == nameof(MainViewModel.SelectedHexColor))
        {
            var rgb = LightingRgb.ParseOrDefault(vm.SelectedHexColor, LightingRgb.PredatorTeal);
            StudioColorEditor.SetColors(rgb, vm.LightingStudio.Host.Settings.Color2, vm.LightingStudio.Host.Settings.AutoColor);
        }
        else if (e.PropertyName is nameof(MainViewModel.IsWideLightingWindow) or nameof(MainViewModel.ShowKeyboardLayout))
        {
            UpdateLightingWindowWidth(vm);
        }
        else if (e.PropertyName is nameof(MainViewModel.IsCoverSyncWithKeyboard) or nameof(MainViewModel.CoverLightingMode))
        {
            UpdateCoverModePanels(vm.CoverLightingMode);
        }
        else if (e.PropertyName == nameof(MainViewModel.SelectedZonePreset))
        {
            SyncStaticPresetSelection(vm);
        }
        else if (e.PropertyName is nameof(MainViewModel.ActivePowerMode) or nameof(MainViewModel.LightingEffectTag))
        {
            UpdateActiveTimers();
        }
    }

    private void ComboLightingMode_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_isLoaded) return;

        int selected = ComboLightingMode?.SelectedIndex ?? 0;
        if (PanelModeFollowBanner != null)
            PanelModeFollowBanner.Visibility = selected == 0 ? Visibility.Visible : Visibility.Collapsed;
        if (PanelStaticControls != null)
            PanelStaticControls.Visibility = selected == 1 ? Visibility.Visible : Visibility.Collapsed;
        if (PanelDynamicControls != null)
            PanelDynamicControls.Visibility = selected == 2 ? Visibility.Visible : Visibility.Collapsed;
        if (PanelSoftwareControls != null)
            PanelSoftwareControls.Visibility = selected == 3 ? Visibility.Visible : Visibility.Collapsed;

        if (DataContext is not MainViewModel vm) return;

        if (selected == 0)
        {
            _pendingLightingEffectTag = "MODE";
            vm.SetLightingEffect(_pendingLightingEffectTag);
            vm.UpdateKeyboardForMode(vm.ActivePowerMode);
        }
        else if (selected == 1)
        {
            _pendingLightingEffectTag = "HW:0";
            vm.SetLightingEffect(_pendingLightingEffectTag);
            SyncStaticPresetSelection(vm);
        }
        else if (selected == 2 && ComboDynamicSelect != null)
        {
            if (ComboDynamicSelect.SelectedIndex < 0) ComboDynamicSelect.SelectedIndex = 0;
            if (ComboDynamicSelect.SelectedItem is ComboBoxItem { Tag: string tag })
            {
                _pendingLightingEffectTag = tag;
                vm.SetLightingEffect(tag);
            }
        }
        else if (selected == 3 && ComboSoftwareSelect != null)
        {
            if (ComboSoftwareSelect.SelectedIndex < 0) ComboSoftwareSelect.SelectedIndex = 0;
            if (ComboSoftwareSelect.SelectedItem is ComboBoxItem { Tag: string tag })
            {
                _pendingLightingEffectTag = tag;
                vm.SetLightingEffect(tag);
            }
        }

        UpdateActiveTimers();
    }

    private void ComboDynamicSelect_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_isLoaded) return;
        if (ComboDynamicSelect?.SelectedItem is ComboBoxItem { Tag: string tag } && DataContext is MainViewModel vm)
        {
            _pendingLightingEffectTag = tag;
            vm.SetLightingEffect(tag);
            UpdateActiveTimers();
        }
    }

    private void ComboSoftwareSelect_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_isLoaded) return;
        if (ComboSoftwareSelect?.SelectedItem is ComboBoxItem { Tag: string tag } && DataContext is MainViewModel vm)
        {
            _pendingLightingEffectTag = tag;
            vm.SetLightingEffect(tag);
            UpdateActiveTimers();
        }
    }

    private void ComboPresetStatic_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_isLoaded) return;
        if (ComboPresetStatic?.SelectedItem is ComboBoxItem { Tag: string preset } && DataContext is MainViewModel vm)
        {
            if (string.Equals(preset, "Custom", StringComparison.OrdinalIgnoreCase)
                || string.Equals(preset, "None", StringComparison.OrdinalIgnoreCase))
            {
                if (!string.Equals(vm.SelectedZonePreset, "Custom", StringComparison.OrdinalIgnoreCase))
                    vm.DiscardPendingZonePreset();
                return;
            }
            vm.ApplyZonePresetCommand.Execute(preset);
            var rgb = LightingRgb.ParseOrDefault(vm.SelectedHexColor, LightingRgb.PredatorTeal);
            StudioColorEditor.SetColors(rgb, vm.LightingStudio.Host.Settings.Color2, vm.LightingStudio.Host.Settings.AutoColor);
        }
    }

    private void QuickEffectButton_Click(object sender, RoutedEventArgs e)
    {
        if (sender is Button { Tag: LightingEffectDescriptor fx } && DataContext is MainViewModel vm)
        {
            vm.LightingStudio.SelectEffectFromStudio(fx);
            RestoreLightingModeUi(vm);
            UpdateActiveTimers();
        }
    }

    private void BtnOpenGallery_Click(object sender, RoutedEventArgs e)
    {
        TabBtnGallery.IsChecked = true;
    }

    private void BtnCustomizeModeColors_Click(object sender, RoutedEventArgs e)
    {
        ExpanderLightingSettings.IsExpanded = true;
        ExpanderLightingSettings.BringIntoView();
    }

    private void BrightnessSlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (sender is SettingSliderRow row)
            row.ValueText = $"{Math.Round(e.NewValue):0}%";
    }

    private void NumericSlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (sender is SettingSliderRow row)
            row.ValueText = $"{Math.Round(e.NewValue):0}";
    }

    private void TimeoutSlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (sender is SettingSliderRow row)
        {
            int val = (int)Math.Round(e.NewValue);
            row.ValueText = val == 0 ? LocalizationService.Get("Off") : $"{val}s";
        }
    }

    // ---- Auxiliary / Cover / Shared Mode Controls ----

    private void CoverColorWheel_DraftColorChanged(object? sender, Color color)
    {
        _isUpdatingHexText = true;
        TextCoverHexColorInput.Text = $"#{color.R:X2}{color.G:X2}{color.B:X2}";
        _isUpdatingHexText = false;
    }

    private void CoverColorWheel_ColorChanged(object? sender, Color color)
    {
        if (!_isLoaded || _isUpdatingCoverColorWheel || DataContext is not MainViewModel vm)
            return;

        string hex = $"#{color.R:X2}{color.G:X2}{color.B:X2}";
        vm.CoverHexColor = hex;
        if (ComboCoverPresets != null && ComboCoverPresets.SelectedIndex != 0)
            ComboCoverPresets.SelectedIndex = 0;
        if (!_isUpdatingHexText && TextCoverHexColorInput != null)
        {
            _isUpdatingHexText = true;
            TextCoverHexColorInput.Text = hex;
            _isUpdatingHexText = false;
        }
    }

    private void TextCoverHexColorInput_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (!_isLoaded || _isUpdatingHexText || DataContext is not MainViewModel vm) return;
        string text = TextCoverHexColorInput.Text?.Trim() ?? "";
        if (!text.StartsWith('#')) text = "#" + text;
        if (text.Length == 7)
        {
            try
            {
                var col = (Color)ColorConverter.ConvertFromString(text);
                if (string.Equals(text, vm.CoverHexColor, StringComparison.OrdinalIgnoreCase)) return;
                vm.CoverHexColor = text;
                if (ComboCoverPresets != null && ComboCoverPresets.SelectedIndex != 0)
                    ComboCoverPresets.SelectedIndex = 0;
                _isUpdatingHexText = true;
                _isUpdatingCoverColorWheel = true;
                CoverColorWheel.SelectedColor = col;
                _isUpdatingCoverColorWheel = false;
                _isUpdatingHexText = false;
            }
            catch
            {
                _isUpdatingCoverColorWheel = false;
                _isUpdatingHexText = false;
            }
        }
    }

    private void ComboCoverMode_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_isLoaded) return;
        if (ComboCoverMode?.SelectedItem is ComboBoxItem { Tag: string tag } && DataContext is MainViewModel vm)
        {
            vm.SetCoverModeCommand.Execute(tag);
            if (int.TryParse(tag, out int mode))
                UpdateCoverModePanels(mode);
        }
    }

    private void SyncCoverPresetSelection(MainViewModel vm)
    {
        if (ComboCoverPresets == null) return;
        int targetIndex = 0;
        string hex = (vm.CoverHexColor ?? string.Empty).Trim();
        for (int i = 1; i < ComboCoverPresets.Items.Count; i++)
        {
            if (ComboCoverPresets.Items[i] is not ComboBoxItem { Tag: string tag } ||
                string.Equals(tag, "Custom", StringComparison.OrdinalIgnoreCase))
                continue;

            string presetHex = tag switch
            {
                "Predator" => "#00AEC7", "Fire" => "#FF0033", "Amber" => "#F59E0B", "Neon" => "#FF007F",
                "Matrix" => "#00FF66", "White" => "#FFFFFF", "Purple" => "#8B00FF", "Sunset" => "#FF6B00",
                "Ocean" => "#0077B6", "Sakura" => "#FF8FAB", "Toxic" => "#39FF14", "Lava" => "#FF4500",
                "Midnight" => "#3A0CA3", "Ice" => "#48CAE4", "Vapor" => "#FF71CE", _ => string.Empty
            };
            if (!string.IsNullOrEmpty(presetHex) && string.Equals(hex, presetHex, StringComparison.OrdinalIgnoreCase))
            {
                targetIndex = i;
                break;
            }
            if (i == 1 && string.IsNullOrEmpty(hex)) targetIndex = 1;
        }

        if (ComboCoverPresets.SelectedIndex != targetIndex)
        {
            bool wasLoaded = _isLoaded;
            _isLoaded = false;
            try { ComboCoverPresets.SelectedIndex = targetIndex; }
            finally { _isLoaded = wasLoaded; }
        }
    }

    private void ComboCoverPresets_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_isLoaded) return;
        if (ComboCoverPresets?.SelectedItem is ComboBoxItem { Tag: string preset } &&
            !string.Equals(preset, "Custom", StringComparison.OrdinalIgnoreCase) &&
            !string.Equals(preset, "None", StringComparison.OrdinalIgnoreCase) &&
            DataContext is MainViewModel vm)
        {
            _isUpdatingCoverColorWheel = true;
            _isUpdatingHexText = true;
            try
            {
                vm.ApplyCoverPresetCommand.Execute(preset);
                var drawingColor = System.Drawing.ColorTranslator.FromHtml(vm.CoverHexColor);
                CoverColorWheel.SelectedColor = Color.FromRgb(drawingColor.R, drawingColor.G, drawingColor.B);
                if (TextCoverHexColorInput != null) TextCoverHexColorInput.Text = vm.CoverHexColor;
            }
            finally
            {
                _isUpdatingHexText = false;
                _isUpdatingCoverColorWheel = false;
            }
        }
    }

    private void UpdateCoverModePanels(int coverMode)
    {
        bool isStatic = coverMode == 1;
        bool isMode = coverMode == 4;
        bool sync = DataContext is MainViewModel vm && vm.IsCoverSyncWithKeyboard;
        if (PanelCoverColorWheel != null)
            PanelCoverColorWheel.Visibility = (isStatic && !sync && !isMode) ? Visibility.Visible : Visibility.Collapsed;
        if (PanelCoverSpeed != null)
            PanelCoverSpeed.Visibility = (!isStatic && !sync && !isMode) ? Visibility.Visible : Visibility.Collapsed;
    }

    private void DeviceKeyColor_Picked(object? sender, Color color)
    {
        if (DataContext is MainViewModel vm)
            vm.SetSelectedLightingKeysColor($"#{color.R:X2}{color.G:X2}{color.B:X2}");
    }

    private void DeviceColorWheel_DraftColorChanged(object? sender, Color color)
    {
        TextDeviceHexColorInput.Text = $"#{color.R:X2}{color.G:X2}{color.B:X2}";
    }

    private void IndividualLightingColorWheel_DraftColorChanged(object? sender, Color color)
    {
        TextIndividualHexColorInput.Text = $"#{color.R:X2}{color.G:X2}{color.B:X2}";
    }

    private void ModeColorWheel_DraftColorChanged(object? sender, Color color)
    {
        TextModeHexColor.Text = $"#{color.R:X2}{color.G:X2}{color.B:X2}";
    }

    private double GetMonitorWorkAreaWidthDip()
    {
        IntPtr hwnd = new WindowInteropHelper(this).Handle;
        if (hwnd != IntPtr.Zero)
        {
            var info = new MonitorInfo { cbSize = Marshal.SizeOf<MonitorInfo>() };
            IntPtr monitor = MonitorFromWindow(hwnd, MonitorDefaultToNearest);
            if (monitor != IntPtr.Zero && GetMonitorInfo(monitor, ref info))
            {
                double dpiScaleX = VisualTreeHelper.GetDpi(this).DpiScaleX;
                if (dpiScaleX > 0)
                    return (info.rcWork.Right - info.rcWork.Left) / dpiScaleX;
            }
        }
        return SystemParameters.WorkArea.Width;
    }

    private const uint MonitorDefaultToNearest = 2;

    [StructLayout(LayoutKind.Sequential)]
    private struct RectNative { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    private struct MonitorInfo
    {
        public int cbSize;
        public RectNative rcMonitor;
        public RectNative rcWork;
        public uint dwFlags;
    }

    [DllImport("user32.dll")] private static extern IntPtr MonitorFromWindow(IntPtr window, uint flags);
    [DllImport("user32.dll", CharSet = CharSet.Auto)] private static extern bool GetMonitorInfo(IntPtr hMonitor, ref MonitorInfo lpmi);
}
