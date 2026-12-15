using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Windows;
using System.Windows.Media;

namespace PreySense.Frontend.Controls.Lighting;

/// <summary>Compact RGB color value matching the 128-cell lighting frame contract.</summary>
public readonly record struct LightingRgb(byte R, byte G, byte B)
{
    public static readonly LightingRgb Black = new(0, 0, 0);
    public static readonly LightingRgb White = new(255, 255, 255);
    public static readonly LightingRgb PredatorTeal = new(0x00, 0xAE, 0xC7);
    public static readonly LightingRgb SecondaryPink = new(0xFF, 0x00, 0x80);

    public static LightingRgb FromMediaColor(Color c) => new(c.R, c.G, c.B);
    public Color ToMediaColor() => Color.FromRgb(R, G, B);
    public string ToHex() => $"#{R:X2}{G:X2}{B:X2}";
    public string ToBareHex() => $"{R:X2}{G:X2}{B:X2}";

    public static bool TryParse(string? hex, out LightingRgb rgb)
    {
        rgb = Black;
        if (string.IsNullOrWhiteSpace(hex))
            return false;
        ReadOnlySpan<char> span = hex.AsSpan().Trim();
        if (span.Length > 0 && span[0] == '#')
            span = span[1..];
        if (span.Length != 6 || !uint.TryParse(span, NumberStyles.HexNumber, CultureInfo.InvariantCulture, out uint value))
            return false;
        rgb = new LightingRgb((byte)(value >> 16), (byte)(value >> 8), (byte)value);
        return true;
    }

    public static LightingRgb ParseOrDefault(string? hex, LightingRgb fallback) =>
        TryParse(hex, out var rgb) ? rgb : fallback;

    public static LightingRgb FromHsv(double hue, double saturation = 1.0, double value = 1.0)
    {
        hue = ((hue % 360.0) + 360.0) % 360.0;
        saturation = Math.Clamp(saturation, 0.0, 1.0);
        value = Math.Clamp(value, 0.0, 1.0);
        double c = value * saturation;
        double x = c * (1.0 - Math.Abs(hue / 60.0 % 2.0 - 1.0));
        double m = value - c;
        (double r, double g, double b) = (int)(hue / 60.0) switch
        {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        return new LightingRgb(ToByte(r + m), ToByte(g + m), ToByte(b + m));
    }

    public static LightingRgb Lerp(LightingRgb a, LightingRgb b, double t)
    {
        t = Math.Clamp(t, 0.0, 1.0);
        return new LightingRgb(
            (byte)Math.Clamp(Math.Round(a.R + (b.R - a.R) * t), 0, 255),
            (byte)Math.Clamp(Math.Round(a.G + (b.G - a.G) * t), 0, 255),
            (byte)Math.Clamp(Math.Round(a.B + (b.B - a.B) * t), 0, 255));
    }

    public LightingRgb Scale(double factor)
    {
        factor = Math.Clamp(factor, 0.0, 1.0);
        return new LightingRgb(
            (byte)Math.Clamp(Math.Round(R * factor), 0, 255),
            (byte)Math.Clamp(Math.Round(G * factor), 0, 255),
            (byte)Math.Clamp(Math.Round(B * factor), 0, 255));
    }

    public static LightingRgb Max(LightingRgb a, LightingRgb b) =>
        new(Math.Max(a.R, b.R), Math.Max(a.G, b.G), Math.Max(a.B, b.B));

    private static byte ToByte(double unit) => (byte)Math.Clamp(Math.Round(unit * 255.0), 0, 255);
}

/// <summary>Target topology detected for the active lighting keyboard.</summary>
public enum LightingKeyboardTopology
{
    PerKey = 0,
    FourZone = 1,
    ThreeZone = 2
}

/// <summary>Categories matching RaptorSense's effect gallery taxonomy.</summary>
public static class LightingCategoryIds
{
    public const string Basic = "Basic";
    public const string Animated = "Animated";
    public const string Ambient = "Ambient";
    public const string Patterns = "Patterns";
    public const string Nature = "Nature";
    public const string Space = "Space";
    public const string Retro = "Retro";
    public const string SciFi = "Sci-fi";
    public const string Celebrations = "Celebrations";
    public const string Handy = "Handy";
    public const string Music = "Music";
    public const string Typing = "Typing";
    public const string Keyboard = "Built into the keyboard";

    public static IReadOnlyList<string> Order { get; } =
    [
        Basic, Animated, Ambient, Patterns, Nature, Space, Retro, SciFi,
        Celebrations, Handy, Music, Typing, Keyboard
    ];

    public static string CategoryResourceKey(string category) => category switch
    {
        Basic => "Lighting_Cat_Basic",
        Animated => "Lighting_Cat_Animated",
        Ambient => "Lighting_Cat_Ambient",
        Patterns => "Lighting_Cat_Patterns",
        Nature => "Lighting_Cat_Nature",
        Space => "Lighting_Cat_Space",
        Retro => "Lighting_Cat_Retro",
        SciFi => "Lighting_Cat_SciFi",
        Celebrations => "Lighting_Cat_Celebrations",
        Handy => "Lighting_Cat_Handy",
        Music => "Lighting_Cat_Music",
        Typing => "Lighting_Cat_Typing",
        Keyboard => "Lighting_Cat_Keyboard",
        _ => "Lighting_Cat_Basic"
    };

    public static string CategoryDescriptionKey(string category) => category switch
    {
        Basic => "Lighting_CatDesc_Basic",
        Animated => "Lighting_CatDesc_Animated",
        Ambient => "Lighting_CatDesc_Ambient",
        Patterns => "Lighting_CatDesc_Patterns",
        Nature => "Lighting_CatDesc_Nature",
        Space => "Lighting_CatDesc_Space",
        Retro => "Lighting_CatDesc_Retro",
        SciFi => "Lighting_CatDesc_SciFi",
        Celebrations => "Lighting_CatDesc_Celebrations",
        Handy => "Lighting_CatDesc_Handy",
        Music => "Lighting_CatDesc_Music",
        Typing => "Lighting_CatDesc_Typing",
        Keyboard => "Lighting_CatDesc_Keyboard",
        _ => "Lighting_CatDesc_Basic"
    };
}

/// <summary>Physical 128-cell geometry and 3-zone / 4-zone mapping shared across preview, thumbnails, and animations.</summary>
public static class LightingCellGeometry
{
    public const int CellCount = 128;
    public const int Columns = 22;
    public const int Rows = 6;
    public const double Pitch = 64.3;

    public sealed record PhysicalKey(int Cell, string Label, string OemName, Rect Bounds)
    {
        public double CenterX => Bounds.X + Bounds.Width / 2.0;
        public double CenterY => Bounds.Y + Bounds.Height / 2.0;
    }

    public static IReadOnlyList<PhysicalKey> Keys { get; } = BuildKeys();
    public static double LayoutWidth { get; } = Keys.Max(k => k.Bounds.Right);
    public static double LayoutHeight { get; } = Keys.Max(k => k.Bounds.Bottom);

    private static readonly Dictionary<string, PhysicalKey> ByLabel = BuildLabelLookup();
    private static readonly PhysicalKey?[] ByCell = BuildCellLookup();
    private static readonly int[] FourZoneByCell = BuildZones(4);
    private static readonly int[] ThreeZoneByCell = BuildZones(3);

    public static PhysicalKey? FindByLabel(string? label) =>
        string.IsNullOrWhiteSpace(label) ? null : ByLabel.GetValueOrDefault(label.Trim());

    public static PhysicalKey? ForCell(int cell) =>
        cell is >= 0 and < CellCount ? ByCell[cell] : null;

    public static double NormalizedU(int cell)
    {
        if (ForCell(cell) is { } k && LayoutWidth > 0)
            return Math.Clamp(k.CenterX / LayoutWidth, 0.0, 1.0);
        return Math.Clamp((cell / Rows) / (double)(Columns - 1), 0.0, 1.0);
    }

    public static double NormalizedV(int cell)
    {
        if (ForCell(cell) is { } k && LayoutHeight > 0)
            return Math.Clamp(k.CenterY / LayoutHeight, 0.0, 1.0);
        return Math.Clamp((cell % Rows) / (double)(Rows - 1), 0.0, 1.0);
    }

    public static int ZoneOf(int cell, int zoneCount)
    {
        if (cell is < 0 or >= CellCount) return -1;
        return zoneCount == 3 ? ThreeZoneByCell[cell] : FourZoneByCell[cell];
    }

    public static void AverageIntoZones(ReadOnlySpan<LightingRgb> cells, Span<LightingRgb> zonesOut)
    {
        int count = zonesOut.Length;
        if (count <= 0) return;
        Span<int> r = stackalloc int[count];
        Span<int> g = stackalloc int[count];
        Span<int> b = stackalloc int[count];
        Span<int> n = stackalloc int[count];

        for (int cell = 0; cell < cells.Length && cell < CellCount; cell++)
        {
            int z = ZoneOf(cell, count);
            if (z < 0 || z >= count) continue;
            r[z] += cells[cell].R;
            g[z] += cells[cell].G;
            b[z] += cells[cell].B;
            n[z]++;
        }

        for (int z = 0; z < count; z++)
        {
            zonesOut[z] = n[z] == 0
                ? LightingRgb.Black
                : new LightingRgb((byte)(r[z] / n[z]), (byte)(g[z] / n[z]), (byte)(b[z] / n[z]));
        }
    }

    public static void SpreadZones(ReadOnlySpan<LightingRgb> zones, Span<LightingRgb> cellsOut)
    {
        int count = zones.Length;
        for (int cell = 0; cell < cellsOut.Length && cell < CellCount; cell++)
        {
            int z = ZoneOf(cell, count);
            cellsOut[cell] = z >= 0 && z < count ? zones[z] : LightingRgb.Black;
        }
    }

    public static LightingRgb[] ShiftCells(ReadOnlySpan<LightingRgb> cells, int dx, int dy)
    {
        var shifted = new LightingRgb[CellCount];
        foreach (var from in Keys)
        {
            var c = from.Cell < cells.Length ? cells[from.Cell] : LightingRgb.Black;
            if (c == LightingRgb.Black) continue;
            double reach = Math.Max(Pitch, (dx != 0 ? from.Bounds.Width : from.Bounds.Height) / 2.0 + Pitch / 2.0);
            double tx = from.CenterX + dx * reach;
            double ty = from.CenterY + dy * reach;

            int best = -1;
            double bestGap = Pitch / 2.0;
            double bestCenter = double.MaxValue;
            foreach (var other in Keys)
            {
                if (other.Cell == from.Cell) continue;
                double gapX = Math.Max(0.0, Math.Max(other.Bounds.X - tx, tx - other.Bounds.Right));
                double gapY = Math.Max(0.0, Math.Max(other.Bounds.Y - ty, ty - other.Bounds.Bottom));
                double gap = Math.Sqrt(gapX * gapX + gapY * gapY);
                double center = Math.Abs(other.CenterX - tx) + Math.Abs(other.CenterY - ty);
                if (gap < bestGap || (Math.Abs(gap - bestGap) < 1e-6 && center < bestCenter))
                {
                    best = other.Cell;
                    bestGap = gap;
                    bestCenter = center;
                }
            }
            if (best >= 0)
                shifted[best] = LightingRgb.Max(shifted[best], c);
        }
        return shifted;
    }

    private static List<PhysicalKey> BuildKeys()
    {
        const double keyW = 52, smallW = 46, fW = 45, rowH = 52, fRowH = 34;
        const double fRow = 0, row1 = 48, row2 = 114, row3 = 180, row4 = 246, row5 = 312;
        double[] numpadX = [967, 1025, 1082, 1139];

        var rects = new Dictionary<string, Rect>(StringComparer.OrdinalIgnoreCase);
        void Add(string label, double x, double y, double w, double h) => rects[label] = new Rect(x, y, w, h);
        void Run(string[] labels, double startX, double y)
        {
            for (int i = 0; i < labels.Length; i++)
                Add(labels[i], startX + i * Pitch, y, keyW, rowH);
        }

        string[] fRowLabels = ["Esc", "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "PrtSc", "Ins", "Del"];
        double[] fX = [0, 69, 126, 183, 240, 309, 366, 423, 480, 549, 606, 663, 720, 789, 846, 903];
        for (int i = 0; i < fRowLabels.Length; i++)
            Add(fRowLabels[i], fX[i], fRow, i == 0 ? 47 : fW, fRowH);
        string[] media = ["Prev", "Play", "Next", "Power"];
        for (int i = 0; i < media.Length; i++)
            Add(media[i], numpadX[i], fRow, fW, fRowH);

        Add("`", 0, row1, 50, rowH);
        Run(["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "="], 57, row1);
        Add("Bksp", 828, row1, 117, rowH);

        Add("Tab", 0, row2, 75, rowH);
        Run(["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "[", "]"], 87, row2);
        Add("\\", 859, row2, 86, rowH);

        Add("Caps", 0, row3, 87, rowH);
        Run(["A", "S", "D", "F", "G", "H", "J", "K", "L", ";", "'"], 97, row3);
        Add("Enter", 805, row3, 140, rowH);

        Add("Shift", 0, row4, 117, rowH);
        Run(["Z", "X", "C", "V", "B", "N", "M", ",", ".", "/"], 129, row4);
        Add("RShift", 773, row4, 112, rowH);
        Add("Up", 897, row4, 50, rowH);

        Run(["Ctrl", "Fn", "Win", "Alt"], 0, row5);
        Add("Space", 257, row5, 312, rowH);
        Run(["AltGr", "Menu"], 580, row5);
        Add("RCtrl", 709, row5, 110, rowH);
        Add("Left", 832, row5, 50, rowH);
        Add("Down", 897, row5, 50, rowH);
        Add("Right", 961, row5, 50, rowH);

        string[][] numpad =
        [
            ["Predator", "NumLk", "Num/", "Num*"],
            ["Num7", "Num8", "Num9", "Num-"],
            ["Num4", "Num5", "Num6", "Num+"],
            ["Num1", "Num2", "Num3"],
        ];
        double[] numpadY = [row1, row2, row3, row4];
        for (int r = 0; r < numpad.Length; r++)
            for (int c = 0; c < numpad[r].Length; c++)
                Add(numpad[r][c], numpadX[c], numpadY[r], smallW, rowH);
        Add("NumEnt", numpadX[3], row4, smallW, row5 + rowH - row4);
        Add("Num0", numpadX[1], row5, smallW, rowH);
        Add("Num.", numpadX[2], row5, smallW, rowH);

        (int Cell, string Label, string OemName)[] map =
        [
            (0, "Ctrl", "LEFT CONTROL"), (1, "Shift", "LEFT SHIFT"), (2, "Caps", "CAPS LOCK"), (3, "Tab", "TAB"), (4, "`", "`"), (5, "Esc", "ESCAPE"),
            (6, "Fn", "LEFT FN"), (10, "1", "1"), (11, "F1", "F1"),
            (12, "Win", "LEFT WINDOWS"), (13, "\\", "\\"), (15, "Q", "Q"), (16, "2", "2"), (17, "F2", "F2"),
            (18, "Alt", "LEFT ALT"), (19, "Z", "Z"), (20, "A", "A"), (21, "W", "W"), (22, "3", "3"), (23, "F3", "F3"),
            (24, "Space", "SPACE"), (25, "X", "X"), (26, "S", "S"), (27, "E", "E"), (28, "4", "4"), (29, "F4", "F4"),
            (31, "C", "C"), (32, "D", "D"), (33, "R", "R"), (34, "5", "5"), (35, "F5", "F5"),
            (37, "V", "V"), (38, "F", "F"), (39, "T", "T"), (40, "6", "6"), (41, "F6", "F6"),
            (43, "B", "B"), (44, "G", "G"), (45, "Y", "Y"), (46, "7", "7"), (47, "F7", "F7"),
            (49, "N", "N"), (50, "H", "H"), (51, "U", "U"), (52, "8", "8"), (53, "F8", "F8"),
            (55, "M", "M"), (56, "J", "J"), (57, "I", "I"), (58, "9", "9"), (59, "F9", "F9"),
            (60, "AltGr", "RIGHT ALT"), (61, ",", ","), (62, "K", "K"), (63, "O", "O"), (64, "0", "0"), (65, "F10", "F10"),
            (67, ".", "."), (68, "L", "L"), (69, "P", "P"), (70, "-", "-"), (71, "F11", "F11"),
            (72, "Menu", "OPTION"), (73, "/", "/"), (74, ";", ";"), (75, "[", "["), (76, "=", "="), (77, "F12", "F12"),
            (78, "RCtrl", "RIGHT CONTROL"), (80, "'", "'"), (81, "]", "]"), (82, "Bksp", "BACKSPACE"), (83, "PrtSc", "PRINTSCREEN"),
            (84, "Left", "LEFT ARROW"), (85, "RShift", "RIGHT SHIFT"), (86, "Enter", "ENTER"), (89, "Ins", "INSERT"),
            (90, "Up", "UP ARROW"), (95, "Del", "DELETE"),
            (96, "Down", "DOWN ARROW"), (99, "Num7", "NUMBER PAD 7"), (100, "Num1", "NUMBER PAD 1"), (101, "Num4", "NUMBER PAD 4"),
            (102, "Right", "RIGHT ARROW"), (103, "Next", "MUTE"), (104, "Prev", "VOLUME DOWN"), (105, "Play", "VOLUME UP"), (106, "Predator", "PREDATORSENSE"), (107, "Power", "POWER"),
            (108, "Num0", "NUMBER PAD 0"), (109, "Num2", "NUMBER PAD 2"), (110, "Num5", "NUMBER PAD 5"), (111, "Num8", "NUMBER PAD 8"), (112, "NumLk", "NUMLOCK"),
            (114, "Num.", "NUMBER PAD ."), (115, "Num3", "NUMBER PAD 3"), (116, "Num6", "NUMBER PAD 6"), (117, "Num9", "NUMBER PAD 9"), (118, "Num/", "NUMBER PAD /"),
            (120, "NumEnt", "NUMBER PAD ENTER"), (122, "Num+", "NUMBER PAD +"), (123, "Num-", "NUMBER PAD -"), (124, "Num*", "NUMBER PAD *")
        ];

        var list = new List<PhysicalKey>(map.Length);
        foreach (var (cell, label, oem) in map)
        {
            if (rects.TryGetValue(label, out var rect))
                list.Add(new PhysicalKey(cell, label, oem, rect));
        }
        return list;
    }

    private static Dictionary<string, PhysicalKey> BuildLabelLookup()
    {
        var dict = new Dictionary<string, PhysicalKey>(StringComparer.OrdinalIgnoreCase);
        foreach (var key in Keys)
        {
            dict[key.Label] = key;
            dict[key.OemName] = key;
        }
        return dict;
    }

    private static PhysicalKey?[] BuildCellLookup()
    {
        var arr = new PhysicalKey?[CellCount];
        foreach (var k in Keys)
            if (k.Cell is >= 0 and < CellCount)
                arr[k.Cell] = k;
        return arr;
    }

    private static int[] BuildZones(int zoneCount)
    {
        var zones = new int[CellCount];
        Array.Fill(zones, -1);
        foreach (var key in Keys)
        {
            if (zoneCount == 3)
            {
                double x = key.CenterX;
                zones[key.Cell] = x < 395 ? 0 : x < 790 ? 1 : 2;
            }
            else
            {
                bool isArrow = key.Label is "Up" or "Down" or "Left" or "Right";
                if (isArrow)
                {
                    zones[key.Cell] = 3;
                }
                else
                {
                    double x = key.CenterX;
                    zones[key.Cell] = x < 315 ? 0 : x < 630 ? 1 : x < 950 ? 2 : 3;
                }
            }
        }
        return zones;
    }
}

public enum LightingMusicReaction
{
    None = 0,
    Beat = 1,
    Speed = 2,
    Pulse = 3
}

public sealed record LightingAnimationFrameData
{
    public const double MaxHold = 60.0;
    public const double MaxFade = 30.0;

    public double Hold { get; init; } = 0.5;
    public double Fade { get; init; }
    public Dictionary<string, string> Keys { get; init; } = new(StringComparer.OrdinalIgnoreCase);

    public LightingRgb[] ToCells()
    {
        var cells = new LightingRgb[LightingCellGeometry.CellCount];
        if (Keys is null) return cells;
        foreach (var (label, hex) in Keys)
        {
            if (LightingCellGeometry.FindByLabel(label) is { } key && LightingRgb.TryParse(hex, out var rgb))
                cells[key.Cell] = rgb;
        }
        return cells;
    }

    public static LightingAnimationFrameData FromCells(ReadOnlySpan<LightingRgb> cells, double hold, double fade)
    {
        var keys = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var key in LightingCellGeometry.Keys)
        {
            if (key.Cell < cells.Length && cells[key.Cell] != LightingRgb.Black)
                keys[key.Label] = cells[key.Cell].ToBareHex();
        }
        return new LightingAnimationFrameData
        {
            Hold = Math.Clamp(double.IsFinite(hold) ? hold : 0.5, 0.0, MaxHold),
            Fade = Math.Clamp(double.IsFinite(fade) ? fade : 0.0, 0.0, MaxFade),
            Keys = keys
        };
    }
}

public sealed record LightingAnimationData
{
    public const int MaxFrames = 500;
    public string Name { get; init; } = "";
    public IReadOnlyList<LightingAnimationFrameData> Frames { get; init; } = [];

    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? Music { get; init; }

    public LightingMusicReaction GetMusicReaction() => Music?.Trim().ToLowerInvariant() switch
    {
        "beat" => LightingMusicReaction.Beat,
        "speed" => LightingMusicReaction.Speed,
        "pulse" => LightingMusicReaction.Pulse,
        _ => LightingMusicReaction.None
    };

    public static string? MusicReactionToText(LightingMusicReaction reaction) => reaction switch
    {
        LightingMusicReaction.Beat => "beat",
        LightingMusicReaction.Speed => "speed",
        LightingMusicReaction.Pulse => "pulse",
        _ => null
    };

    public LightingAnimationData Cleaned() => this with
    {
        Name = Name ?? string.Empty,
        Music = MusicReactionToText(GetMusicReaction()),
        Frames = (Frames ?? [])
            .OfType<LightingAnimationFrameData>()
            .Take(MaxFrames)
            .Select(f => LightingAnimationFrameData.FromCells(f.ToCells(), f.Hold, f.Fade))
            .ToList()
    };
}

public sealed record LightingProfileData
{
    public string Name { get; init; } = "";
    public string Effect { get; init; } = "static";
    public string Color { get; init; } = LightingRgb.PredatorTeal.ToBareHex();
    public string Color2 { get; init; } = LightingRgb.SecondaryPink.ToBareHex();
    public double Speed { get; init; } = 1.0;
    public bool AutoColor { get; init; }
    public string? Overlay { get; init; }
    public int Brightness { get; init; } = 100;
    public Dictionary<string, string> Keys { get; init; } = new(StringComparer.OrdinalIgnoreCase);
    public string? Animation { get; init; }
}

/// <summary>Metadata describing any lighting effect (hardware built-in, software, painted, animation, or mode).</summary>
public sealed record LightingEffectDescriptor(
    string Id,
    string DefaultName,
    string Category,
    string? LocalizationKey = null,
    bool UsesAudio = false,
    bool UsesKeys = false,
    bool WorksAsOverlay = false,
    bool UsesColor = true,
    bool UsesColor2 = true,
    bool IsHardwareEffect = false,
    string? HardwareTag = null,
    bool SupportsDirection = false,
    bool SupportsSpeed = true,
    bool SupportsZoneMode = true,
    bool SupportsPerKeyMode = true);

/// <summary>Live effect studio parameters pushed between UI controls and the lighting host.</summary>
public sealed class LightingStudioSettings
{
    public LightingRgb Color { get; set; } = LightingRgb.PredatorTeal;
    public LightingRgb Color2 { get; set; } = LightingRgb.SecondaryPink;
    public double Speed { get; set; } = 1.0;
    public bool AutoColor { get; set; }
    public int Brightness { get; set; } = 100;
    public string ActiveEffectId { get; set; } = "mode";
    public string? OverlayEffectId { get; set; }
    public bool DemoAudioEnabled { get; set; }
}

/// <summary>
/// Clean host abstraction decouples WPF Lighting controls from the transport/render backend
/// so the UI works standalone and adapts directly to PreySense.Lighting.UnifiedLightingEngine.
/// </summary>
public interface ILightingEditorHost
{
    event EventHandler? FavoritesChanged;
    event EventHandler? ProfilesChanged;
    event EventHandler? AnimationsChanged;

    LightingStudioSettings Settings { get; }
    IReadOnlyList<LightingEffectDescriptor> GetEffects(LightingKeyboardTopology topology);
    IReadOnlyList<LightingEffectDescriptor> GetOverlayEffects(LightingKeyboardTopology topology);

    void SelectEffect(string effectId);
    void SetOverlayEffect(string? overlayEffectId);
    void SetDemoAudio(bool enabled);
    void NotifyKeyPress(int cell);

    void SetPaintedCell(int cell, LightingRgb color);
    void FillPainted(LightingRgb color);
    void CopyLatestFrame(Span<LightingRgb> destination);
    void RenderEffectPreview(string effectId, double timeSeconds, double deltaSeconds,
        LightingStudioSettings settings, bool demoAudio, IReadOnlyList<int> keyPresses,
        Span<LightingRgb> destination, object? state = null);
    object? CreatePreviewState(string effectId);

    IReadOnlySet<string> GetFavorites();
    void SetFavorite(string effectId, bool favorite);

    IReadOnlyList<LightingRgb> LoadCustomSwatches();
    void SaveCustomSwatches(IEnumerable<LightingRgb> swatches);

    IReadOnlyList<string> ListProfiles();
    LightingProfileData? LoadProfile(string name);
    void SaveProfile(LightingProfileData profile);
    void DeleteProfile(string name);

    IReadOnlyList<string> ListAnimations();
    LightingAnimationData? LoadAnimation(string name);
    void SaveAnimation(LightingAnimationData animation);
    void DeleteAnimation(string name);
    bool AnimationExists(string name);
    string UniqueAnimationName(string stem);
    LightingAnimationData ImportAnimation(string filePath);
    void ExportAnimation(LightingAnimationData animation, string filePath);
    LightingAnimationData? CreateStarterAnimation(string starterKey, LightingRgb brushColor);
    void ActivateAnimation(LightingAnimationData? animation, int pinnedFrame = -1, bool fromStart = false);
    IReadOnlyList<string> StarterNames { get; }
}
