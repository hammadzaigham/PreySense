// Copyright (C) 2026 PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting.Layout;

/// <summary>
/// Generalized N-zone keyboard layout projection between 128-cell per-key <see cref="Frame"/>
/// and 1..N horizontal lighting zones (3-zone Clubman, 4-zone Nitro/ENE, lightbars, etc.).
/// </summary>
public static class ZoneLayout
{
    public const int MaxCachedZones = 16;

    static readonly int[][] CachedMaps = BuildCachedMaps();

    /// <summary>The zone index (0..zoneCount-1) for <paramref name="cell"/>, or -1 if unmapped.</summary>
    public static int ZoneOf(int cell, int zoneCount)
    {
        if (zoneCount <= 0 || cell is < 0 or >= Frame.CellCount) return -1;
        if (zoneCount == 4) return FourZoneLayout.ZoneOf(cell);
        if (zoneCount == 3) return ThreeZoneLayout.ZoneOf(cell);
        if (zoneCount <= MaxCachedZones) return CachedMaps[zoneCount][cell];

        if (PhysicalLayout.ForCell(cell) is not { } rect) return -1;
        return Math.Clamp((int)(rect.CenterX / PhysicalLayout.Width * zoneCount), 0, zoneCount - 1);
    }

    /// <summary>The zone index for <paramref name="key"/>, or -1 if unmapped.</summary>
    public static int ZoneOf(Key key, int zoneCount) => ZoneOf(key.Cell, zoneCount);

    /// <summary>Averages each zone's cells into a new <see cref="Rgb"/> array of length <paramref name="zoneCount"/>.</summary>
    public static Rgb[] Average(ReadOnlySpan<Rgb> cells, int zoneCount)
    {
        if (zoneCount <= 0) throw new ArgumentOutOfRangeException(nameof(zoneCount));
        if (zoneCount == 4) return FourZoneLayout.Average(cells);
        if (zoneCount == 3) return ThreeZoneLayout.Average(cells);
        var zones = new Rgb[zoneCount];
        Average(cells, zoneCount, zones);
        return zones;
    }

    /// <summary>Averages each zone's cells into <paramref name="destination"/> with zero heap allocations.</summary>
    public static void Average(ReadOnlySpan<Rgb> cells, int zoneCount, Span<Rgb> destination)
    {
        if (zoneCount <= 0) throw new ArgumentOutOfRangeException(nameof(zoneCount));
        if (destination.Length < zoneCount)
            throw new ArgumentException($"Destination must hold at least {zoneCount} zones.", nameof(destination));

        if (zoneCount == 4) { FourZoneLayout.Average(cells, destination); return; }
        if (zoneCount == 3) { ThreeZoneLayout.Average(cells, destination); return; }

        int[]? map = zoneCount <= MaxCachedZones ? CachedMaps[zoneCount] : null;
        Span<int> r = zoneCount <= 64 ? stackalloc int[zoneCount] : new int[zoneCount];
        Span<int> g = zoneCount <= 64 ? stackalloc int[zoneCount] : new int[zoneCount];
        Span<int> b = zoneCount <= 64 ? stackalloc int[zoneCount] : new int[zoneCount];
        Span<int> n = zoneCount <= 64 ? stackalloc int[zoneCount] : new int[zoneCount];

        for (int cell = 0; cell < cells.Length && cell < Frame.CellCount; cell++)
        {
            int zone = map is not null ? map[cell] : ZoneOf(cell, zoneCount);
            if (zone < 0 || zone >= zoneCount) continue;
            r[zone] += cells[cell].R;
            g[zone] += cells[cell].G;
            b[zone] += cells[cell].B;
            n[zone]++;
        }

        for (int zone = 0; zone < zoneCount; zone++)
        {
            destination[zone] = n[zone] == 0
                ? Rgb.Black
                : new Rgb((byte)(r[zone] / n[zone]), (byte)(g[zone] / n[zone]), (byte)(b[zone] / n[zone]));
        }
    }

    /// <summary>Spreads <paramref name="zones"/> onto 128-cell <paramref name="cells"/>.</summary>
    public static void Spread(IReadOnlyList<Rgb> zones, Span<Rgb> cells, int zoneCount)
    {
        if (zoneCount <= 0) throw new ArgumentOutOfRangeException(nameof(zoneCount));
        if (zoneCount == 4) { FourZoneLayout.Spread(zones, cells); return; }
        if (zoneCount == 3) { ThreeZoneLayout.Spread(zones, cells); return; }

        int[]? map = zoneCount <= MaxCachedZones ? CachedMaps[zoneCount] : null;
        for (int cell = 0; cell < cells.Length && cell < Frame.CellCount; cell++)
        {
            int zone = map is not null ? map[cell] : ZoneOf(cell, zoneCount);
            cells[cell] = zone >= 0 && zone < zones.Count ? zones[zone] : Rgb.Black;
        }
    }

    /// <summary>Spreads <paramref name="zones"/> onto 128-cell <paramref name="cells"/> from a span.</summary>
    public static void Spread(ReadOnlySpan<Rgb> zones, Span<Rgb> cells, int zoneCount)
    {
        if (zoneCount <= 0) throw new ArgumentOutOfRangeException(nameof(zoneCount));
        if (zoneCount == 4) { FourZoneLayout.Spread(zones, cells); return; }
        if (zoneCount == 3) { ThreeZoneLayout.Spread(zones, cells); return; }

        int[]? map = zoneCount <= MaxCachedZones ? CachedMaps[zoneCount] : null;
        for (int cell = 0; cell < cells.Length && cell < Frame.CellCount; cell++)
        {
            int zone = map is not null ? map[cell] : ZoneOf(cell, zoneCount);
            cells[cell] = zone >= 0 && zone < zones.Length ? zones[zone] : Rgb.Black;
        }
    }

    static int[][] BuildCachedMaps()
    {
        var maps = new int[MaxCachedZones + 1][];
        for (int count = 1; count <= MaxCachedZones; count++)
        {
            if (count == 3 || count == 4) continue;
            var map = new int[Frame.CellCount];
            Array.Fill(map, -1);
            foreach (var key in KeyMap.Keys)
            {
                if (PhysicalLayout.For(key.Label) is not { } rect) continue;
                map[key.Cell] = count == 1
                    ? 0
                    : Math.Clamp((int)(rect.CenterX / PhysicalLayout.Width * count), 0, count - 1);
            }
            maps[count] = map;
        }
        return maps;
    }
}
