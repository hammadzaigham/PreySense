using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Input;
using System.Windows.Interop;
using PreySense.Core.Configuration;

namespace PreySense.Frontend.Services;

/// <summary>All keyboard, HID and registered shortcuts use the same UI actions.</summary>
internal sealed class HotkeyRouter(Action dashboard, Action games, Action overlay, Action modeKey, Action<byte> selectMode)
{
    internal void Invoke(HotkeyAction action)
    {
        switch (action)
        {
            case HotkeyAction.Dashboard: dashboard(); break;
            case HotkeyAction.Games: games(); break;
            case HotkeyAction.Overlay: overlay(); break;
            case HotkeyAction.ModeKey: modeKey(); break;
            default:
                if (HotkeyConfig.PowerMode(action) is byte mode) selectMode(mode);
                break;
        }
    }
}

/// <summary>Owns the input sources for the Dashboard's lifetime, including tray mode.</summary>
internal sealed class ApplicationHotkeys : IDisposable
{
    private readonly Window _dashboard;
    private readonly HotkeyRouter _router;
    private readonly KeyboardHook? _hook;
    private GlobalHotkeyRegistration? _registrations;
    private BuiltInKeyboardWatcher? _keyboard;
    private volatile bool _stopping;
    private bool _disposed;
    private (uint Key, int Timestamp)? _pendingKeyDown;

    // Install before hardware discovery so reactive lighting shares this scan hook.
    internal ApplicationHotkeys(Window dashboard, HotkeyRouter router, Action<int> brightness)
    {
        _dashboard = dashboard;
        _router = router;
        _dashboard.PreviewKeyDown += OnPreviewKeyDown;
        try
        {
            _hook = new KeyboardHook(ShowOrHideDashboard, Dispatch,
                ConfigurationService.Instance.GetGeneralSettings().Hotkeys.PredatorKeys,
                () => Dispatch(HotkeyAction.ModeKey), delta => Post(() => brightness(delta)));
        }
        catch (Exception ex) { AppLogger.Warn($"Keyboard hook unavailable: {ex.Message}"); }
        ConfigurationService.Instance.ConfigurationChanged += OnConfigurationChanged;
        HidModeKeyWatcher.DashboardKeyPressed += ShowOrHideDashboard;
    }

    internal void Attach(HwndSource? source, bool watchKeyboard)
    {
        if (source is not null)
            _registrations = new GlobalHotkeyRegistration(source, Dispatch);
        if (!watchKeyboard) return;
        _keyboard = new BuiltInKeyboardWatcher();
        _keyboard.BuiltInTransition += OnBuiltInTransition;
        _keyboard.DevicesReset += ResetInput;
        _dashboard.Activated += OnFocusChanged;
        _dashboard.Deactivated += OnFocusChanged;
    }

    private void OnBuiltInTransition(nint device, uint vk, uint scan, bool extended, bool down, long now)
    {
        if (!_dashboard.IsActive || _stopping || _hook is null) return;
        bool consumed = _hook.HandleBuiltInTransition(device, vk, scan, extended, down, now);
        _pendingKeyDown = consumed && down && vk is > 0 and < 0xFF ? (vk, GetMessageTime()) : null;
    }

    // Raw Input cannot swallow the paired WPF key. Prevent a remapped Enter,
    // Space or Escape from also activating a focused control or closing the flyout.
    private void OnPreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (_pendingKeyDown is not { } key) return;
        _pendingKeyDown = null;
        var vk = KeyInterop.VirtualKeyFromKey(e.Key == Key.System ? e.SystemKey : e.Key);
        if (key.Timestamp == e.Timestamp && key.Key == vk) e.Handled = true;
    }

    [DllImport("user32.dll")]
    private static extern int GetMessageTime();

    private void ResetInput()
    {
        _pendingKeyDown = null;
        _hook?.ResetInput();
    }

    private void OnFocusChanged(object? sender, EventArgs e)
    {
        _pendingKeyDown = null;
        _hook?.ResetInput(focusChanged: true);
    }
    internal void RecoverAfterWake() => _keyboard?.RecoverAfterWake();

    private void ShowOrHideDashboard() => Dispatch(HotkeyAction.Dashboard);
    private void Dispatch(HotkeyAction action) => Post(() => _router.Invoke(action));

    private void Post(Action callback)
    {
        if (_stopping || _dashboard.Dispatcher.HasShutdownStarted) return;
        _ = _dashboard.Dispatcher.BeginInvoke(() =>
        {
            if (!_stopping) callback();
        });
    }

    internal bool IsRegistered(HotkeyAction action) => _registrations?.IsRegistered(action) == true;
    internal bool TrySet(HotkeyAction action, KeyboardShortcut? shortcut, HotkeyAction? owner) =>
        _registrations?.TrySet(action, shortcut, owner) == true;

    internal void Reset()
    {
        _registrations?.Reset();
        RefreshBindings();
    }

    internal bool BeginCapture(bool predator, Action<KeyboardShortcut> onCapture) =>
        _hook?.BeginShortcutCapture(predator, shortcut => Post(() => onCapture(shortcut))) == true;
    internal void EndCapture() => _hook?.EndShortcutCapture();

    internal void RefreshBindings() =>
        _hook?.UpdatePredatorKeys(ConfigurationService.Instance.GetGeneralSettings().Hotkeys.PredatorKeys);

    private void OnConfigurationChanged(object? sender, ConfigurationChangeEventArgs e)
    {
        if (_hook is not null && e.Snapshot.General.Hotkeys.PredatorKeys != _hook.PredatorKeys)
            Post(RefreshBindings);
    }

    internal void StopDispatch() => _stopping = true;

    public void Dispose()
    {
        if (_disposed) return;
        StopDispatch();
        _disposed = true;
        HidModeKeyWatcher.DashboardKeyPressed -= ShowOrHideDashboard;
        ConfigurationService.Instance.ConfigurationChanged -= OnConfigurationChanged;
        _dashboard.Activated -= OnFocusChanged;
        _dashboard.Deactivated -= OnFocusChanged;
        _dashboard.PreviewKeyDown -= OnPreviewKeyDown;
        if (_keyboard is not null)
        {
            _keyboard.BuiltInTransition -= OnBuiltInTransition;
            _keyboard.DevicesReset -= ResetInput;
            _keyboard.Dispose();
        }
        _registrations?.Dispose();
        _hook?.Dispose();
    }
}
