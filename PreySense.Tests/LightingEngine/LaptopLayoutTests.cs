// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting;
using LightingRgb = PreySense.Lighting.Rgb;
using PreySense.Lighting.Layout;

namespace PreySense.Tests.LightingEngine;

[TestClass]
public sealed class LaptopLayoutTests
{
    [TestMethod]
    [DataRow("Nitro AN515-57", LaptopLayout.Nitro)]
    [DataRow("Predator PH16-71", LaptopLayout.Helios)]
    [DataRow("Predator PT314-51s", LaptopLayout.ThreeZones)]
    [DataRow("Nitro AN515-58", LaptopLayout.Helios)]
    [DataRow(null, LaptopLayout.Helios)]
    public void TheLayoutFollowsTheModel(string? model, LaptopLayout expected) =>
        Assert.AreEqual(expected, LaptopLayouts.For(model));

    [TestMethod]
    [DataRow("Predator PT314-51s", 3, LaptopLayout.ThreeZones)]
    [DataRow("Nitro AN515-57", 4, LaptopLayout.Nitro)]
    [DataRow("Predator PHN16-71", 4, LaptopLayout.FourZones)]
    public void TheLayoutFollowsZoneCount(string? model, int zoneCount, LaptopLayout expected) =>
        Assert.AreEqual(expected, LaptopLayouts.For(model, zoneCount));

    [TestMethod]
    public void TheShortNamesAreWhatTheAppShows()
    {
        Assert.AreEqual("Nitro", LaptopLayouts.ShortName(LaptopLayout.Nitro));
        Assert.AreEqual("Predator", LaptopLayouts.ShortName(LaptopLayout.ThreeZones, "Predator PT314-51s"));
        Assert.AreEqual("Helios", LaptopLayouts.ShortName(LaptopLayout.Helios));
    }

    [TestMethod]
    public void TheDescriptionSaysWhenTheLaptopIsNotTheOneDrawn()
    {
        StringAssert.Contains(LaptopLayouts.Describe(LaptopLayout.Nitro, "Nitro AN515-57"), "4 lighting zones");
        StringAssert.Contains(LaptopLayouts.Describe(LaptopLayout.ThreeZones, "Predator PT314-51s"), "3 lighting zones");
        StringAssert.Contains(LaptopLayouts.Describe(LaptopLayout.Helios, "Predator PH16-71"), "every key");
        StringAssert.Contains(LaptopLayouts.Describe(LaptopLayout.Helios, "Predator PH18-71"), "this laptop: Predator PH18-71");
    }

    [TestMethod]
    [DataRow("Esc", 0)]
    [DataRow("`", 0)]
    [DataRow("4", 0)]
    [DataRow("Q", 0)]
    [DataRow("Ctrl", 0)]
    [DataRow("R", 1)]
    [DataRow("5", 1)]
    [DataRow("G", 1)]
    [DataRow("Space", 1)]
    [DataRow("F10", 2)]
    [DataRow(",", 2)]
    [DataRow("AltGr", 2)]
    [DataRow("Menu", 2)]
    [DataRow("Bksp", 2)]
    [DataRow("Enter", 2)]
    [DataRow("RShift", 2)]
    [DataRow("Del", 2)]
    [DataRow("Up", 2)]
    [DataRow("Left", 2)]
    [DataRow("Down", 2)]
    [DataRow("Right", 3)]
    [DataRow("Num5", 3)]
    [DataRow("NumEnt", 3)]
    [DataRow("Predator", 3)]
    public void KeysFallInTheirFourZoneBucket(string label, int zone) =>
        Assert.AreEqual(zone, FourZoneLayout.ZoneOf(KeyMap.Find(label)!));

    [TestMethod]
    [DataRow("Esc", 0)]
    [DataRow("W", 0)]
    [DataRow("Space", 1)]
    [DataRow("J", 1)]
    [DataRow("Enter", 2)]
    [DataRow("Num5", 2)]
    public void KeysFallInTheirThreeZoneBucket(string label, int zone) =>
        Assert.AreEqual(zone, ThreeZoneLayout.ZoneOf(KeyMap.Find(label)!));

    [TestMethod]
    [DataRow(1)]
    [DataRow(2)]
    [DataRow(3)]
    [DataRow(4)]
    [DataRow(6)]
    [DataRow(8)]
    public void EveryKeyIsInAZoneAndEveryZoneHasKeys(int zoneCount)
    {
        var zones = KeyMap.Keys
            .Where(k => PhysicalLayout.For(k.Label) is not null)
            .Select(k => ZoneLayout.ZoneOf(k, zoneCount))
            .ToList();

        Assert.IsTrue(zones.All(z => z >= 0 && z < zoneCount));
        for (int zone = 0; zone < zoneCount; zone++)
            Assert.IsGreaterThanOrEqualTo(4, zones.Count(z => z == zone), $"zone {zone}/{zoneCount} has too few keys");
    }

    [TestMethod]
    public void CellsWithoutAKeyAreInNoZone()
    {
        Assert.AreEqual(-1, FourZoneLayout.ZoneOf(7));
        Assert.AreEqual(-1, ThreeZoneLayout.ZoneOf(7));
        Assert.AreEqual(-1, ZoneLayout.ZoneOf(7, 3));
    }

    [TestMethod]
    public void AZoneShowsTheAverageOfItsKeys()
    {
        var frame = new Frame();
        foreach (var key in KeyMap.Keys.Where(k => FourZoneLayout.ZoneOf(k) == 0)) frame[key.Cell] = new LightingRgb(200, 0, 0);
        foreach (var key in KeyMap.Keys.Where(k => FourZoneLayout.ZoneOf(k) == 2)) frame[key.Cell] = key.Label == "Bksp" ? LightingRgb.White : LightingRgb.Black;
        frame[7] = LightingRgb.White;   // no key here: ignored

        var zones = FourZoneLayout.Average(frame.Cells);
        Assert.AreEqual(new LightingRgb(200, 0, 0), zones[0]);
        Assert.AreEqual(LightingRgb.Black, zones[1]);
        Assert.IsInRange(1, 63, zones[2].R);
        Assert.AreEqual(LightingRgb.Black, zones[3]);
    }

    [TestMethod]
    [DataRow(3)]
    [DataRow(4)]
    [DataRow(6)]
    public void SpreadPaintsEachKeyWithItsZoneAndAveragesBack(int zoneCount)
    {
        var zones = Enumerable.Range(0, zoneCount)
            .Select(i => LightingRgb.FromHsv(i * (360.0 / zoneCount)))
            .ToArray();
        var cells = new LightingRgb[Frame.CellCount];
        ZoneLayout.Spread(zones, cells, zoneCount);

        Assert.AreEqual(LightingRgb.Black, cells[7]);
        var averaged = ZoneLayout.Average(cells, zoneCount);
        CollectionAssert.AreEqual(zones, averaged);

        Span<LightingRgb> spanBuffer = stackalloc LightingRgb[zoneCount];
        ZoneLayout.Average(cells, zoneCount, spanBuffer);
        for (int i = 0; i < zoneCount; i++)
            Assert.AreEqual(zones[i], spanBuffer[i]);
    }

    [TestMethod]
    public void TheNitroKeyReplacesThePredatorKey() => Assert.AreEqual("Nitro", LaptopLayouts.NitroCaps["Predator"]);

    [TestMethod]
    public void OemKeyBridgeMapsAcerAndSunrexKeyNamesToFrameCells()
    {
        // Sunrex PH16-73 maps logical W to OEM index 15 (whereas KeyMap cell 15 is Q, W is cell 21).
        var sunrexKeys = new (int Index, string Name)[]
        {
            (0, "Left Control"),
            (5, "Escape"),
            (13, "Z"),
            (15, "W"),
            (100, "PredatorSense"),
            (101, "Media Previous"),
            (107, "Media Play/Pause"),
        };

        int[] map = OemKeyBridge.BuildOemIndexToFrameCellMap(sunrexKeys);
        Assert.AreEqual(KeyMap.Find("Ctrl")!.Cell, map[0]);
        Assert.AreEqual(KeyMap.Find("Esc")!.Cell, map[5]);
        Assert.AreEqual(KeyMap.Find("Z")!.Cell, map[13]);
        Assert.AreEqual(KeyMap.Find("W")!.Cell, map[15]);
        Assert.AreEqual(KeyMap.Find("Predator")!.Cell, map[100]);
        Assert.AreEqual(KeyMap.Find("Prev")!.Cell, map[101]);
        Assert.AreEqual(KeyMap.Find("Play")!.Cell, map[107]);

        var frame = new Frame();
        frame[KeyMap.Find("W")!.Cell] = new LightingRgb(10, 200, 30);
        frame[KeyMap.Find("Z")!.Cell] = new LightingRgb(220, 40, 50);

        Span<LightingRgb> oemBuffer = new LightingRgb[128];
        OemKeyBridge.MapFrameToOemBuffer(frame.Cells, map, oemBuffer);
        Assert.AreEqual(new LightingRgb(10, 200, 30), oemBuffer[15]);
        Assert.AreEqual(new LightingRgb(220, 40, 50), oemBuffer[13]);

        Span<LightingRgb> roundTrip = new LightingRgb[Frame.CellCount];
        OemKeyBridge.MapOemColorsToFrame(oemBuffer.ToArray(), map, roundTrip);
        Assert.AreEqual(new LightingRgb(10, 200, 30), roundTrip[KeyMap.Find("W")!.Cell]);
        Assert.AreEqual(new LightingRgb(220, 40, 50), roundTrip[KeyMap.Find("Z")!.Cell]);
    }
}
