using PreySense.Core.Configuration;
using HotkeyCodeTable = PreySense.Core.Hardware.HotkeyCodeTable;
using DashboardKeys = PreySense.HidModeKeyWatcher.DashboardActivationDeduplicator;

namespace PreySense.Frontend.Services;

/// <summary>
/// One physical Predator press belongs to the first input stream that saw its make.
/// The low-level hook can suppress input. WM_INPUT can only observe unblocked keys,
/// including foreground presses for which Windows skipped the hook.
/// </summary>
internal sealed class PredatorShortcutState(DashboardKeys? dashboard)
{
    internal sealed record Capture(bool Predator, Action<KeyboardShortcut> Callback);
    internal readonly record struct Decision(bool Consumed, HotkeyAction? Action = null, Capture? Recording = null);
    private readonly record struct Press(long LastDown, bool Consumed);

    private readonly object _sync = new();
    // Separate repeats for the hook and raw input. A key that the hook passed
    // through must still be eligible for its first device-qualified raw make.
    private readonly Press?[] _hookPresses = new Press?[0x300];
    private readonly Press?[] _rawPresses = new Press?[0x300];
    private nint? _owner; // null = up, zero = hook, otherwise the raw keyboard handle
    private long _pressedAt;
    private bool _used;
    private Capture? _capture;

    internal static bool IsModifier(uint vk, uint scan, bool extended) =>
        extended && scan == HotkeyCodeTable.PredatorScanCode && vk is 0 or 0xFF;

    internal void SetCapture(Capture? capture)
    {
        lock (_sync) _capture = capture;
    }

    internal void ResetInput(bool focusChanged)
    {
        lock (_sync)
        {
            Array.Clear(_rawPresses);
            // A consumed hook press still owns its release if its action changed focus.
            if (!focusChanged) Array.Clear(_hookPresses);
            if (_owner.HasValue) CancelModifier();
            if (!focusChanged) dashboard?.CancelHidPress();
        }
    }

    private void CancelModifier()
    {
        _owner = null;
        dashboard?.CancelKeyboardPress();
    }

    internal Decision Transition(nint device, uint vk, uint scan, bool extended, bool down, long now,
        PredatorShortcutKeys? bindings)
    {
        lock (_sync)
        {
            if (_owner.HasValue && now - _pressedAt > DashboardKeys.KeyboardHoldTimeoutMs)
                CancelModifier();

            if (IsModifier(vk, scan, extended))
            {
                if (down && _owner is null)
                {
                    _owner = device;
                    _pressedAt = now;
                    _used = false;
                    dashboard?.KeyboardPressed(now);
                }
                else if (!down && _owner == device)
                {
                    _owner = null;
                    if (dashboard?.KeyboardReleased(now, !_used) ?? !_used)
                        return new(true, HotkeyAction.Dashboard);
                }
                return new(true);
            }

            if (vk is 0 or >= 0xFF) return default;
            if (device != 0 && _owner is not null and not 0 && _owner != device) return default;
            bool hook = device == 0;
            uint slot = scan is > 0 and <= 0xFF
                ? scan + (extended ? 0x100u : 0u)
                : 0x200u + vk;
            ref var press = ref (hook ? _hookPresses : _rawPresses)[slot];
            if (!down)
            {
                bool consumed = press?.Consumed == true;
                press = null;
                return new(consumed);
            }
            if (press is { } held && now - held.LastDown <= DashboardKeys.KeyboardHoldTimeoutMs)
            {
                press = held with { LastDown = now };
                return new(held.Consumed);
            }

            if (hook && _capture is { } capture && KeyboardShortcut.IsSupportedKey(vk))
            {
                _capture = null;
                press = new(now, true);
                return new(true, Recording: capture);
            }

            // Chicony can report the modifier through HID alone. The first
            // stream to receive the companion owns its repeats.
            bool modifier = _owner == device;
            if (_owner is null && dashboard?.IsHidPressed(now) == true)
            {
                var other = (hook ? _rawPresses : _hookPresses)[slot];
                modifier = other is not { Consumed: true } previous ||
                    now - previous.LastDown > DashboardKeys.KeyboardHoldTimeoutMs;
            }
            if (modifier && _capture is null && bindings?.FindAction(vk) is { } action)
            {
                press = new(now, true);
                _used = true;
                dashboard?.MarkHidUsedInCombo(now);
                return new(true, action);
            }

            press = new(now, false);
            return default;
        }
    }
}
