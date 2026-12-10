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

    public bool TrySet(HotkeyAction action, KeyboardShortcut? shortcut, HotkeyAction? confirmedOwner = null)
    {
        if (_disposed || (shortcut is { } value && !value.IsValid)) return false;
        var current = ConfigurationService.Instance.GetCurrent().General.Hotkeys;
        HotkeyAction? owner = shortcut is { } candidate ? current.FindConflict(action, candidate) : null;
        if (owner != confirmedOwner) return false;

        bool unchanged = _registered.TryGetValue(action, out var old) && old.Shortcut == shortcut;
        // Transfer our existing registration without releasing it to another process.
        bool transfer = owner is { } from && _registered.TryGetValue(from, out var owned) && owned.Shortcut == shortcut;
        int id = transfer ? _registered[owner!.Value].Id : NextFreeId();
        bool staged = !unchanged && !transfer && shortcut.HasValue;
        if (staged && !RegisterHotKey(_source.Handle, id, shortcut!.Value.Modifiers | NoRepeat, shortcut.Value.VirtualKey))
            return false;
        try
        {
            ConfigurationService.Instance.Update(cfg =>
            {
                if (cfg.General.Hotkeys != current)
                    throw new InvalidOperationException("Shortcut configuration changed.");
                var updated = current;
                if (owner is { } previous) updated = updated.With(previous, null);
                cfg.General.Hotkeys = updated.With(action, shortcut?.ToString());
            });
        }
        catch
        {
            if (staged) UnregisterHotKey(_source.Handle, id);
            throw;
        }
        if (owner is { } prior)
        {
            if (transfer) _registered.Remove(prior);
            else Remove(prior);
        }
        if (!unchanged)
        {
            Remove(action);
            if (shortcut is { } registered) _registered[action] = (id, registered);
        }
        _lastConfig = ConfigurationService.Instance.GetCurrent().General.Hotkeys;
        return true;
    }

    private int NextFreeId()
    {
        int id = BaseId;
        while (_registered.Values.Any(binding => binding.Id == id)) id++;
        return id;
    }

    public void Reset()
    {
        ConfigurationService.Instance.Update(cfg =>
        {
            cfg.General.Hotkeys = new();
            cfg.General.ModeKeyBehavior = ModeKeyBehavior.Cycle;
        });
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
            int id = NextFreeId();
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
