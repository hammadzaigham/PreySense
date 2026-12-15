# PR 01: Generalize `FourZoneLayout` and `ZoneEffect` to N-Zone `ZoneLayout` (3-Zone, 4-Zone, N-Zone)

- **Target upstream baseline:** `aaronparayil/RaptorSense@5fa59de`
- **Files touched:**
  - `src/RaptorSense.Core/Layout/LaptopLayouts.cs`
  - `src/RaptorSense.Core/Lighting/NitroEffects.cs`
  - `src/RaptorSense.Core/Lighting/MoreZoneEffects.cs`
  - `src/RaptorSense.Core/Lighting/StartupShow.cs`
  - `tests/RaptorSense.Tests/LaptopLayoutTests.cs`, `tests/RaptorSense.Tests/NitroEffectTests.cs`

## Motivation

`FourZoneLayout` and `ZoneEffect` currently hardcode `FourZoneProtocol.Zones` (`4`) and `ZoneStarts = [315, 630, 950]`:

1. 3-zone Acer keyboards (such as Predator Triton 300 SE `PT314-51s`) and 3-zone lightbars cannot reuse `ZoneEffect` or `StartupShow` without duplicating all 27 zone effects.
2. `SirenEffect` (`NitroEffects.cs:265-266`) hardcodes `zones[0] = zones[1] = ...; zones[2] = zones[3] = ...`, and `LevelMeterEffect` (`MoreZoneEffects.cs:161,184`) hardcodes a 4-element `MeterHues = [120, 80, 40, 0]`; both throw `IndexOutOfRangeException` for any other zone count.
3. `FourZoneLayout.Average(ReadOnlySpan<Rgb> cells)` (`LaptopLayouts.cs:90-107`) allocates `new Rgb[4]` on every frame in `ZoneStreamer` and `EffectThumbnail`.

## Proposed Design

1. Introduce `ZoneLayout` in `RaptorSense.Layout` supporting arbitrary `zoneCount >= 1` with cached per-cell zone maps for common counts (`3` and `4`), keeping `FourZoneLayout` as a backwards-compatible wrapper delegating to `ZoneLayout.FourZones` (`[315, 630, 950]`). For 3 zones (`ThreeZoneLayout`), partition across `[370, 740]` (left alpha, right alpha/punctuation, arrow+numpad cluster).
2. Add zero-allocation `Average(ReadOnlySpan<Rgb> cells, Span<Rgb> destination)` and `Spread(ReadOnlySpan<Rgb> zones, Span<Rgb> cells)` overloads.
3. Update `ZoneEffect` to accept a configurable `ZoneCount` (default `4` for backwards compatibility with existing callers) and pass `Span<Rgb> zones` to `RenderZones(Span<Rgb> zones, in EffectContext ctx)`.
4. Make `SirenEffect` and `LevelMeterEffect` index-independent across any `zones.Length >= 1`.

## Proposed Patch

```diff
--- a/src/RaptorSense.Core/Layout/LaptopLayouts.cs
+++ b/src/RaptorSense.Core/Layout/LaptopLayouts.cs
@@ -71,6 +71,59 @@
 /// Effects still render per key; a zone shows the average of its keys. The boundaries are where they look to be on
 /// the laptop: the main block in three equal parts, then the arrows and the numpad.
 /// </summary>
+public static class ZoneLayout
+{
+    public static readonly double[] ThreeZoneStarts = [370, 740];
+    public static readonly double[] FourZoneStarts = [315, 630, 950];
+
+    static readonly HashSet<string> ArrowKeys = new(["Up", "Down", "Left", "Right"], StringComparer.OrdinalIgnoreCase);
+    static readonly int[] ThreeZoneByCell = Build(3, ThreeZoneStarts);
+    static readonly int[] FourZoneByCell = Build(4, FourZoneStarts);
+
+    public static int ZoneOf(int cell, int zoneCount) =>
+        cell is >= 0 and < Frame.CellCount ? MapFor(zoneCount)[cell] : -1;
+
+    public static void Average(ReadOnlySpan<Rgb> cells, Span<Rgb> zones)
+    {
+        int count = zones.Length;
+        if (count <= 0) return;
+        Span<int> r = count <= 16 ? stackalloc int[count] : new int[count];
+        Span<int> g = count <= 16 ? stackalloc int[count] : new int[count];
+        Span<int> b = count <= 16 ? stackalloc int[count] : new int[count];
+        Span<int> n = count <= 16 ? stackalloc int[count] : new int[count];
+        int[] map = MapFor(count);
+        int len = Math.Min(cells.Length, Frame.CellCount);
+        for (int cell = 0; cell < len; cell++)
+        {
+            int zone = map[cell];
+            if ((uint)zone >= (uint)count) continue;
+            r[zone] += cells[cell].R; g[zone] += cells[cell].G; b[zone] += cells[cell].B; n[zone]++;
+        }
+        for (int z = 0; z < count; z++)
+            zones[z] = n[z] == 0 ? Rgb.Black : new Rgb((byte)(r[z] / n[z]), (byte)(g[z] / n[z]), (byte)(b[z] / n[z]));
+    }
+
+    public static void Spread(ReadOnlySpan<Rgb> zones, Span<Rgb> cells)
+    {
+        int[] map = MapFor(zones.Length);
+        int len = Math.Min(cells.Length, Frame.CellCount);
+        for (int cell = 0; cell < len; cell++)
+        {
+            int zone = map[cell];
+            cells[cell] = (uint)zone < (uint)zones.Length ? zones[zone] : Rgb.Black;
+        }
+    }
+
+    static int[] MapFor(int zoneCount) => zoneCount switch
+    {
+        3 => ThreeZoneByCell,
+        4 => FourZoneByCell,
+        _ => BuildUniform(Math.Max(1, zoneCount)),
+    };
+
+    static int[] Build(int zoneCount, double[] starts)
+    {
+        var zones = new int[Frame.CellCount];
+        Array.Fill(zones, -1);
+        foreach (var key in KeyMap.Keys)
+        {
+            if (PhysicalLayout.For(key.Label) is not { } rect) continue;
+            if (ArrowKeys.Contains(key.Label)) { zones[key.Cell] = zoneCount - 1; continue; }
+            int z = 0;
+            while (z < starts.Length && rect.CenterX >= starts[z]) z++;
+            zones[key.Cell] = z;
+        }
+        return zones;
+    }
+
+    static int[] BuildUniform(int zoneCount)
+    {
+        var zones = new int[Frame.CellCount];
+        Array.Fill(zones, -1);
+        foreach (var key in KeyMap.Keys)
+        {
+            if (PhysicalLayout.For(key.Label) is not { } rect) continue;
+            zones[key.Cell] = Math.Clamp((int)(rect.CenterX / PhysicalLayout.Width * zoneCount), 0, zoneCount - 1);
+        }
+        return zones;
+    }
+}
```

And in `SirenEffect` & `LevelMeterEffect`:

```csharp
// SirenEffect: works for 3, 4, or N zones without out-of-range indexing
int mid = zones.Length / 2;
for (int z = 0; z < zones.Length; z++)
{
    if (zones.Length % 2 == 1 && z == mid)
        zones[z] = Rgb.Lerp(Red.Scale(left), Blue.Scale(right), 0.5);
    else
        zones[z] = z < mid ? Red.Scale(left) : Blue.Scale(right);
}

// LevelMeterEffect: smooth green (120°) -> red (0°) gradient across any zone count
for (int z = 0; z < zones.Length; z++)
{
    double hue = zones.Length == 1 ? 120 : 120.0 * (1.0 - z / (double)(zones.Length - 1));
    zones[z] = Rgb.FromHsv(hue).Scale(0.06 + 0.94 * Math.Clamp(fill - z, 0, 1));
}
```
