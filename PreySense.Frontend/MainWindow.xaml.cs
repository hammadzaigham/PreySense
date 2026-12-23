using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Automation.Peers;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using PreySense.Core.Services;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend
{
    public partial class MainWindow : Window
    {
        private Services.KeyboardHook? _keyboardHook;
        private Services.BuiltInKeyboardWatcher? _builtInKeyboardWatcher;
        private SessionPowerWatcher? _sessionPowerWatcher;
        private GlobalHotkeyRegistration? _globalHotkeys;

        internal bool IsHotkeyRegistered(HotkeyAction action) => _globalHotkeys?.IsRegistered(action) == true;
        internal bool TrySetHotkey(HotkeyAction action, KeyboardShortcut? shortcut, HotkeyAction? confirmedOwner = null) =>
            _globalHotkeys?.TrySet(action, shortcut, confirmedOwner) == true;
        internal void ResetHotkeys()
        {
            _globalHotkeys?.Reset();
            RefreshPredatorHotkeys();
        }

        internal bool BeginHotkeyCapture(bool predator, Action<KeyboardShortcut> onCapture) =>
            _keyboardHook?.BeginShortcutCapture(predator, shortcut => RunOnUi(() => onCapture(shortcut))) == true;
        internal void EndHotkeyCapture() => _keyboardHook?.EndShortcutCapture();

        internal void RefreshPredatorHotkeys() =>
            _keyboardHook?.UpdatePredatorKeys(ConfigurationService.Instance.GetGeneralSettings().Hotkeys.PredatorKeys);

        private void OnHotkeyConfigurationChanged(object? sender, ConfigurationChangeEventArgs e)
        {
            if (e.Snapshot.General.Hotkeys.PredatorKeys != _keyboardHook?.PredatorKeys)
                RunOnUi(RefreshPredatorHotkeys);
        }

        private void InvokeHotkey(HotkeyAction action)
        {
            switch (action)
            {
                case HotkeyAction.Dashboard: ToggleAppVisibility(); break;
                case HotkeyAction.Games: ToggleQuickGaming(); break;
                case HotkeyAction.Overlay: OverlayBridge.Toggle(); break;
                case HotkeyAction.ModeKey:
                    (DataContext as MainViewModel)?.HandleModeKeyPressed();
                    break;
                default:
                    if (HotkeyConfig.PowerMode(action) is byte mode && DataContext is MainViewModel vm)
                        _ = vm.SetModeAsync(mode);
                    break;
            }
        }
        private Services.TrayIconManager? _trayIconManager;
        private Services.HidDeviceArrivalWatcher? _hidArrivalWatcher;
        private bool _isExplicitExit = false;
        private readonly FlyoutGroupCoordinator _flyoutCoordinator = new();
        private WindowVisibilitySession _visibilitySession => _flyoutCoordinator.Dashboard;
        private readonly Dictionary<Type, Window> _toolWindows = new();
        private Window? _hiddenToolWindowWithDashboard;
        private readonly List<Window> _hiddenOwnedChildrenWithDashboard = new();
        private ForegroundWindowEvents? _windowActivityEvents;
        private System.Windows.Interop.HwndSource? _hwndSource;
        private bool _sessionResourcesDisposed;
        private PreySense.Helpers.DisplayTarget? _refreshDropDownTarget;

        private void RefreshRateDropDownOpened(object sender, EventArgs e) =>
            _refreshDropDownTarget = (DataContext as MainViewModel)?.ActiveDisplayTarget;

        private void RefreshRatePreviewKeyDown(object sender, KeyEventArgs e)
        {
            var combo = (ComboBox)sender;
            Key key = e.Key == Key.System ? e.SystemKey : e.Key;
            if (!combo.IsDropDownOpen && (Keyboard.Modifiers & ModifierKeys.Alt) == 0 &&
                key is Key.Up or Key.Down or Key.Left or Key.Right or Key.Home or Key.End or Key.PageUp or Key.PageDown)
                e.Handled = true;
        }

        private async void RefreshRateDropDownClosed(object sender, EventArgs e)
        {
            var combo = (ComboBox)sender;
            var originalTarget = _refreshDropDownTarget;
            _refreshDropDownTarget = null;
            // WPF commits the highlighted keyboard item after closing the popup.
            string? rate = await Dispatcher.InvokeAsync(() =>
            {
                string? selected = combo.SelectedItem as string;
                combo.GetBindingExpression(ComboBox.SelectedItemProperty)?.UpdateTarget();
                return selected;
            });
            if (!_isExplicitExit && rate is not null && DataContext is MainViewModel vm &&
                MainViewModel.AreDisplayTargetsEqual(originalTarget, vm.ActiveDisplayTarget) && rate != vm.SelectedRefreshRateOption)
                await vm.PreviewRefreshRateAsync(rate);
        }

        private async void DashboardDisplayDropDownClosed(object sender, EventArgs e)
        {
            var combo = (ComboBox)sender;
            var selected = await Dispatcher.InvokeAsync(() => combo.SelectedItem as PreySense.Helpers.DisplayTarget);
            if (!_isExplicitExit && DataContext is MainViewModel vm)
                vm.SelectDashboardDisplay(selected);
        }

        private void RefreshRateConfirmationVisibilityChanged(object sender, DependencyPropertyChangedEventArgs e)
        {
            if (sender is TextBlock { IsVisible: true } message && AutomationPeer.ListenerExists(AutomationEvents.LiveRegionChanged))
                UIElementAutomationPeer.CreatePeerForElement(message)?.RaiseAutomationEvent(AutomationEvents.LiveRegionChanged);
        }

        public MainWindow()
        {
            InitializeComponent();
            PreviewKeyDown += (_, e) =>
            {
                if (e.Key == Key.Escape && !HasOpenPopup() && DataContext is MainViewModel { HasPendingRefreshRate: true } vm)
                {
                    e.Handled = true;
                    _ = vm.RevertRefreshRateAsync();
                }
            };
            PreviewKeyDown += OnDashboardPreviewKeyDown;
            Activated += (_, _) =>
            {
                _visibilitySession.RecordForeground(true);
                if (DataContext is MainViewModel vm)
                {
                    if (vm.ActiveGpuMuxMode < 0 && !vm.IsBiosDiscreteGpuActive && !vm.IsGpuIgpuOnlyActive)
                        vm.RetryGpuDiscoveryIfUnknown();
                    else
                        vm.RefreshGpuPolicyOnDashboardActivation();
                }
            };
            IsVisibleChanged += (_, _) =>
            {
                if (DataContext is MainViewModel viewModel)
                {
                    // Issue #95: keep authoritative refresh-rate state live while hidden;
                    // sync ComboBox presentation only while the Dashboard is visible.
                    viewModel.SetRefreshRateUiActive(IsVisible);
                    viewModel.SetMainWindowTelemetryVisible(IsVisible);
                    if (IsVisible)
                        viewModel.RetryGpuDiscoveryIfUnknown();
                }
                UpdateForegroundActivityTracking();
            };

            var helper = new System.Windows.Interop.WindowInteropHelper(this);
            IntPtr hWnd = helper.EnsureHandle();

            _trayIconManager = new Services.TrayIconManager(
                hWnd,
                onShow: () => ShowDashboard(DashboardShowReason.TrayActivation),
                onQuit: QuitApplication);
            _hwndSource = System.Windows.Interop.HwndSource.FromHwnd(hWnd);
            _hwndSource?.AddHook(_trayIconManager.WndProc);
            try { _hidArrivalWatcher = new Services.HidDeviceArrivalWatcher(hWnd); } catch { }

            // Register the global scan-code hook before hardware discovery can lazily start
            // UnifiedLightingEngine, so reactive effects share KeyboardHook rather than spawning a duplicate hook.
            try
            {
                _keyboardHook = new Services.KeyboardHook(
                    onPredatorSensePressed: ToggleAppVisibility,
                    onPredatorChord: action => RunOnUi(() => InvokeHotkey(action)),
                    predatorKeys: ConfigurationService.Instance.GetGeneralSettings().Hotkeys.PredatorKeys,
                    onModeKeyPressed: () =>
                    {
                        RunOnUi(() =>
                        {
                            if (DataContext is MainViewModel mvm)
                                mvm.HandleModeKeyPressed();
                        });
                    },
                    onBrightnessDelta: delta => RunOnUi(() => (DataContext as MainViewModel)?.HandleFnBrightness(delta, "Keyboard")));
            }
            catch { }

            IHardwareService hw;
            try
            {
                hw = new ProductionHardwareService();
            }
            catch (Exception ex)
            {
                PreySense.AppLogger.Error($"Hardware service initialization failed: {ex}");
                hw = new MockHardwareService();
            }

            var vm = new MainViewModel(hw);
            DataContext = vm;
            Width = 500;
            Services.UpdateCheckService.StateChanged += OnUpdateStateChanged;
            Closed += (_, _) => Services.UpdateCheckService.StateChanged -= OnUpdateStateChanged;
            OnUpdateStateChanged(null, EventArgs.Empty);

            if (_hwndSource is not null)
            {
                _globalHotkeys = new GlobalHotkeyRegistration(_hwndSource, InvokeHotkey);
                _sessionPowerWatcher = new SessionPowerWatcher(_hwndSource, state =>
                {
                    if (vm.OnSessionDisplayChanged(state))
                        _builtInKeyboardWatcher?.RecoverAfterWake();
                }, power =>
                {
                    if (vm.OnSessionPowerChanged(power))
                        _builtInKeyboardWatcher?.RecoverAfterWake();
                });
            }

            // Setup built-in keyboard wake isolation & HID hotkeys after hardware provider selection.
            try
            {
                if (hw is not MockHardwareService)
                    _builtInKeyboardWatcher = new Services.BuiltInKeyboardWatcher();
                ConfigurationService.Instance.ConfigurationChanged += OnHotkeyConfigurationChanged;
                HidModeKeyWatcher.DashboardKeyPressed += OnHidDashboardKeyPressed;
            }
            catch { }


            StateChanged += (_, _) =>
            {
                if (WindowState == WindowState.Minimized)
                    HideApplicationWindowsForAutoHide();
            };

            Closed += (_, _) => DisposeSessionResources();
        }

        private void OnHidDashboardKeyPressed() => RunOnUi(ToggleAppVisibility);

        internal void DisposeSessionResources()
        {
            if (_sessionResourcesDisposed) return;
            _sessionResourcesDisposed = true;
            HidModeKeyWatcher.DashboardKeyPressed -= OnHidDashboardKeyPressed;
            ConfigurationService.Instance.ConfigurationChanged -= OnHotkeyConfigurationChanged;
            DismissQuickGaming(instant: true, restoreFocus: false);
            _windowActivityEvents?.Dispose();
            _windowActivityEvents = null;
            _hidArrivalWatcher?.Dispose();
            _hidArrivalWatcher = null;
            _keyboardHook?.Dispose();
            _keyboardHook = null;
            _builtInKeyboardWatcher?.Dispose();
            _builtInKeyboardWatcher = null;
            _sessionPowerWatcher?.Dispose();
            _sessionPowerWatcher = null;
            _globalHotkeys?.Dispose();
            _globalHotkeys = null;
            if (_trayIconManager != null)
            {
                _hwndSource?.RemoveHook(_trayIconManager.WndProc);
                _trayIconManager.Dispose();
                _trayIconManager = null;
            }
            _hwndSource = null;
            OverlayBridge.Dispose();
            if (DataContext is MainViewModel vm)
                vm.Dispose();
        }

        private void RunOnUi(Action action)
        {
            if (Dispatcher.CheckAccess())
                action();
            else
                _ = Dispatcher.BeginInvoke(action);
        }

        public void QuitApplication()
        {
            RunOnUi(async () =>
            {
                if (_isExplicitExit) return;
                _isExplicitExit = true;
                try
                {
                    if (DataContext is MainViewModel vm)
                    {
                        await vm.PrepareRefreshRateShutdownAsync();
                        await vm.PrepareGameModeShutdownAsync();
                    }
                }
                catch (Exception ex) { PreySense.AppLogger.Error($"Game tuning shutdown restore failed: {ex}"); }
                finally
                {
                    // Also drain if either preceding restore failed. Keep the dispatcher
                    // available until all in-flight mode/tuning work has released its gate.
                    try
                    {
                        if (DataContext is MainViewModel closingVm)
                            await closingVm.PrepareModeSwitchShutdownAsync();
                    }
                    catch (Exception ex) { PreySense.AppLogger.Error($"Mode switch shutdown drain failed: {ex}"); }
                    try
                    {
                        foreach (Window w in Application.Current.Windows.Cast<Window>().ToArray())
                            WindowTransition.Cancel(w);
                        Close();
                    }
                    catch { }
                    Application.Current?.Shutdown();
                }
            });
        }

        protected override void OnClosing(System.ComponentModel.CancelEventArgs e)
        {
            if (!_isExplicitExit)
            {
                e.Cancel = true;
                HideDashboard();
                return;
            }
            base.OnClosing(e);
        }

        private void MinimizeButton_Click(object sender, RoutedEventArgs e)
        {
            HideDashboard();
        }

        private void OnUpdateStateChanged(object? sender, EventArgs e)
        {
            RunOnUi(() =>
            {
                if (UpdateIndicatorDot is null) return;
                UpdateIndicatorDot.Visibility = Services.UpdateCheckService.IsUpdateAvailable
                    ? Visibility.Visible
                    : Visibility.Collapsed;
            });
        }

        private void SettingsButton_Click(object sender, RoutedEventArgs e)
        {
            ShowToolWindow<Views.SettingsWindow>();
        }

        private bool _isPreloadingBatteryWindow;

        private async void BatteryDetails_Click(object sender, RoutedEventArgs e)
        {
            if (_isExplicitExit || _isPreloadingBatteryWindow)
                return;

            if (TryGetReusableToolWindow(typeof(Views.BatteryWindow), out _))
            {
                ShowToolWindow<Views.BatteryWindow>();
                return;
            }

            _isPreloadingBatteryWindow = true;
            Views.BatteryWindow? preloaded = null;
            try
            {
                preloaded = new Views.BatteryWindow
                {
                    DataContext = DataContext,
                    ShowInTaskbar = true,
                    Topmost = false,
                    WindowStartupLocation = WindowStartupLocation.CenterScreen
                };
                await preloaded.PreloadAsync();
                if (_isExplicitExit)
                    return;

                ShowToolWindow(preloaded);
                if (preloaded.IsVisible)
                    preloaded = null;
            }
            catch (Exception ex)
            {
                PreySense.AppLogger.Error($"Failed to open BatteryWindow: {ex}");
            }
            finally
            {
                _isPreloadingBatteryWindow = false;
                if (preloaded is not null)
                {
                    try { preloaded.Close(); } catch { }
                }
            }
        }

        private void ModeSettingsButton_Click(object sender, RoutedEventArgs e)
        {
            ShowModeSettingsWindow();
        }

        private void FansButton_Click(object sender, RoutedEventArgs e) =>
            ShowToolWindow<Views.FanCurveWindow>();

        private void GamesButton_Click(object sender, RoutedEventArgs e) =>
            ShowToolWindow<Views.GamesWindow>();

        private void ShowModeSettingsWindow() => ShowToolWindow<Views.ModeSettingsWindow>();

        private void KeyboardButton_Click(object sender, RoutedEventArgs e)
        {
            ShowToolWindow<Views.KeyboardWindow>();
        }

        private void MetricsButton_Click(object sender, RoutedEventArgs e)
        {
            ShowToolWindow<Views.MetricsWindow>();
        }

        private void ShowToolWindow<TWindow>(TWindow? preloaded = null) where TWindow : Window, new()
        {
            if (_isExplicitExit) return;
            _flyoutCoordinator.PrepareShowGroupA(() => DismissQuickGaming(instant: true, restoreFocus: false));
            string windowName = typeof(TWindow).Name;
            try
            {
                // Dashboard stays visible; secondary windows are independent (no Owner→Dashboard).
                // Drop flyout Topmost so the feature window is not stuck under the Dashboard.
                Topmost = false;

                if (!TryCloseOtherToolWindows(typeof(TWindow)))
                    return;

                _hiddenToolWindowWithDashboard = null;
                _hiddenOwnedChildrenWithDashboard.Clear();

                if (!TryGetReusableToolWindow(typeof(TWindow), out Window? existing))
                {
                    existing = preloaded ?? new TWindow();
                    existing.DataContext = DataContext;
                    existing.ShowInTaskbar = true;
                    existing.Topmost = false;
                    // Native placement for independent desktop windows; Dashboard keeps custom tray/hotkey logic.
                    existing.WindowStartupLocation = WindowStartupLocation.CenterScreen;
                    existing.PreviewKeyDown += OnSecondaryWindowPreviewKeyDown;
                    _toolWindows[typeof(TWindow)] = existing;
                    existing.Closed += (_, _) =>
                    {
                        existing.PreviewKeyDown -= OnSecondaryWindowPreviewKeyDown;
                        if (ReferenceEquals(_hiddenToolWindowWithDashboard, existing))
                        {
                            _hiddenToolWindowWithDashboard = null;
                            _hiddenOwnedChildrenWithDashboard.Clear();
                        }
                        _toolWindows.Remove(typeof(TWindow));
                    };
                    PreySense.AppLogger.Log($"Created tool window {windowName}.");
                }

                Window window = existing!;
                window.Owner = null;
                window.Topmost = false;
                window.ShowInTaskbar = true;

                if (!window.IsVisible)
                {
                    // Apply monitor limits before the first content layout. WPF centers on Show.
                    _ = new System.Windows.Interop.WindowInteropHelper(window).EnsureHandle();
                    Services.WindowSurfaceDiagnostics.Record(window, "pre-show");
                    WindowTransition.PrepareEnter(window);
                    window.Show();
                    Services.WindowSystemShadow.RefreshAfterRestore(window);
                    WindowTransition.PlayEnter(window);
                    Services.WindowSurfaceDiagnostics.Record(window, "post-show");
                }
                else if (window.WindowState == WindowState.Minimized)
                {
                    window.WindowState = WindowState.Normal;
                }

                RequestForeground(window);

                bool visible = window.IsVisible && window.WindowState != WindowState.Minimized;
                PreySense.AppLogger.Log(
                    $"Activated tool window {windowName}: visible={visible}, width={window.ActualWidth:0}/{window.Width:0}, height={window.ActualHeight:0}/{window.Height:0}, left={window.Left:0}, top={window.Top:0}.");
                if (!visible)
                    throw new InvalidOperationException($"{windowName} remained hidden after Show/Activate.");
            }
            catch (Exception ex)
            {
                PreySense.AppLogger.Error($"Failed to open tool window {windowName}: {ex}");
                _toolWindows.Remove(typeof(TWindow));
                throw;
            }
        }

        private bool TryCloseOtherToolWindows(Type targetType)
        {
            var others = _toolWindows
                .Where(kv => kv.Key != targetType)
                .Select(kv => kv.Value)
                .ToList();

            foreach (Window other in others)
            {
                if (!other.IsVisible && !other.IsLoaded)
                    continue;

                other.Close();
                if (other.IsVisible)
                {
                    RequestForeground(other);
                    return false;
                }
            }

            return true;
        }

        private bool TryGetReusableToolWindow(Type type, out Window? window)
        {
            window = null;
            if (!_toolWindows.TryGetValue(type, out Window? cached))
                return false;

            try
            {
                // Closed WPF windows must not be reused — Show() would fail or stay blank.
                if (cached.IsLoaded || cached.IsVisible || PresentationSource.FromVisual(cached) is not null)
                {
                    window = cached;
                    return true;
                }
            }
            catch (InvalidOperationException)
            {
                PreySense.AppLogger.Log($"Discarding closed cached tool window {type.Name}.");
            }

            _toolWindows.Remove(type);
            return false;
        }

        private static void OnSecondaryWindowPreviewKeyDown(object sender, System.Windows.Input.KeyEventArgs e)
        {
            if (e.Key != System.Windows.Input.Key.Escape || e.Handled) return;
            if (sender is not Window window) return;
            if (AutoHideScope.IsSuppressed) return;
            if (HasOpenPopup()) return;
            e.Handled = true;
            window.Close();
        }
    }
}
