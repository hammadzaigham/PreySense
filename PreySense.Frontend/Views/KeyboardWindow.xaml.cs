using System;
using System.Collections;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.Linq;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Data;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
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

    private bool _isLoaded;
    private bool _studioInitialized;
    private bool _galleryInitialized;
    private bool _animInitialized;
    private bool _isGeneratingAnimation;
    private MainViewModel? _boundVm;
    private LightingEditorViewModel? _boundStudio;
    private PreySense.Lighting.Engine.UnifiedLightingEngine? _boundEngine;

    public KeyboardWindow()
    {
        InitializeComponent();
        OverlaySettingsPopup.CustomPopupPlacementCallback = PlaceOverlaySettingsPopup;

        _livePreviewTimer = new DispatcherTimer(DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(33) };
        _livePreviewTimer.Tick += (_, _) => TickLiveKeyboardPreview();

        Loaded += KeyboardWindow_Loaded;
        SourceInitialized += (_, _) =>
        {
            if (DataContext is MainViewModel vm)
                UpdateLightingWindowWidth(vm);
        };
        LocationChanged += (_, _) => OverlaySettingsPopup.IsOpen = false;
        DpiChanged += (_, e) =>
        {
            if (ReferenceEquals(e.OriginalSource, this))
                OverlaySettingsPopup.IsOpen = false;
        };
        Deactivated += (_, _) =>
        {
            if (!OverlaySettingsHost.IsKeyboardFocusWithin && !OverlaySettingsHost.IsMouseOver)
                OverlaySettingsPopup.IsOpen = false;
        };
        OverlaySettingsHost.IsKeyboardFocusWithinChanged += (_, e) =>
        {
            if (OverlaySettingsPopup.IsOpen && e.NewValue is false && !IsActive && !OverlaySettingsHost.IsMouseOver)
                OverlaySettingsPopup.IsOpen = false;
        };
        PreviewMouseDown += (_, _) =>
        {
            if (OverlaySettingsPopup.IsOpen && !BtnOverlaySettings.IsMouseOver && !OverlaySettingsHost.IsMouseOver)
                OverlaySettingsPopup.IsOpen = false;
        };
        SizeChanged += (_, _) => UpdateResponsiveEditorLayout();
        Activated += (_, _) => WakeIdleLightingIfNeeded(DataContext as MainViewModel);
        IsVisibleChanged += KeyboardWindow_IsVisibleChanged;
        StateChanged += (_, _) => UpdateActiveTimers();
        Closed += KeyboardWindow_Closed;
    }

    private void WakeIdleLightingIfNeeded(MainViewModel? vm)
    {
        if (vm is null || !IsVisible || !vm.IsKeyboardLightingEnabled || !MainViewModel.IsSoftwareEffectTag(vm.LightingEffectTag))
            return;
        if (vm.HardwareService is ProductionHardwareService prod && prod.LightingEngine.IsIdleDimmed)
        {
            PreySense.Helpers.KeyboardActivity.NoteActivity();
            prod.LightingEngine.WakeFromInput();
        }
    }

    private async void KeyboardWindow_IsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (!IsVisible)
        {
            OverlaySettingsPopup.IsOpen = false;
            if (_galleryInitialized) GalleryPanel.SetActive(false);
            if (_animInitialized) AnimEditorPanel.FlushAndPause();
            UpdateActiveTimers();
            return;
        }

        if (!_isLoaded || DataContext is not MainViewModel vm)
            return;

        try
        {
            WakeIdleLightingIfNeeded(vm);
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
            WakeIdleLightingIfNeeded(vm);
            PreySense.Core.Hardware.HidArrivalHub.Arrived += OnLightingDevicesChanged;
            UpdateActiveTimers();

            if (!vm.HasLightingDevices)
            {
                string prevIds = string.Join("|", vm.LightingDevices.Select(d => d.Id));
                bool prevCover = vm.HasCoverLighting;
                var prevTopology = vm.LightingStudio.Topology;
                await vm.DetectLightingDevicesAsync();
                string nextIds = string.Join("|", vm.LightingDevices.Select(d => d.Id));
                if (!string.Equals(prevIds, nextIds, StringComparison.Ordinal)
                    || prevCover != vm.HasCoverLighting
                    || prevTopology != vm.LightingStudio.Topology)
                {
                    SyncFromViewModel(vm);
                    UpdateLightingWindowWidth(vm);
                    UpdateActiveTimers();
                }
            }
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
        OverlayColorEditor.AttachHost(host);
        SecondaryColorEditor.AttachHost(host);
        OverlayColorEditor.DraftColorChanged += (slot, rgb) =>
        {
            if (!_isLoaded || DataContext is not MainViewModel currentVm) return;
            var s = currentVm.LightingStudio.Host.Settings;
            switch (slot)
            {
                case 0: s.OverlayColor = rgb; break;
                case 1: s.OverlayColor2 = rgb; break;
                case 2: s.OverlayColor3 = rgb; break;
                case 3: s.OverlayColor4 = rgb; break;
            }
        };
        OverlayColorEditor.ColorChanged += (slot, rgb) =>
        {
            if (!_isLoaded || DataContext is not MainViewModel currentVm) return;
            currentVm.LightingStudio.UpdateOverlayColor(slot, rgb);
            SyncOverlayColorEditor(currentVm);
        };
        OverlayColorEditor.AutoColorChanged += auto =>
        {
            if (!_isLoaded || DataContext is not MainViewModel currentVm) return;
            currentVm.LightingStudio.UpdateOverlayAutoColor(auto);
            SyncOverlayColorEditor(currentVm);
        };
        SecondaryColorEditor.DraftColorChanged += (slot, rgb) =>
        {
            if (!_isLoaded || SecondaryPreview is null) return;
            var prop = slot switch
            {
                1 => SecondaryDevicePreview.Color2HexProperty,
                2 => SecondaryDevicePreview.Color3HexProperty,
                3 => SecondaryDevicePreview.Color4HexProperty,
                _ => SecondaryDevicePreview.ColorHexProperty
            };
            SecondaryPreview.SetCurrentValue(prop, rgb.ToHex());
        };
        SecondaryColorEditor.ColorChanged += (slot, rgb) =>
        {
            if (!_isLoaded || DataContext is not MainViewModel currentVm) return;
            string hex = rgb.ToHex();
            switch (slot)
            {
                case 1: currentVm.SecondaryColor2Hex = hex; break;
                case 2: currentVm.SecondaryColor3Hex = hex; break;
                case 3: currentVm.SecondaryColor4Hex = hex; break;
                default:
                    currentVm.SecondaryColorHex = hex;
                    SecondaryPreview?.InvalidateProperty(SecondaryDevicePreview.ColorHexProperty);
                    break;
            }
        };
        SecondaryColorEditor.AutoColorChanged += auto =>
        {
            if (!_isLoaded || DataContext is not MainViewModel currentVm) return;
            currentVm.IsSecondaryAutoColor = auto;
        };
        StudioColorEditor.DraftColorChanged += (slot, rgb) =>
        {
            if (!_isLoaded || DataContext is not MainViewModel currentVm) return;
            var s = currentVm.LightingStudio.Host.Settings;
            switch (slot)
            {
                case 0: s.Color = rgb; break;
                case 1: s.Color2 = rgb; break;
                case 2: s.Color3 = rgb; break;
                case 3: s.Color4 = rgb; break;
            }
            if (!IsAnimatedEffectActive(currentVm) && currentVm.LightingStudio.SelectedEffect?.Id is "static" or "custom")
                PreviewKeyboard.PaintColorHex = rgb.ToHex();
        };
        StudioColorEditor.ColorChanged += (slot, rgb) =>
        {
            if (!_isLoaded || DataContext is not MainViewModel currentVm) return;
            if (slot >= 2)
            {
                currentVm.LightingStudio.UpdateExtendedColor(slot, rgb);
                UpdatePreviewSnapshot(currentVm);
                return;
            }
            var s = currentVm.LightingStudio.Host.Settings;
            currentVm.LightingStudio.UpdateColors(
                slot == 0 ? rgb : s.Color,
                slot == 1 ? rgb : s.Color2,
                s.AutoColor);

            if (slot == 0
                && currentVm.LightingStudio.IsZoneKeyboard
                && currentVm.LightingStudio.ShowPaintTools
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

        PreviewKeyboard.AttachDeckSurface(PreviewDeckBorder);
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

        GalleryPanel.EffectChosen += fx =>
        {
            if (DataContext is not MainViewModel currentVm) return;
            if (_animInitialized && !string.Equals(fx.Id, "animation", StringComparison.OrdinalIgnoreCase))
                AnimEditorPanel.PausePlayback();
            currentVm.LightingStudio.SelectEffectFromStudio(fx);
            UpdateLightingEffectTag(currentVm);
            UpdateActiveTimers();
        };
        GalleryPanel.AnimationRequested += (fx, seconds) => GenerateEffectAnimation(fx, seconds);

        AnimEditorPanel.AnimationActivated += anim =>
        {
            if (DataContext is not MainViewModel currentVm) return;
            var animFx = currentVm.LightingStudio.Host.GetEffects(currentVm.LightingStudio.Topology)
                .FirstOrDefault(e => e.Id == "animation");
            if (animFx != null)
            {
                currentVm.LightingStudio.SelectEffectFromStudio(animFx);
                currentVm.ActivateAnimationPlayback(anim.Name);
                UpdateLightingEffectTag(currentVm);
                UpdateActiveTimers();
            }
        };
        AnimEditorPanel.OverlayEffectChanged += ovId =>
        {
            if (DataContext is not MainViewModel currentVm) return;
            var match = currentVm.LightingStudio.OverlayEffects
                .FirstOrDefault(o => string.Equals(o.Id, ovId ?? "__NONE__", StringComparison.OrdinalIgnoreCase))
                ?? currentVm.LightingStudio.OverlayEffects.FirstOrDefault();
            currentVm.LightingStudio.SelectedOverlay = match;
            UpdateLightingEffectTag(currentVm);
        };
    }

    private void EnsureGalleryInitialized(MainViewModel vm)
    {
        if (_galleryInitialized) return;
        _galleryInitialized = true;
        GalleryPanel.Initialize(vm.LightingStudio.Host, vm.LightingStudio.Topology);
    }

    private void EnsureAnimationsInitialized(MainViewModel vm)
    {
        if (_animInitialized) return;
        _animInitialized = true;
        AnimEditorPanel.Initialize(vm.LightingStudio.Host, vm.LightingStudio.Topology);
    }

    private void SyncFromViewModel(MainViewModel vm)
    {
        bool wasLoaded = _isLoaded;
        _isLoaded = false;
        try
        {
            vm.LightingStudio.SyncFromMainViewModel();
            if (_galleryInitialized)
                GalleryPanel.UpdateTopology(vm.LightingStudio.Topology);
            if (_animInitialized)
            {
                AnimEditorPanel.UpdateTopology(vm.LightingStudio.Topology);
                AnimEditorPanel.SyncOverlayFromHost();
            }

            if (TabLightingTarget != null)
                TabLightingTarget.SelectedIndex = vm.IsCoverTabSelected ? 1 : 0;

            var s = vm.LightingStudio.Host.Settings;
            StudioColorEditor.SetColors(s.Color, s.Color2, s.AutoColor);
            StudioColorEditor.SetExtendedColors(s.Color3, s.Color4);
            SyncOverlayColorEditor(vm);
            SyncSecondaryColorEditor(vm);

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
        Width = Math.Min(940, Math.Max(540, workWidth - 48));
        MaxHeight = Math.Max(460, workHeight - 48);
        SizeToContent = SizeToContent.Height;
        UpdateResponsiveEditorLayout();
    }

    private void UpdateResponsiveEditorLayout()
    {
        double effectiveWidth = double.IsNaN(ActualWidth) || ActualWidth <= 0 ? Width : ActualWidth;
        bool narrow = effectiveWidth < 760;

        if (CardEffectEditor != null && CardColorEditor != null && ColEditorGap != null && ColEditorRight != null)
        {
            bool showColors = DataContext is MainViewModel vm && vm.LightingStudio.ShowColorControls;
            ApplyTwoColumnLayout(CardColorEditor, ColEditorGap, ColEditorRight, showColors, narrow);
        }

        if (CardSecondaryModeEditor != null && CardSecondaryColorEditor != null && ColSecondaryEditorGap != null && ColSecondaryEditorRight != null)
        {
            bool showSecondaryColors = DataContext is MainViewModel vm && vm.ShowSecondaryColorEditor;
            ApplyTwoColumnLayout(CardSecondaryColorEditor, ColSecondaryEditorGap, ColSecondaryEditorRight, showSecondaryColors, narrow);
        }
    }

    private static void ApplyTwoColumnLayout(Border rightCard, ColumnDefinition gapCol, ColumnDefinition rightCol, bool showRight, bool narrow)
    {
        if (!showRight)
        {
            gapCol.Width = new GridLength(0);
            rightCol.Width = new GridLength(0);
            Grid.SetColumn(rightCard, 0);
            Grid.SetRow(rightCard, 1);
            rightCard.Margin = new Thickness(0);
        }
        else if (narrow)
        {
            gapCol.Width = new GridLength(0);
            rightCol.Width = new GridLength(0);
            Grid.SetColumn(rightCard, 0);
            Grid.SetRow(rightCard, 1);
            rightCard.Margin = new Thickness(0, 10, 0, 0);
        }
        else
        {
            gapCol.Width = new GridLength(10);
            rightCol.Width = new GridLength(1, GridUnitType.Star);
            Grid.SetColumn(rightCard, 2);
            Grid.SetRow(rightCard, 0);
            rightCard.Margin = new Thickness(0);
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

        if (isGallery && DataContext is MainViewModel galleryVm)
            EnsureGalleryInitialized(galleryVm);

        if (isAnimations)
        {
            if (DataContext is MainViewModel animVm)
                EnsureAnimationsInitialized(animVm);
            AnimEditorPanel.SyncOverlayFromHost();
        }
        else if (_animInitialized)
        {
            AnimEditorPanel.FlushAndPause();
        }

        UpdateActiveTimers();
    }

    private static bool IsLiveSyncedSecondaryActive(MainViewModel vm) =>
        vm.IsSecondaryDeviceEditorVisible
        && vm.SelectedSecondaryLightingMode?.Kind == SecondaryLightingModeKind.SyncWithKeyboard
        && MainViewModel.IsSoftwareEffectTag(vm.LightingEffectTag);

    private void UpdateActiveTimers()
    {
        bool windowVisible = IsVisible && WindowState != WindowState.Minimized;
        bool galleryTab = windowVisible && TabBtnGallery.IsChecked == true && DataContext is MainViewModel { IsUnifiedKeyboardEditorVisible: true };
        if (galleryTab && DataContext is MainViewModel galleryVm)
            EnsureGalleryInitialized(galleryVm);
        if (_galleryInitialized)
            GalleryPanel.SetActive(galleryTab);

        bool shouldRunLivePreview = windowVisible
            && TabBtnLighting.IsChecked == true
            && DataContext is MainViewModel vm
            && vm.IsKeyboardLightingEnabled
            && (vm.IsUnifiedKeyboardEditorVisible || IsLiveSyncedSecondaryActive(vm))
            && IsAnimatedEffectActive(vm);

        (DataContext as MainViewModel)?.LightingStudio.Host.SetLivePreviewDemand(
            this,
            shouldRunLivePreview && DataContext is MainViewModel demandVm && !demandVm.LightingStudio.IsDemoAudioEnabled);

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
        bool keyboardVisible = vm.IsUnifiedKeyboardEditorVisible;
        bool syncedSecondary = IsLiveSyncedSecondaryActive(vm);
        if (!syncedSecondary)
            SecondaryPreview?.ClearLiveSyncedFrame();

        if (!keyboardVisible && !syncedSecondary)
            return;

        if (!vm.IsKeyboardLightingEnabled)
        {
            Array.Fill(_previewCells, LightingRgb.Black);
            if (keyboardVisible) PreviewKeyboard.UpdateLiveFrame(_previewCells);
            if (syncedSecondary) SecondaryPreview?.UpdateLiveSyncedFrame(_previewCells);
            return;
        }

        string tag = vm.LightingEffectTag ?? "MODE";
        bool isFollowMode = vm.IsPerKeyKeyboard
            ? vm.IsModeKeyFollowMode
            : tag.Equals("MODE", StringComparison.OrdinalIgnoreCase) || tag.Equals("HW:Mode", StringComparison.OrdinalIgnoreCase);

        if (isFollowMode)
        {
            var modeHex = ModeKeyLighting.SharedColorFor(
                PreySense.Core.Configuration.ConfigurationService.Instance.GetLightingSettings().PowerModeColors,
                vm.ActivePowerMode);
            var rgb = LightingRgb.ParseOrDefault(modeHex, LightingRgb.PredatorTeal);
            Array.Fill(_previewCells, rgb);
            if (keyboardVisible) PreviewKeyboard.UpdateLiveFrame(_previewCells);
            return;
        }

        if (!IsAnimatedEffectActive(vm))
        {
            if (keyboardVisible) PreviewKeyboard.ClearLiveFrame();
            SecondaryPreview?.ClearLiveSyncedFrame();
            return;
        }

        TickLiveKeyboardPreview();
    }

    private void TickLiveKeyboardPreview()
    {
        if (DataContext is not MainViewModel vm)
            return;

        bool keyboardVisible = vm.IsUnifiedKeyboardEditorVisible;
        bool syncedSecondary = IsLiveSyncedSecondaryActive(vm);
        if (!keyboardVisible && !syncedSecondary)
        {
            SecondaryPreview?.ClearLiveSyncedFrame();
            return;
        }

        if (!vm.IsKeyboardLightingEnabled)
        {
            Array.Fill(_previewCells, LightingRgb.Black);
            if (keyboardVisible) PreviewKeyboard.UpdateLiveFrame(_previewCells);
            if (syncedSecondary) SecondaryPreview?.UpdateLiveSyncedFrame(_previewCells);
            return;
        }

        var studio = vm.LightingStudio;
        if (MainViewModel.IsSoftwareEffectTag(vm.LightingEffectTag)
            && !studio.IsDemoAudioEnabled
            && studio.Host is LocalLightingEditorHost localHost
            && IsHardwareEngineRunning(vm))
        {
            localHost.CopyLatestFrame(_previewCells);
            if (keyboardVisible) PreviewKeyboard.UpdateLiveFrame(_previewCells);
            if (syncedSecondary) SecondaryPreview?.UpdateLiveSyncedFrame(_previewCells);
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

        if (keyboardVisible) PreviewKeyboard.UpdateLiveFrame(_previewCells);
        if (syncedSecondary) SecondaryPreview?.UpdateLiveSyncedFrame(_previewCells);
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
        if (_boundEngine != null)
            _boundEngine.IdleDimmedChanged -= OnEngineIdleDimmedChanged;
        _boundVm = vm;
        _boundVm.PropertyChanged += OnLightingVmPropertyChanged;
        _boundStudio = vm.LightingStudio;
        _boundStudio.PropertyChanged += OnLightingStudioPropertyChanged;
        _boundEngine = vm.HardwareService is ProductionHardwareService prod ? prod.LightingEngine : null;
        if (_boundEngine != null)
            _boundEngine.IdleDimmedChanged += OnEngineIdleDimmedChanged;
    }

    private void OnEngineIdleDimmedChanged(bool idleDimmed)
    {
        if (!Dispatcher.HasShutdownStarted)
            _ = Dispatcher.BeginInvoke(UpdateActiveTimers);
    }

    private void KeyboardWindow_Closed(object? sender, EventArgs e)
    {
        _livePreviewTimer.Stop();
        (_boundVm ?? DataContext as MainViewModel)?.LightingStudio.Host.SetLivePreviewDemand(this, false);
        if (_galleryInitialized) GalleryPanel.Shutdown();
        if (_animInitialized) AnimEditorPanel.FlushAndPause();
        PreySense.Core.Hardware.HidArrivalHub.Arrived -= OnLightingDevicesChanged;
        if (_boundEngine != null)
        {
            _boundEngine.IdleDimmedChanged -= OnEngineIdleDimmedChanged;
            _boundEngine = null;
        }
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
        if (e.PropertyName is nameof(LightingEditorViewModel.ShowColorControls) or nameof(LightingEditorViewModel.SelectedEffect) or nameof(LightingEditorViewModel.ShowOverlaySettingsButton))
        {
            if (_boundVm is { } vm && !vm.LightingStudio.ShowOverlaySettingsButton)
                OverlaySettingsPopup.IsOpen = false;
            if (_boundVm is { } vmPaint && !vmPaint.LightingStudio.ShowPaintTools)
            {
                vmPaint.SelectedLightingKeys.Clear();
                vmPaint.SelectedLightingKey = null;
            }
            UpdateResponsiveEditorLayout();
        }
    }

    private void OnLightingVmPropertyChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (DataContext is not MainViewModel vm) return;

        if (e.PropertyName == nameof(MainViewModel.SelectedHexColor))
        {
            var rgb = LightingRgb.ParseOrDefault(vm.SelectedHexColor, LightingRgb.PredatorTeal);
            var settings = vm.LightingStudio.Host.Settings;
            if (!vm.LightingStudio.IsPerKeyHardwareMode)
            {
                settings.Color = rgb;
                SyncColorEditors(settings.Color, settings.Color2, settings.AutoColor);
            }
        }
        else if (e.PropertyName is nameof(MainViewModel.ThirdHexColor) or nameof(MainViewModel.FourthHexColor))
        {
            vm.LightingStudio.SyncExtendedColors();
            var settings = vm.LightingStudio.Host.Settings;
            StudioColorEditor.SetExtendedColors(settings.Color3, settings.Color4);
        }
        else if (e.PropertyName is nameof(MainViewModel.SecondaryHexColor) or nameof(MainViewModel.IsLightingAutoColor))
        {
            var settings = vm.LightingStudio.Host.Settings;
            settings.Color2 = LightingRgb.ParseOrDefault(vm.SecondaryHexColor, LightingRgb.SecondaryPink);
            if (!vm.LightingStudio.IsPerKeyHardwareMode)
                settings.AutoColor = vm.IsLightingAutoColor;
            SyncColorEditors(settings.Color, settings.Color2, settings.AutoColor);
        }
        else if (e.PropertyName is nameof(MainViewModel.OverlayHexColor) or nameof(MainViewModel.OverlaySecondaryHexColor) or nameof(MainViewModel.OverlayThirdHexColor) or nameof(MainViewModel.OverlayFourthHexColor) or nameof(MainViewModel.IsOverlayAutoColor))
        {
            vm.LightingStudio.SyncOverlayColors();
            SyncOverlayColorEditor(vm);
        }
        else if (e.PropertyName == nameof(MainViewModel.IsKeyboardLightingEnabled))
        {
            UpdatePreviewSnapshot(vm);
            UpdateActiveTimers();
        }
        else if (e.PropertyName is nameof(MainViewModel.DeviceLightingColorHex) or nameof(MainViewModel.DeviceLightingSpeed) or nameof(MainViewModel.DeviceLightingRandomColors))
        {
            if (vm.LightingStudio.IsPerKeyHardwareMode)
            {
                var rgb = LightingRgb.ParseOrDefault(vm.DeviceLightingColorHex, LightingRgb.PredatorTeal);
                var settings = vm.LightingStudio.Host.Settings;
                settings.Color = rgb;
                settings.Speed = Math.Clamp(0.2 + (vm.DeviceLightingSpeed / 100.0) * 2.8, 0.1, 4.0);
                if (vm.HasDeviceLightingRandomColors)
                    settings.AutoColor = vm.DeviceLightingRandomColors;
                SyncColorEditors(rgb, settings.Color2, settings.AutoColor);
            }
        }
        else if (e.PropertyName is nameof(MainViewModel.IsWideLightingWindow) or nameof(MainViewModel.ShowKeyboardLayout) or nameof(MainViewModel.IsUnifiedKeyboardEditorVisible) or nameof(MainViewModel.IsSecondaryDeviceEditorVisible) or nameof(MainViewModel.ShowSecondaryColorEditor))
        {
            UpdateLightingWindowWidth(vm);
        }
        else if (e.PropertyName is nameof(MainViewModel.SecondaryColorHex)
            or nameof(MainViewModel.SecondaryColor2Hex)
            or nameof(MainViewModel.SecondaryColor3Hex)
            or nameof(MainViewModel.SecondaryColor4Hex)
            or nameof(MainViewModel.IsSecondaryAutoColor)
            or nameof(MainViewModel.SelectedSecondaryLightingMode))
        {
            SyncSecondaryColorEditor(vm);
            UpdateResponsiveEditorLayout();
        }
        else if (e.PropertyName == nameof(MainViewModel.SecondaryBrightness))
        {
            SecondaryPreview?.InvalidateProperty(SecondaryDevicePreview.BrightnessProperty);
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
                && zoneKey.Index < vm.KeyboardZoneCount)
            {
                if (vm.SelectedZoneColorIndex != zoneKey.Index)
                    vm.SelectedZoneColorIndex = zoneKey.Index;

                if (_isLoaded && vm.IsRgbSyncZonesEnabled
                    && vm.LightingStudio.SelectedEffect?.Id == "static")
                {
                    vm.IsRgbSyncZonesEnabled = false;
                }
            }
        }
        else if (e.PropertyName == nameof(MainViewModel.IsRgbSyncZonesEnabled))
        {
            if (vm.LightingStudio.IsZoneKeyboard && vm.IsRgbSyncZonesEnabled)
            {
                vm.SelectedLightingKeys.Clear();
                vm.SelectedLightingKey = null;
            }
        }
        else if (e.PropertyName is nameof(MainViewModel.ActivePowerMode)
            or nameof(MainViewModel.LightingEffectTag)
            or nameof(MainViewModel.SelectedLightingDevice)
            or nameof(MainViewModel.SelectedSecondaryLightingMode)
            or nameof(MainViewModel.IsCoverSyncWithKeyboard)
            or nameof(MainViewModel.IsModeKeySyncWithKeyboard))
        {
            if (e.PropertyName == nameof(MainViewModel.LightingEffectTag))
            {
                var settings = vm.LightingStudio.Host.Settings;
                bool hardware = vm.LightingStudio.IsPerKeyHardwareMode;
                settings.Color = LightingRgb.ParseOrDefault(hardware ? vm.DeviceLightingColorHex : vm.SelectedHexColor, LightingRgb.PredatorTeal);
                settings.Color2 = LightingRgb.ParseOrDefault(vm.SecondaryHexColor, LightingRgb.SecondaryPink);
                settings.AutoColor = hardware ? vm.HasDeviceLightingRandomColors && vm.DeviceLightingRandomColors : vm.IsLightingAutoColor;
                SyncColorEditors(settings.Color, settings.Color2, settings.AutoColor);
                if (_animInitialized && !string.Equals(vm.LightingEffectTag, "RS:animation", StringComparison.OrdinalIgnoreCase))
                    AnimEditorPanel.PausePlayback();
            }
            UpdatePreviewSnapshot(vm);
            UpdateActiveTimers();
            UpdateResponsiveEditorLayout();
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
            SyncColorEditors(rgb, vm.LightingStudio.Host.Settings.Color2, vm.LightingStudio.Host.Settings.AutoColor);
        }
    }

    private void SyncColorEditors(LightingRgb color1, LightingRgb color2, bool autoColor)
    {
        StudioColorEditor.SetColors(color1, color2, autoColor);
    }

    private void SyncOverlayColorEditor(MainViewModel vm)
    {
        var s = vm.LightingStudio.Host.Settings;
        OverlayColorEditor.SetColors(s.OverlayColor, s.OverlayColor2, s.OverlayAutoColor);
        OverlayColorEditor.SetExtendedColors(s.OverlayColor3, s.OverlayColor4);
    }

    private void SyncSecondaryColorEditor(MainViewModel vm)
    {
        var c1 = LightingRgb.ParseOrDefault(vm.SecondaryColorHex, LightingRgb.PredatorTeal);
        var c2 = LightingRgb.ParseOrDefault(vm.SecondaryColor2Hex, LightingRgb.SecondaryPink);
        var c3 = LightingRgb.ParseOrDefault(vm.SecondaryColor3Hex, new(140, 0, 255));
        var c4 = LightingRgb.ParseOrDefault(vm.SecondaryColor4Hex, new(0, 255, 60));
        SecondaryColorEditor.SetColors(c1, c2, vm.IsSecondaryAutoColor);
        SecondaryColorEditor.SetExtendedColors(c3, c4);
    }

    private void BtnLightBarGradient_Click(object sender, RoutedEventArgs e)
    {
        if (DataContext is MainViewModel vm)
        {
            vm.ApplyLightBarGradient();
            SyncSecondaryColorEditor(vm);
        }
    }

    private static CustomPopupPlacement[] PlaceOverlaySettingsPopup(Size popupSize, Size targetSize, Point offset) =>
    [
        new(new Point(targetSize.Width - popupSize.Width + offset.X, targetSize.Height + 6 + offset.Y),
            PopupPrimaryAxis.Horizontal),
        new(new Point(targetSize.Width - popupSize.Width + offset.X, -popupSize.Height - 6 + offset.Y),
            PopupPrimaryAxis.Horizontal)
    ];

    private void BtnOverlaySettings_Click(object sender, RoutedEventArgs e)
    {
        OverlaySettingsPopup.IsOpen = !OverlaySettingsPopup.IsOpen;
    }

    private void OverlaySettingsPopup_Opened(object? sender, EventArgs e)
    {
        if (DataContext is MainViewModel vm)
        {
            vm.LightingStudio.SyncOverlayColors();
            SyncOverlayColorEditor(vm);
        }
        if (Motion.IsAllowed(OverlaySettingsHost))
        {
            OverlaySettingsHost.BeginAnimation(OpacityProperty,
                new DoubleAnimation(0.78, 1, Motion.Popup) { EasingFunction = Motion.EaseOut, FillBehavior = FillBehavior.Stop });
            OverlaySettingsShift.BeginAnimation(TranslateTransform.YProperty,
                new DoubleAnimation(-4, 0, Motion.Popup) { EasingFunction = Motion.EaseOut, FillBehavior = FillBehavior.Stop });
        }
    }

    private void OverlaySettingsPopup_Closed(object? sender, EventArgs e)
    {
        OverlaySettingsHost.BeginAnimation(OpacityProperty, null);
        OverlaySettingsShift.BeginAnimation(TranslateTransform.YProperty, null);
    }

    private void OverlaySettingsPopup_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key != Key.Escape || !OverlaySettingsPopup.IsOpen) return;
        OverlaySettingsPopup.IsOpen = false;
        BtnOverlaySettings.Focus();
        e.Handled = true;
    }

    private async void GenerateEffectAnimation(LightingEffectDescriptor effect, double durationSeconds)
    {
        if (_isGeneratingAnimation || !IsVisible || DataContext is not MainViewModel vm || !effect.CanEditAsAnimation) return;
        var studio = vm.LightingStudio;
        var topology = studio.Topology;
        var host = studio.Host;
        // Snapshot the inputs on the UI thread. Rendering never reads or changes live device state.
        var snapshot = new LightingStudioSettings
        {
            Color = LightingRgb.ParseOrDefault(vm.SelectedHexColor, LightingRgb.PredatorTeal),
            Color2 = LightingRgb.ParseOrDefault(vm.SecondaryHexColor, LightingRgb.SecondaryPink),
            Color3 = LightingRgb.ParseOrDefault(vm.ThirdHexColor, new(140, 0, 255)),
            Color4 = LightingRgb.ParseOrDefault(vm.FourthHexColor, new(0, 255, 60)),
            AutoColor = vm.IsLightingAutoColor,
            Speed = Math.Clamp(0.2 + (vm.RgbSpeed / 100.0) * 2.8, 0.1, 4.0)
        };

        _isGeneratingAnimation = true;
        GalleryPanel.SetGeneratingAnimation(true);
        try
        {
            var animation = await System.Threading.Tasks.Task.Run(() =>
                host.CreateEffectAnimation(effect.Id, topology, snapshot, durationSeconds));
            if (!IsVisible || !vm.IsUnifiedKeyboardEditorVisible || !ReferenceEquals(DataContext, vm)
                || studio.Topology != topology || !ReferenceEquals(studio.Host, host))
                return;
            if (animation is null)
                throw new InvalidOperationException("Effect could not be rendered independently.");
            EnsureAnimationsInitialized(vm);
            if (AnimEditorPanel.OpenGeneratedAnimation(animation, effect.LocalizedName))
                TabBtnAnimations.IsChecked = true;
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Effect animation generation failed: {ex}");
            if (IsVisible && ReferenceEquals(DataContext, vm))
                MessageBox.Show(this, LocalizationService.Get("Lighting_Anim_Generation_Failed"),
                    LocalizationService.Get("Lighting_Tab_Animations"), MessageBoxButton.OK, MessageBoxImage.Warning);
        }
        finally
        {
            _isGeneratingAnimation = false;
            GalleryPanel.SetGeneratingAnimation(false);
        }
    }

    private void BtnEditAnimations_Click(object sender, RoutedEventArgs e)
    {
        TabBtnAnimations.IsChecked = true;
    }

    private void BtnLightingSettings_Click(object sender, RoutedEventArgs e)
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
            row.PreviewValueText($"{Math.Round(e.NewValue):0}%");
    }

    private void ZoneBrightness_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (sender is SettingSliderRow row)
            row.PreviewValueText($"{Math.Round(e.NewValue):0}%");
        if (DataContext is MainViewModel vm)
            vm.PreviewSelectedZoneBrightness((int)Math.Round(e.NewValue));
    }

    private void SecondaryBrightness_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (sender is SettingSliderRow row)
            row.PreviewValueText($"{Math.Round(e.NewValue):0}%");
        SecondaryPreview?.SetCurrentValue(SecondaryDevicePreview.BrightnessProperty, (int)Math.Round(e.NewValue));
    }

    private void NumericSlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (sender is SettingSliderRow row)
            row.PreviewValueText($"{Math.Round(e.NewValue):0}");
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
