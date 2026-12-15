// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

namespace PreySense.Lighting.Layout;

/// <summary>Which keyboard the engine draws and drives.</summary>
public enum LaptopLayout
{
    /// <summary>Per-key addressable keyboard (e.g., Helios PH16-71 / Sunrex / Darfon).</summary>
    Helios,

    /// <summary>Nitro 5 AN515-57: four lighting zones, left to right.</summary>
    Nitro,

    /// <summary>Four lighting zones on any other 4-zone EC/ENE/HID laptop.</summary>
    FourZones,

    /// <summary>Three lighting zones (e.g., Predator Triton PT314-51s / Clubman).</summary>
    ThreeZones,
}

public static class LaptopLayouts
{
    public static LaptopLayout For(string? model, bool fourZones = false) =>
        IsKnownFourZoneModel(model) ? LaptopLayout.Nitro
        : IsKnownThreeZoneModel(model) ? LaptopLayout.ThreeZones
        : fourZones && !IsKnownPerKeyModel(model) ? LaptopLayout.FourZones
        : LaptopLayout.Helios;

    public static LaptopLayout For(string? model, int zoneCount) => zoneCount switch
    {
        3 => LaptopLayout.ThreeZones,
        4 => IsKnownFourZoneModel(model) ? LaptopLayout.Nitro : LaptopLayout.FourZones,
        _ => For(model, fourZones: false),
    };

    /// <summary>True when the keyboard lights in zones rather than key by key.</summary>
    public static bool HasZones(this LaptopLayout layout) => layout is LaptopLayout.Nitro or LaptopLayout.FourZones or LaptopLayout.ThreeZones;

    /// <summary>The number of zones for a zone layout (3 or 4), or 0 for per-key.</summary>
    public static int ZoneCount(this LaptopLayout layout) => layout switch
    {
        LaptopLayout.ThreeZones => 3,
        LaptopLayout.Nitro or LaptopLayout.FourZones => 4,
        _ => 0,
    };

    public static string ShortName(LaptopLayout layout, string? model = null) => layout switch
    {
        LaptopLayout.Nitro => "Nitro",
        LaptopLayout.ThreeZones => IsNitro(model) ? "Nitro" : "Predator",
        LaptopLayout.FourZones => IsNitro(model) ? "Nitro" : "Predator",
        _ => "Helios",
    };

    /// <summary>Key caps to change from the Helios's, or null.</summary>
    public static IReadOnlyDictionary<string, string>? CapsFor(LaptopLayout layout, string? model) =>
        layout == LaptopLayout.Nitro || (layout.HasZones() && IsNitro(model)) ? NitroCaps : null;

    static bool IsNitro(string? model) => model?.Contains("Nitro", StringComparison.OrdinalIgnoreCase) == true;

    static bool IsKnownFourZoneModel(string? model) =>
        model?.Contains("AN515-57", StringComparison.OrdinalIgnoreCase) == true;

    static bool IsKnownThreeZoneModel(string? model) =>
        model?.Contains("PT314-51s", StringComparison.OrdinalIgnoreCase) == true;

    static bool IsKnownPerKeyModel(string? model) =>
        model?.Contains("PH16-71", StringComparison.OrdinalIgnoreCase) == true;

    public static string Describe(LaptopLayout layout, string? model)
    {
        string modelLabel = string.IsNullOrWhiteSpace(model) ? "Unknown laptop" : model.Trim();
        return layout switch
        {
            LaptopLayout.ThreeZones => $"{modelLabel} · 3 lighting zones",
            LaptopLayout.Nitro or LaptopLayout.FourZones => $"{modelLabel} · 4 lighting zones",
            _ when IsKnownPerKeyModel(model) => $"{modelLabel} · every key lit on its own",
            _ => $"Helios 16 layout · this laptop: {modelLabel}",
        };
    }

    /// <summary>Key caps printed differently on the Nitro (labels as in <see cref="KeyMap"/>).</summary>
    public static IReadOnlyDictionary<string, string> NitroCaps { get; } = new Dictionary<string, string>
    {
        ["Predator"] = "Nitro",   // the NitroSense key above the numpad
    };
}

/// <summary>
/// How the Nitro 5 AN515-57's four zones lie under the keys, by each key's position in <see cref="PhysicalLayout"/>.
/// Effects still render per key; a zone shows the average of its keys. The boundaries are where they look to be on
/// the laptop: the main block in three equal parts, then the arrows and the numpad.
/// </summary>
public static class FourZoneLayout
{
    public const int Zones = 4;

    /// <summary>Left edge of zones 2, 3 and 4, in layout units. The main block is about 945 wide.</summary>
    public static readonly double[] ZoneStarts = [315, 630, 950];

    static readonly HashSet<string> ArrowKeys = new(["Up", "Down", "Left", "Right"], StringComparer.OrdinalIgnoreCase);

    static readonly int[] ZoneByCell = Build();

    /// <summary>The zone (0 = left .. 3) the key in this cell belongs to, or -1 for a cell with no key.</summary>
    public static int ZoneOf(int cell) => cell is >= 0 and < Frame.CellCount ? ZoneByCell[cell] : -1;

    /// <summary>The zone a key is in, by its label.</summary>
    public static int ZoneOf(Key key) => ZoneOf(key.Cell);

    /// <summary>One colour per zone: the average of the keys in it.</summary>
    public static Rgb[] Average(ReadOnlySpan<Rgb> cells)
    {
        var zones = new Rgb[Zones];
        Average(cells, zones);
        return zones;
    }

    /// <summary>Writes one colour per zone into <paramref name="destination"/> with zero heap allocations.</summary>
    public static void Average(ReadOnlySpan<Rgb> cells, Span<Rgb> destination)
    {
        if (destination.Length < Zones) throw new ArgumentException($"Destination must hold at least {Zones} zones.", nameof(destination));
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
            destination[zone] = n[zone] == 0 ? Rgb.Black : new Rgb((byte)(r[zone] / n[zone]), (byte)(g[zone] / n[zone]), (byte)(b[zone] / n[zone]));
    }

    /// <summary>Paints every key with its zone's colour: how the 4-zone keyboard will look.</summary>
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

    /// <summary>The zone a key at this horizontal position (its centre, in layout units) belongs to.</summary>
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
            zones[key.Cell] = ArrowKeys.Contains(key.Label) ? Zones - 1 : ZoneAt(rect.CenterX);
        }
        return zones;
    }
}
