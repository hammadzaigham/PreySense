using System.Runtime.InteropServices;
using System.Windows.Interop;
using PreySense.Core.Configuration;

namespace PreySense.Frontend.Services;

/// <summary>Registers optional standard-keyboard shortcuts on the existing dashboard HWND.</summary>
internal sealed class GlobalHotkeyRegistration : IDisposable
{
    private const int BaseId = 0x5050, WmHotkey = 0x0312;
    private const uint NoRepeat = 0x4000;
    private readonly HwndSource _source;
    private readonly Action<HotkeyAction> _invoke;
    private readonly Dictionary<HotkeyAction, (int Id, KeyboardShortcut Shortcut)> _registered = new();
    private volatile bool _disposed;
    private volatile HotkeyConfig _lastConfig = new();

    public GlobalHotkeyRegistration(HwndSource source, Action<HotkeyAction> invoke)
    {
        _source = source;
        _invoke = invoke;
        _source.AddHook(WndProc);
        Synchronize(ConfigurationService.Instance.GetCurrent().General.Hotkeys);
        ConfigurationService.Instance.ConfigurationChanged += OnConfigurationChanged;
    }

    public bool IsRegistered(HotkeyAction action) => _registered.ContainsKey(action);

    public bool TrySet(HotkeyAction action, KeyboardShortcut? shortcut)
    {
        if (_disposed || (shortcut is { } value && !value.IsValid)) return false;
        var current = ConfigurationService.Instance.GetCurrent().General.Hotkeys;
        if (shortcut is { } candidate && current.HasConflict(action, candidate)) return false;
        bool exists = _registered.TryGetValue(action, out var old);
        bool unchanged = exists && old.Shortcut == shortcut;
        int baseId = BaseId + (int)action * 2;
        int id = exists && old.Id == baseId ? baseId + 1 : baseId;
        bool staged = !unchanged && shortcut is not null;
        if (staged && !RegisterHotKey(_source.Handle, id, shortcut!.Value.Modifiers | NoRepeat, shortcut.Value.VirtualKey))
            return false;
        try
        {
            ConfigurationService.Instance.Update(cfg =>
            {
                if (shortcut is { } next && cfg.General.Hotkeys.HasConflict(action, next))
                    throw new InvalidOperationException("Duplicate shortcut.");
                cfg.General.Hotkeys = cfg.General.Hotkeys.With(action, shortcut?.ToString());
            });
        }
        catch
        {
            if (staged) UnregisterHotKey(_source.Handle, id);
            throw;
        }
        if (!unchanged)
        {
            Remove(action);
            if (shortcut is { } registered) _registered[action] = (id, registered);
        }
        _lastConfig = ConfigurationService.Instance.GetCurrent().General.Hotkeys;
        return true;
    }

    public void Reset()
    {
        ConfigurationService.Instance.Update(cfg => cfg.General.Hotkeys = new());
        Synchronize(new());
    }

    private void Remove(HotkeyAction action)
    {
        if (_registered.Remove(action, out var old) && !_source.IsDisposed)
            UnregisterHotKey(_source.Handle, old.Id);
    }

    private void Synchronize(HotkeyConfig current)
    {
        foreach (var action in _registered.Keys.ToArray())
            if (!KeyboardShortcut.TryParse(current.Get(action), out var shortcut) || _registered[action].Shortcut != shortcut)
                Remove(action);
        foreach (var action in Enum.GetValues<HotkeyAction>())
        {
            if (_registered.ContainsKey(action) || !KeyboardShortcut.TryParse(current.Get(action), out var shortcut)) continue;
            int id = BaseId + (int)action * 2;
            if (RegisterHotKey(_source.Handle, id, shortcut.Modifiers | NoRepeat, shortcut.VirtualKey))
                _registered[action] = (id, shortcut);
            else AppLogger.Log($"Configured shortcut for {action} is unavailable.");
        }
        _lastConfig = current;
    }

    private void OnConfigurationChanged(object? sender, ConfigurationChangeEventArgs e)
    {
        if (_disposed || _source.Dispatcher.HasShutdownStarted || e.Snapshot.General.Hotkeys == _lastConfig) return;
        _ = _source.Dispatcher.InvokeAsync(() =>
        {
            if (_disposed) return;
            var current = ConfigurationService.Instance.GetCurrent().General.Hotkeys;
            if (current != _lastConfig) Synchronize(current);
        });
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == WmHotkey)
        {
            foreach (var pair in _registered)
            {
                if (wParam.ToInt32() != pair.Value.Id) continue;
                uint packed = unchecked((uint)lParam.ToInt64());
                if ((packed & 15) != pair.Value.Shortcut.Modifiers || (packed >> 16) != pair.Value.Shortcut.VirtualKey) break;
                handled = true;
                try { _invoke(pair.Key); }
                catch (Exception ex) { AppLogger.Error($"Keyboard shortcut failed: {ex.Message}"); }
                break;
            }
        }
        return IntPtr.Zero;
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        ConfigurationService.Instance.ConfigurationChanged -= OnConfigurationChanged;
        foreach (var action in _registered.Keys.ToArray()) Remove(action);
        if (!_source.IsDisposed) _source.RemoveHook(WndProc);
    }

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool RegisterHotKey(IntPtr hwnd, int id, uint modifiers, uint vk);
    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UnregisterHotKey(IntPtr hwnd, int id);
}
