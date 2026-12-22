// Copyright (C) 2026 PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting.Layout;

/// <summary>
/// Bridges PreySense OEM USB keyboard key names/indexes (Acer, Darfon, Sunrex) and EC/HID zone arrays
/// to RaptorSense's 128-cell <see cref="Frame"/> and <see cref="KeyMap"/> coordinates.
/// </summary>
public static class OemKeyBridge
{
    static readonly Dictionary<string, string> OemNameToKeyMapLabel = new(StringComparer.OrdinalIgnoreCase)
    {
        ["Left Control"] = "Ctrl",
        ["Left Shift"] = "Shift",
        ["Caps Lock"] = "Caps",
        ["Left Fn"] = "Fn",
        ["Left Windows"] = "Win",
        ["Left Alt"] = "Alt",
        ["Left Space"] = "Space",
        ["Right Space"] = "Space",
        ["Right Alt"] = "AltGr",
        ["Option"] = "Menu",
        ["Right Control"] = "RCtrl",
        ["Right Shift"] = "RShift",
        ["Escape"] = "Esc",
        ["Backspace"] = "Bksp",
        ["Left Enter"] = "Enter",
        ["\\ (ANSI)"] = "\\",
        ["Print Screen"] = "PrtSc",
        ["Insert"] = "Ins",
        ["Delete"] = "Del",
        ["Left Arrow"] = "Left",
        ["Right Arrow"] = "Right",
        ["Up Arrow"] = "Up",
        ["Down Arrow"] = "Down",
        ["Num Lock"] = "NumLk",
        ["Number Pad 0"] = "Num0",
        ["Number Pad 1"] = "Num1",
        ["Number Pad 2"] = "Num2",
        ["Number Pad 3"] = "Num3",
        ["Number Pad 4"] = "Num4",
        ["Number Pad 5"] = "Num5",
        ["Number Pad 6"] = "Num6",
        ["Number Pad 7"] = "Num7",
        ["Number Pad 8"] = "Num8",
        ["Number Pad 9"] = "Num9",
        ["Number Pad ."] = "Num.",
        ["Number Pad /"] = "Num/",
        ["Number Pad *"] = "Num*",
        ["Number Pad -"] = "Num-",
        ["Number Pad +"] = "Num+",
        ["Number Pad Enter"] = "NumEnt",
        ["PredatorSense"] = "Predator",
        ["Media Previous"] = "Prev",
        ["Media Play/Pause"] = "Play",
        ["Media Next Track"] = "Next",
        ["Volume Down"] = "Prev",
        ["Volume Up"] = "Play",
        ["Mute"] = "Next",
        ["Pause/Break"] = "PrtSc",
        ["Home"] = "Ins",
        ["Page Up"] = "Ins",
        ["Page Down"] = "Del",
        ["042"] = "\\",
        ["045"] = "\\",
        ["014"] = "Bksp",
        ["056"] = "/",
        ["131"] = "Space",
    };

    /// <summary>Resolves an OEM USB key name (Acer/Darfon/Sunrex) to a <see cref="KeyMap"/> label, or null if unknown.</summary>
    public static string? ToKeyMapLabel(string? oemKeyName)
    {
        if (string.IsNullOrWhiteSpace(oemKeyName)) return null;
        string trimmed = oemKeyName.Trim();
        if (KeyMap.Find(trimmed) is { } direct) return direct.Label;
        if (OemNameToKeyMapLabel.TryGetValue(trimmed, out var mapped) && KeyMap.Find(mapped) is { } found)
            return found.Label;
        return null;
    }

    /// <summary>
    /// Resolves the <see cref="Frame"/> cell index (0..127) for an OEM USB key name,
    /// falling back to <paramref name="fallbackOemIndex"/> only if the name is unmapped and the index is in range.
    /// </summary>
    public static int CellForOemKeyName(string? oemKeyName, int fallbackOemIndex = -1)
    {
        if (ToKeyMapLabel(oemKeyName) is { } label && KeyMap.Find(label) is { } key)
            return key.Cell;
        return fallbackOemIndex is >= 0 and < Frame.CellCount ? fallbackOemIndex : -1;
    }

    /// <summary>
    /// Builds a precomputed lookup array <c>map[oemIndex] = frameCell</c> (or -1 if unmapped)
    /// so per-frame OEM buffer translation runs with zero allocations.
    /// </summary>
    public static int[] BuildOemIndexToFrameCellMap(IEnumerable<(int OemIndex, string Name)> oemKeys, int oemBufferLength = Frame.CellCount)
    {
        ArgumentNullException.ThrowIfNull(oemKeys);
        int maxIndex = oemBufferLength - 1;
        var pairs = oemKeys as IList<(int OemIndex, string Name)> ?? oemKeys.ToList();
        for (int i = 0; i < pairs.Count; i++)
            if (pairs[i].OemIndex > maxIndex) maxIndex = pairs[i].OemIndex;

        var map = new int[Math.Max(0, maxIndex + 1)];
        Array.Fill(map, -1);
        for (int i = 0; i < pairs.Count; i++)
        {
            var (oemIndex, name) = pairs[i];
            if (oemIndex < 0 || oemIndex >= map.Length) continue;
            if (string.Equals(name, "Unused", StringComparison.OrdinalIgnoreCase)) continue;
            map[oemIndex] = CellForOemKeyName(name, oemIndex);
        }
        return map;
    }

    /// <summary>Copies 128-cell <paramref name="frameCells"/> into OEM-indexed <paramref name="oemColors"/>.</summary>
    public static void MapFrameToOemBuffer(
        ReadOnlySpan<Rgb> frameCells,
        ReadOnlySpan<int> oemIndexToFrameCell,
        Span<Rgb> oemColors)
    {
        int count = Math.Min(oemColors.Length, oemIndexToFrameCell.Length);
        for (int oemIndex = 0; oemIndex < count; oemIndex++)
        {
            int frameCell = oemIndexToFrameCell[oemIndex];
            oemColors[oemIndex] = (uint)frameCell < (uint)frameCells.Length ? frameCells[frameCell] : Rgb.Black;
        }
    }

    /// <summary>Maps OEM-indexed colors back onto 128-cell <paramref name="frameCells"/>.</summary>
    public static void MapOemColorsToFrame(
        IReadOnlyList<Rgb> oemColors,
        ReadOnlySpan<int> oemIndexToFrameCell,
        Span<Rgb> frameCells)
    {
        ArgumentNullException.ThrowIfNull(oemColors);
        frameCells.Clear();
        int count = Math.Min(oemColors.Count, oemIndexToFrameCell.Length);
        for (int oemIndex = 0; oemIndex < count; oemIndex++)
        {
            int frameCell = oemIndexToFrameCell[oemIndex];
            if ((uint)frameCell < (uint)frameCells.Length)
                frameCells[frameCell] = EffectMath.Max(frameCells[frameCell], oemColors[oemIndex]);
        }
    }

    /// <summary>Maps 128-cell <paramref name="frameCells"/> to <paramref name="zoneColors"/>.<c>Length</c> zones.</summary>
    public static void MapFrameToZones(ReadOnlySpan<Rgb> frameCells, Span<Rgb> zoneColors)
    {
        if (zoneColors.IsEmpty) return;
        ZoneLayout.Average(frameCells, zoneColors.Length, zoneColors);
    }

    /// <summary>Maps <paramref name="zoneColors"/> onto 128-cell <paramref name="frameCells"/>.</summary>
    public static void MapZoneColorsToFrame(ReadOnlySpan<Rgb> zoneColors, Span<Rgb> frameCells)
    {
        if (zoneColors.IsEmpty) { frameCells.Clear(); return; }
        ZoneLayout.Spread(zoneColors, frameCells, zoneColors.Length);
    }
}
