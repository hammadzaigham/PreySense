using System;

namespace PreySense.Core.Hardware;

public enum HotkeyTransportSource
{
    KeyboardHook = 0,
    Hid = 1,
    AcpiWmi = 2
}

public enum HotkeyAction
{
    Dashboard = 0,
    ModeCycle = 1,
    BrightnessDown = 2,
    BrightnessUp = 3
}

/// <summary>
/// Centralizes cross-transport hotkey deduplication across scan-code (<c>KeyboardHook</c>),
/// HID (<see cref="HidModeKeyWatcher"/>), and ACPI/WMI (<see cref="TurboKeyWatcher"/>) sources
/// while keeping the originating transport distinct.
/// </summary>
public sealed class HotkeyCoordinator
{
    public const int DefaultModeCooldownMs = 350;
    public const int DefaultBrightnessCooldownMs = 150;

    public static HotkeyCoordinator Shared { get; } = new();

    private readonly object _gate = new();
    private readonly long _modeCooldownMs;
    private readonly long _brightnessCooldownMs;
    private long _lastModeTickMs = long.MinValue;
    private long _lastBrightnessTickMs = long.MinValue;
    private int _lastBrightnessDelta;

    public HidModeKeyWatcher.DashboardActivationDeduplicator Dashboard { get; }

    public HotkeyCoordinator(
        int dashboardWindowMs = HidModeKeyWatcher.DashboardActivationDeduplicator.DefaultWindowMs,
        int modeCooldownMs = DefaultModeCooldownMs,
        int brightnessCooldownMs = DefaultBrightnessCooldownMs)
    {
        Dashboard = new HidModeKeyWatcher.DashboardActivationDeduplicator(dashboardWindowMs);
        _modeCooldownMs = Math.Max(0, modeCooldownMs);
        _brightnessCooldownMs = Math.Max(0, brightnessCooldownMs);
    }

    public bool TryAcceptModeKey(HotkeyTransportSource source, long nowMs)
    {
        _ = source;
        lock (_gate)
        {
            if (_lastModeTickMs != long.MinValue && nowMs >= _lastModeTickMs && nowMs - _lastModeTickMs < _modeCooldownMs)
                return false;

            _lastModeTickMs = nowMs;
            return true;
        }
    }

    public bool TryAcceptBrightness(HotkeyTransportSource source, int delta, long nowMs)
    {
        _ = source;
        lock (_gate)
        {
            if (_lastBrightnessTickMs != long.MinValue
                && _lastBrightnessDelta == delta
                && nowMs >= _lastBrightnessTickMs
                && nowMs - _lastBrightnessTickMs < _brightnessCooldownMs)
            {
                return false;
            }

            _lastBrightnessTickMs = nowMs;
            _lastBrightnessDelta = delta;
            return true;
        }
    }

    public void Reset()
    {
        lock (_gate)
        {
            _lastModeTickMs = long.MinValue;
            _lastBrightnessTickMs = long.MinValue;
            _lastBrightnessDelta = 0;
        }
    }
}
