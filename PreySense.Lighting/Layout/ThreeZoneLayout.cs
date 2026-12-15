// Copyright (C) 2026 PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting.Layout;

/// <summary>
/// Maps the 128-cell keyboard frame onto three balanced left-to-right lighting zones
/// (e.g., Predator Triton PT314-51s / Clubman 3-zone EC keyboards).
/// </summary>
public static class ThreeZoneLayout
{
    public const int Zones = 3;

    /// <summary>Left edge of zones 1 and 2 in <see cref="PhysicalLayout"/> units (full width ~1185).</summary>
    public static readonly double[] ZoneStarts = [395, 790];

    static readonly int[] ZoneByCell = Build();

    /// <summary>The zone (0 = left .. 2 = right) the key in this cell belongs to, or -1 for a cell with no key.</summary>
    public static int ZoneOf(int cell) => cell is >= 0 and < Frame.CellCount ? ZoneByCell[cell] : -1;

    /// <summary>The zone a key belongs to.</summary>
    public static int ZoneOf(Key key) => ZoneOf(key.Cell);

    /// <summary>One colour per zone: the average of the keys in it.</summary>
    public static Rgb[] Average(ReadOnlySpan<Rgb> cells)
    {
        var zones = new Rgb[Zones];
        Average(cells, zones);
        return zones;
    }

    /// <summary>Writes one colour per zone into <paramref name="destination"/> with zero allocations.</summary>
    public static void Average(ReadOnlySpan<Rgb> cells, Span<Rgb> destination)
    {
        if (destination.Length < Zones)
            throw new ArgumentException($"Destination must hold at least {Zones} zones.", nameof(destination));

        Span<int> r = stackalloc int[Zones], g = stackalloc int[Zones],
            b = stackalloc int[Zones], n = stackalloc int[Zones];

        for (int cell = 0; cell < cells.Length && cell < Frame.CellCount; cell++)
        {
            int zone = ZoneByCell[cell];
            if (zone < 0) continue;
            r[zone] += cells[cell].R;
            g[zone] += cells[cell].G;
            b[zone] += cells[cell].B;
            n[zone]++;
        }

        for (int zone = 0; zone < Zones; zone++)
        {
            destination[zone] = n[zone] == 0
                ? Rgb.Black
                : new Rgb((byte)(r[zone] / n[zone]), (byte)(g[zone] / n[zone]), (byte)(b[zone] / n[zone]));
        }
    }

    /// <summary>Paints every key with its zone's colour.</summary>
    public static void Spread(IReadOnlyList<Rgb> zones, Span<Rgb> cells)
    {
        for (int cell = 0; cell < cells.Length && cell < Frame.CellCount; cell++)
        {
            int zone = ZoneByCell[cell];
            cells[cell] = zone >= 0 && zone < zones.Count ? zones[zone] : Rgb.Black;
        }
    }

    /// <summary>Paints every key with its zone's colour from a span.</summary>
    public static void Spread(ReadOnlySpan<Rgb> zones, Span<Rgb> cells)
    {
        for (int cell = 0; cell < cells.Length && cell < Frame.CellCount; cell++)
        {
            int zone = ZoneByCell[cell];
            cells[cell] = zone >= 0 && zone < zones.Length ? zones[zone] : Rgb.Black;
        }
    }

    /// <summary>The 3-zone bucket at horizontal position <paramref name="centerX"/> in layout units.</summary>
    public static int ZoneAt(double centerX)
    {
        int zone = 0;
        while (zone < ZoneStarts.Length && centerX >= ZoneStarts[zone]) zone++;
        return zone;
    }

    static int[] Build()
    {
        var zones = new int[Frame.CellCount];
        Array.Fill(zones, -1);
        foreach (var key in KeyMap.Keys)
        {
            if (PhysicalLayout.For(key.Label) is not { } rect) continue;
            zones[key.Cell] = ZoneAt(rect.CenterX);
        }
        return zones;
    }
}
