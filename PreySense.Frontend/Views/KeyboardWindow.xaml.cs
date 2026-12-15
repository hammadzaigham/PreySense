using System;
using System.Collections;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.Linq;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Controls.Lighting;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Rgb;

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
    private MainViewModel? _boundVm;
    private LightingEditorViewModel? _boundStudio;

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
        SizeChanged += (_, _) => UpdateResponsiveEditorLayout();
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

            if (slot == 0
                && currentVm.LightingStudio.IsZoneKeyboard
                && !currentVm.IsRgbSyncZonesEnabled
                && currentVm.SelectedLightingKeys.Count > 1)
            {
                int primaryIndex = currentVm.SelectedZoneColorIndex;
                string hex = rgb.ToHex();
                foreach (var zone in currentVm.SelectedLightingKeys.ToArray())
                {
                    if (zone.Index >= 0 && zone.Index < currentVm.KeyboardZoneCount && zone.Index != primaryIndex)
                    {
                        currentVm.SelectedZoneColorIndex = zone.Index;
                        currentVm.SetZoneColor(hex);
                    }
                }
                if (primaryIndex >= 0 && primaryIndex < currentVm.KeyboardZoneCount)
                    currentVm.SelectedZoneColorIndex = primaryIndex;
            }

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
            UpdateLightingEffectTag(currentVm);
            UpdateActiveTimers();
        };
        GalleryPanel.CustomizeRequested += () =>
        {
            TabBtnLighting.IsChecked = true;
            if (DataContext is MainViewModel currentVm)
            {
                SyncFromViewModel(currentVm);
                UpdateActiveTimers();
            }
        };

        AnimEditorPanel.Initialize(host, studio.Topology);
        AnimEditorPanel.AnimationActivated += anim =>
        {
            if (DataContext is not MainViewModel currentVm) return;
            currentVm.LightingAnimationName = anim.Name;
            var animFx = currentVm.LightingStudio.Host.GetEffects(currentVm.LightingStudio.Topology)
                .FirstOrDefault(e => e.Id == "animation");
            if (animFx != null)
            {
                currentVm.LightingStudio.SelectEffectFromStudio(animFx);
                UpdateLightingEffectTag(currentVm);
                UpdateActiveTimers();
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
            UpdateLightingEffectTag(vm);
            UpdatePreviewSnapshot(vm);
            UpdateResponsiveEditorLayout();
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
        double workHeight = GetMonitorWorkAreaHeightDip();
        if (vm.IsWideLightingWindow)
        {
            Width = Math.Min(1040, Math.Max(540, workWidth - 48));
            Height = Math.Min(880, Math.Max(540, workHeight - 48));
            MaxHeight = Math.Max(540, workHeight - 48);
            SizeToContent = SizeToContent.Manual;
        }
        else
        {
            Width = Math.Min(540, Math.Max(420, workWidth - 48));
            MaxHeight = Math.Max(420, workHeight - 48);
            SizeToContent = SizeToContent.Height;
        }
        UpdateResponsiveEditorLayout();
    }

    private void UpdateResponsiveEditorLayout()
    {
        if (CardEffectEditor == null || CardColorEditor == null || ColEditorGap == null || ColEditorRight == null)
            return;

        bool showColors = DataContext is MainViewModel vm && vm.LightingStudio.ShowColorControls;
        double effectiveWidth = double.IsNaN(ActualWidth) || ActualWidth <= 0 ? Width : ActualWidth;

        if (!showColors)
        {
            ColEditorGap.Width = new GridLength(0);
            ColEditorRight.Width = new GridLength(0);
            Grid.SetColumn(CardColorEditor, 0);
            Grid.SetRow(CardColorEditor, 1);
            CardColorEditor.Margin = new Thickness(0);
        }
        else if (effectiveWidth < 760)
        {
            ColEditorGap.Width = new GridLength(0);
            ColEditorRight.Width = new GridLength(0);
            Grid.SetColumn(CardColorEditor, 0);
            Grid.SetRow(CardColorEditor, 1);
            CardColorEditor.Margin = new Thickness(0, 10, 0, 0);
        }
        else
        {
            ColEditorGap.Width = new GridLength(10);
            ColEditorRight.Width = new GridLength(1, GridUnitType.Star);
            Grid.SetColumn(CardColorEditor, 2);
            Grid.SetRow(CardColorEditor, 0);
            CardColorEditor.Margin = new Thickness(0);
        }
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
        string tag = vm.LightingEffectTag ?? "MODE";
        if (MainViewModel.IsSoftwareEffectTag(tag))
            return !string.Equals(tag, "RS:static", StringComparison.OrdinalIgnoreCase)
                && !string.Equals(tag, "RS:custom", StringComparison.OrdinalIgnoreCase);

        if (vm.IsPerKeyKeyboard)
            return !vm.IsModeKeyFollowMode && !vm.IsDirectLightingDeviceMode;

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
            var modeHex = ModeKeyLighting.SharedColorFor(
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
        if (MainViewModel.IsSoftwareEffectTag(vm.LightingEffectTag)
            && !studio.IsDemoAudioEnabled
            && studio.Host is LocalLightingEditorHost localHost
            && IsHardwareEngineRunning(vm))
        {
            localHost.CopyLatestFrame(_previewCells);
            PreviewKeyboard.UpdateLiveFrame(_previewCells);
            return;
        }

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

    private static bool IsHardwareEngineRunning(MainViewModel vm)
    {
        var hw = typeof(MainViewModel).GetField("_hw", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)?.GetValue(vm);
        return hw is ProductionHardwareService prod && prod.LightingEngine.IsLoopActive;
    }

    private void UpdateLightingEffectTag(MainViewModel vm)
    {
        bool wasLoaded = _isLoaded;
        _isLoaded = false;
        try
        {
            SyncStaticPresetSelection(vm);
            vm.LightingStudio.NotifyVisibilityProperties();
            UpdateResponsiveEditorLayout();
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
        if (_boundStudio != null)
            _boundStudio.PropertyChanged -= OnLightingStudioPropertyChanged;
        _boundVm = vm;
        _boundVm.PropertyChanged += OnLightingVmPropertyChanged;
        _boundStudio = vm.LightingStudio;
        _boundStudio.PropertyChanged += OnLightingStudioPropertyChanged;
    }

    private void KeyboardWindow_Closed(object? sender, EventArgs e)
    {
        _livePreviewTimer.Stop();
        GalleryPanel.Shutdown();
        AnimEditorPanel.FlushAndPause();
        PreySense.Core.Hardware.HidArrivalHub.Arrived -= OnLightingDevicesChanged;
        if (_boundStudio != null)
        {
            _boundStudio.PropertyChanged -= OnLightingStudioPropertyChanged;
            _boundStudio = null;
        }
        if (_boundVm == null) return;
        _boundVm.PropertyChanged -= OnLightingVmPropertyChanged;
        _boundVm = null;
        DataContext = null;
    }

    private void OnLightingStudioPropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(LightingEditorViewModel.ShowColorControls) or nameof(LightingEditorViewModel.SelectedEffect))
            UpdateResponsiveEditorLayout();
    }

    private void OnLightingVmPropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (DataContext is not MainViewModel vm) return;

        if (e.PropertyName == nameof(MainViewModel.SelectedHexColor))
        {
            var rgb = LightingRgb.ParseOrDefault(vm.SelectedHexColor, LightingRgb.PredatorTeal);
            StudioColorEditor.SetColors(rgb, vm.LightingStudio.Host.Settings.Color2, vm.LightingStudio.Host.Settings.AutoColor);
        }
        else if (e.PropertyName is nameof(MainViewModel.IsWideLightingWindow) or nameof(MainViewModel.ShowKeyboardLayout) or nameof(MainViewModel.IsUnifiedKeyboardEditorVisible))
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
        else if (e.PropertyName == nameof(MainViewModel.SelectedLightingKey))
        {
            if (vm.LightingStudio.IsZoneKeyboard
                && vm.SelectedLightingKey is { } zoneKey
                && zoneKey.Index >= 0
                && zoneKey.Index < vm.KeyboardZoneCount
                && vm.SelectedZoneColorIndex != zoneKey.Index)
            {
                vm.SelectedZoneColorIndex = zoneKey.Index;
            }
        }
        else if (e.PropertyName is nameof(MainViewModel.ActivePowerMode) or nameof(MainViewModel.LightingEffectTag))
        {
            UpdatePreviewSnapshot(vm);
            UpdateActiveTimers();
        }
    }

    private void ZonePill_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button { Tag: LightingLedEditor zone } || DataContext is not MainViewModel vm)
            return;

        bool control = Keyboard.Modifiers.HasFlag(ModifierKeys.Control);
        if (control)
        {
            PreviewKeyboard.SelectKeyByIndex(zone.Index, control: true);
            if (vm.SelectedLightingKeys.Contains(zone) && zone.Index >= 0 && zone.Index < vm.KeyboardZoneCount)
                vm.SelectedZoneColorIndex = zone.Index;
        }
        else
        {
            vm.SelectedZoneColorIndex = zone.Index;
            PreviewKeyboard.SelectKeyByIndex(zone.Index, control: false);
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

    private void BtnOpenGallery_Click(object sender, RoutedEventArgs e)
    {
        TabBtnGallery.IsChecked = true;
    }

    private void BtnFavoriteEffect_Click(object sender, RoutedEventArgs e)
    {
        if (DataContext is MainViewModel vm)
            vm.LightingStudio.ToggleSelectedEffectFavorite();
    }

    private void BtnEditAnimations_Click(object sender, RoutedEventArgs e)
    {
        TabBtnAnimations.IsChecked = true;
    }

    private void BtnLightingSettings_Click(object sender, RoutedEventArgs e)
    {
        OpenLightingSettingsDialog();
    }

    private void BtnCustomizeModeColors_Click(object sender, RoutedEventArgs e)
    {
        OpenLightingSettingsDialog();
    }

    private void OpenLightingSettingsDialog()
    {
        if (DataContext is not MainViewModel vm) return;
        new LightingSettingsWindow { Owner = this, DataContext = vm }.ShowDialog();
        UpdatePreviewSnapshot(vm);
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

    private double GetMonitorWorkAreaHeightDip()
    {
        IntPtr hwnd = new WindowInteropHelper(this).Handle;
        if (hwnd != IntPtr.Zero)
        {
            var info = new MonitorInfo { cbSize = Marshal.SizeOf<MonitorInfo>() };
            IntPtr monitor = MonitorFromWindow(hwnd, MonitorDefaultToNearest);
            if (monitor != IntPtr.Zero && GetMonitorInfo(monitor, ref info))
            {
                double dpiScaleY = VisualTreeHelper.GetDpi(this).DpiScaleY;
                if (dpiScaleY > 0)
                    return (info.rcWork.Bottom - info.rcWork.Top) / dpiScaleY;
            }
        }
        return SystemParameters.WorkArea.Height;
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

public sealed class ZoneStripSelectionConverter : IMultiValueConverter
{
    public object Convert(object[] values, Type targetType, object parameter, CultureInfo culture)
    {
        if (values.Length >= 3 && values[0] is LightingLedEditor item)
        {
            if (values[2] is IList multi && multi.Count > 0)
                return multi.Contains(item);
            if (values[1] is int selectedIndex)
                return item.Index == selectedIndex;
        }
        return false;
    }

    public object[] ConvertBack(object value, Type[] targetTypes, object parameter, CultureInfo culture) =>
        throw new NotSupportedException();
}
