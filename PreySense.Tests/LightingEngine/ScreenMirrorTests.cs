// Copyright (C) 2026 PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Frontend.Controls.Lighting;
using PreySense.Lighting;
using PreySense.Lighting.Engine;
using PreySense.Lighting.Layout;
using LightingRgb = PreySense.Lighting.Rgb;

namespace PreySense.Tests.LightingEngine;

[TestClass]
public sealed class ScreenMirrorTests
{
    sealed class TestPattern(Func<int, int, int> color) : IScreenCapture
    {
        public bool TrySample(int[] pixels)
        {
            for (int i = 0; i < pixels.Length; i++)
                pixels[i] = color(i % ScreenGrid.Width, i / ScreenGrid.Width);
            return true;
        }

        public void Dispose() { }
    }

    [TestMethod]
    [DataRow(3)]
    [DataRow(4)]
    public void EachZoneMapsToOneVerticalStrip(int count)
    {
        int[] stripes = [0xff0000, 0x00ff00, 0x0000ff, 0xffffff];
        using var grid = new ScreenGrid();
        grid.Update(0, 10, () => new TestPattern((x, _) => stripes[x * count / ScreenGrid.Width]));
        var frame = new Frame();
        new ZoneScreenMirrorEffect().Render(frame,
            new EffectContext(0, 0, 0, new() { ZoneCount = count }, null, []) { Screen = grid });
        LightingRgb[] expected = [new(255, 0, 0), new(0, 255, 0), new(0, 0, 255), LightingRgb.White];
        CollectionAssert.AreEqual(expected[..count], ZoneLayout.Average(frame.Cells, count));
    }

    [TestMethod]
    public void PerKeyColorsFollowScreenCornersAndAverageWideKeys()
    {
        using var grid = new ScreenGrid();
        grid.Update(0, 15, () => new TestPattern((x, y) =>
            y < ScreenGrid.Height / 2 ? (x < ScreenGrid.Width / 2 ? 0xff0000 : 0x00ff00)
            : (x < ScreenGrid.Width / 3 ? 0x0000ff : 0xffffff)));
        var frame = new Frame();
        new ScreenMirrorEffect().Render(frame, new EffectContext(0, 0, 0, new(), null, []) { Screen = grid });
        LightingRgb Color(string key) => frame[KeyMap.Find(key)!.Cell];
        Assert.AreEqual(new LightingRgb(255, 0, 0), Color("Esc"));
        Assert.AreEqual(new LightingRgb(0, 255, 0), Color("Power"));
        Assert.AreEqual(new LightingRgb(0, 0, 255), Color("Ctrl"));
        Assert.AreEqual(LightingRgb.White, Color("NumEnt"));
        Assert.IsTrue(Color("Space").R is > 0 and < 255);
    }

    [TestMethod]
    [DataRow(LightingKeyboardTopology.ThreeZone)]
    [DataRow(LightingKeyboardTopology.FourZone)]
    [DataRow(LightingKeyboardTopology.PerKey)]
    public void GalleryOffersOnlyPatternsSupportedByTheLayout(LightingKeyboardTopology topology)
    {
        var host = new LocalLightingEditorHost(rootFolderOverride: Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N")));
        var catalog = host.GetEffects(topology);
        bool keys = topology == LightingKeyboardTopology.PerKey;
        var mirror = catalog.Single(e => e.Category == LightingCategoryIds.Screen);
        Assert.AreEqual(keys ? "screen-mirror" : "nitro-screen-mirror", mirror.Id);
        Assert.IsFalse(mirror.CanEditAsAnimation);
        Assert.IsFalse(mirror.SupportsSpeed);
        Assert.AreEqual(0, mirror.ColorCount);
        Assert.IsTrue(LightingCategoryIds.Order.Contains(mirror.Category));
        Assert.AreEqual(keys, catalog.Any(e => e.Id == "marquee"));
        Assert.AreEqual(keys, catalog.Any(e => e.Id == "hourglass"));
        Assert.AreEqual(!keys, catalog.Any(e => e.Id == "nitro-thundercloud"));
        Assert.AreEqual(topology != LightingKeyboardTopology.ThreeZone,
            catalog.Any(e => e.Id is "collision" or "nitro-collision"));
    }
}
