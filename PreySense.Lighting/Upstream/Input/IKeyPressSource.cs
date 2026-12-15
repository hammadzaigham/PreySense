// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting.Input;

/// <summary>Reports which lighting cell was pressed. Only cell numbers leave the source: no characters, nothing stored.</summary>
public interface IKeyPressSource : IDisposable
{
    /// <summary>Raised once per physical press (auto-repeat is ignored), on a background thread. Keep handlers fast.</summary>
    event Action<int>? CellPressed;
}
