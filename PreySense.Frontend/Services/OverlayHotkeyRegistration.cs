using System.Runtime.InteropServices;
using System.Windows.Interop;
using PreySense.Core.Configuration;

namespace PreySense.Frontend.Services;

/// <summary>Registers only the optional external-keyboard overlay shortcut on the existing dashboard HWND.</summary>
internal sealed class OverlayHotkeyRegistration : IDisposable
{
    private const int FirstId = 0x5051, SecondId = 0x5052, WmHotkey = 0x0312;
    private const uint NoRepeat = 0x4000;
    private readonly HwndSource _source;
    private readonly Action _toggle;
    private KeyboardShortcut? _registered;
    private int _id;
    private volatile bool _disposed;
    private volatile string? _lastConfigHotkey;

    public OverlayHotkeyRegistration(HwndSource source, Action toggle)
    {
        _source = source;
        _toggle = toggle;
        _source.AddHook(WndProc);
        var saved = _lastConfigHotkey = ConfigurationService.Instance.GetCurrent().General.OverlayHotkey;
        if (KeyboardShortcut.TryParse(saved, out var shortcut) && !TrySet(shortcut, persist: false))
            AppLogger.Log("Configured overlay hotkey is unavailable.");
        ConfigurationService.Instance.ConfigurationChanged += OnConfigurationChanged;
    }

    public bool IsRegistered => _registered is not null;

    public bool TrySet(KeyboardShortcut? shortcut, bool persist = true)
    {
        if (_disposed) return false;
        if (_registered == shortcut)
        {
            if (persist) ConfigurationService.Instance.Update(cfg => cfg.General.OverlayHotkey = shortcut?.ToString());
            _lastConfigHotkey = shortcut?.ToString();
            return true;
        }
        int next = _id == FirstId ? SecondId : FirstId;
        if (shortcut is { } value && !RegisterHotKey(_source.Handle, next, value.Modifiers | NoRepeat, value.VirtualKey))
            return false;
        try
        {
            if (persist) ConfigurationService.Instance.Update(cfg => cfg.General.OverlayHotkey = shortcut?.ToString());
        }
        catch
        {
            if (shortcut is not null) UnregisterHotKey(_source.Handle, next);
            throw;
        }
        if (_registered is not null) UnregisterHotKey(_source.Handle, _id);
        _registered = shortcut;
        _id = shortcut is null ? 0 : next;
        _lastConfigHotkey = shortcut?.ToString();
        return true;
    }

    private void OnConfigurationChanged(object? sender, ConfigurationChangeEventArgs e)
    {
        if (_disposed || _source.Dispatcher.HasShutdownStarted ||
            e.Snapshot.General.OverlayHotkey == _lastConfigHotkey) return;
        _ = _source.Dispatcher.InvokeAsync(() =>
        {
            if (_disposed) return;
            var current = ConfigurationService.Instance.GetCurrent().General.OverlayHotkey;
            KeyboardShortcut? shortcut = KeyboardShortcut.TryParse(current, out var parsed) ? parsed : null;
            if (current == _lastConfigHotkey) return;
            if (_registered != shortcut && !TrySet(shortcut, persist: false))
            {
                _ = TrySet(null, persist: false);
                AppLogger.Log("Configured overlay hotkey is unavailable.");
            }
            _lastConfigHotkey = current;
        });
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == WmHotkey && _registered is not null && wParam.ToInt32() == _id)
        {
            handled = true;
            try { _toggle(); }
            catch (Exception ex) { AppLogger.Error($"Overlay hotkey failed: {ex.Message}"); }
        }
        return IntPtr.Zero;
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        ConfigurationService.Instance.ConfigurationChanged -= OnConfigurationChanged;
        if (!_source.IsDisposed)
        {
            if (_registered is not null) UnregisterHotKey(_source.Handle, _id);
            _source.RemoveHook(WndProc);
        }
    }

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool RegisterHotKey(IntPtr hwnd, int id, uint modifiers, uint vk);
    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UnregisterHotKey(IntPtr hwnd, int id);
}
