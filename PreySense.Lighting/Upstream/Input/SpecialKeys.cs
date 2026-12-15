// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting.Input;

/// <summary>Keys the keyboard reports on a collection of its own, outside normal typing.</summary>
public enum SpecialKey { None, Predator, BrightnessDown, BrightnessUp }

/// <summary>
/// The reports of the keyboard's special-key collection (usage page 0x88, three bytes, report id 4). Confirmed on a
/// PH16-71 (2026-11-15): pressed, the PREDATOR key sends <c>04 81 FF</c>, Fn+F11 (dimmer) <c>04 7D FF</c> and Fn+F12
/// (brighter) <c>04 7C FF</c>; letting go of any of them sends <c>04 00 00</c>.
/// </summary>
public static class SpecialKeyReports
{
    public const ushort UsagePage = 0x0088;

    const byte ReportId = 4, Pressed = 0xFF;

    /// <summary>The key this report says was just pressed, or <see cref="SpecialKey.None"/> for a release or anything else.</summary>
    public static SpecialKey Parse(ReadOnlySpan<byte> report)
    {
        if (report.Length < 3 || report[0] != ReportId || report[2] != Pressed) return SpecialKey.None;
        return report[1] switch
        {
            0x81 => SpecialKey.Predator,
            0x7D => SpecialKey.BrightnessDown,
            0x7C => SpecialKey.BrightnessUp,
            _ => SpecialKey.None,
        };
    }
}

/// <summary>
/// The brightness levels the keyboard's own Fn+F11 and Fn+F12 move between (seen on a PH16-71). The keyboard steps
/// its level by itself when those keys are pressed, but every frame the engine sends carries a brightness and puts
/// it straight back. So the engine takes the same step, and the two agree.
/// </summary>
public static class BrightnessSteps
{
    public static readonly IReadOnlyList<int> Levels = [0, 12, 25, 37, 50];

    /// <summary>The next level above or below <paramref name="current"/>, which need not be one of the levels itself.</summary>
    public static int Next(int current, bool brighter)
    {
        if (brighter)
        {
            foreach (int level in Levels) if (level > current) return level;
            return Levels[^1];
        }
        for (int i = Levels.Count - 1; i >= 0; i--) if (Levels[i] < current) return Levels[i];
        return Levels[0];
    }
}
