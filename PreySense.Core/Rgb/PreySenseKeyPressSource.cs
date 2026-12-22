// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Helpers;
using PreySense.Lighting.Input;
using PreySense.Lighting.Layout;

namespace PreySense.Rgb;

/// <summary>
/// Reuses PreySense's Raw Input or global hook via <see cref="KeyboardActivity.PhysicalKeyEventDown"/>
/// whenever available so reactive typing never installs a duplicate <c>WH_KEYBOARD_LL</c> hook.
/// Falls back to <see cref="WindowsKeyHook"/> when no global hook is active.
/// </summary>
public sealed class PreySenseKeyPressSource : IKeyPressSource
{
    private readonly WindowsKeyHook? _fallbackHook;
    private bool _disposed;

    public event Action<int>? CellPressed;

    public PreySenseKeyPressSource()
    {
        if (KeyboardActivity.HasActiveScanHook || KeyboardActivity.IsBuiltInWakeIsolationActive)
        {
            KeyboardActivity.PhysicalKeyEventDown += OnPhysicalKeyEventDown;
        }
        else
        {
            _fallbackHook = new WindowsKeyHook();
            _fallbackHook.CellPressed += OnFallbackCellPressed;
        }
    }

    private void OnPhysicalKeyEventDown(uint scanCode, bool extended, uint vkCode)
    {
        if (_disposed) return;
        if (ScanCodes.CellFor((int)scanCode, extended, vkCode) is int cell) CellPressed?.Invoke(cell);
    }

    private void OnFallbackCellPressed(int cell)
    {
        if (!_disposed) CellPressed?.Invoke(cell);
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        KeyboardActivity.PhysicalKeyEventDown -= OnPhysicalKeyEventDown;
        if (_fallbackHook is not null)
        {
            _fallbackHook.CellPressed -= OnFallbackCellPressed;
            _fallbackHook.Dispose();
        }
    }
}
