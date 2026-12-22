// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Frontend.Controls.Lighting;
using PreySense.Frontend.ViewModels;
using PreySense.Helpers;
using PreySense.Lighting;
using PreySense.Lighting.Engine;
using PreySense.Lighting.Layout;
using PreySense.Rgb;
using LightingRgb = PreySense.Lighting.Rgb;
using UiLightingRgb = PreySense.Frontend.Controls.Lighting.LightingRgb;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class LightingIntegrationTests
{
    [TestMethod]
    [DataRow(OemUsbKeyboardFamily.Acer, 0x0117, 3, 5, 6, 8, 10, 39)]
    [DataRow(OemUsbKeyboardFamily.Darfon, 0xBA51, 4, 3, 88, 5, 89, 91)]
    [DataRow(OemUsbKeyboardFamily.Sunrex, 0x666A, 3, 5, 6, 8, 10, 39)]
    [DataRow(OemUsbKeyboardFamily.Sunrex, 0x667B, 3, 5, 6, 8, 10, 39)]
    public void PerKeyGallery_UsesDeviceLogicalModesAndOnlySupportedEffects(OemUsbKeyboardFamily family,
        int pid, int wave, int snake, int ripple, int neon, int rain, int fireball)
    {
        var modes = OemUsbLightingProtocol.GetEditorModes(family, (ushort)pid)
            .Select(m => new LightingModeInfo(m.Id, m.Name, m.SupportsSpeed, m.SupportsColor)).ToList();
        modes.Add(new(-1, "Static / individual keys"));
        var keys = Enumerable.Range('A', 26).Select((n, i) => new LightingLedInfo(i, ((char)n).ToString())).ToArray();
        var host = new LocalLightingEditorHost(Path.GetTempPath());
        host.SetPerKeyKeyboard(new("usb:test", "Keyboard", "Keyboard", keys, modes, ""));
        var effects = host.GetEffects(LightingKeyboardTopology.PerKey).ToDictionary(e => e.Id);
        Assert.AreEqual($"HW:{wave}", effects["kb-wave"].HardwareTag);
        Assert.AreEqual($"HW:{snake}", effects["kb-snake"].HardwareTag);
        Assert.AreEqual($"HW:{ripple}", effects["kb-ripple"].HardwareTag);
        Assert.AreEqual($"HW:{neon}", effects["kb-neon"].HardwareTag);
        Assert.AreEqual(pid == 0x667B ? "Rainbow Cycle" : "Neon", effects["kb-neon"].DefaultName);
        Assert.AreEqual($"HW:{rain}", effects["kb-raindrop"].HardwareTag);
        Assert.AreEqual($"HW:{fireball}", effects["kb-fireball"].HardwareTag);
        Assert.AreEqual("HW:41", effects["kb-heartbeat"].HardwareTag);
        Assert.IsTrue(effects.ContainsKey("static"));
        Assert.IsFalse(effects.ContainsKey("kb-static"));
        Assert.AreEqual(family != OemUsbKeyboardFamily.Sunrex, effects.ContainsKey("kb-spot"));
        Assert.AreEqual(family != OemUsbKeyboardFamily.Sunrex, effects.ContainsKey("kb-star"));
        Assert.AreEqual(family == OemUsbKeyboardFamily.Sunrex ? "HW:42" : null, effects["dazzling"].HardwareTag);
        Assert.AreEqual(family == OemUsbKeyboardFamily.Sunrex ? "HW:43" : null, effects["blue-matrix"].HardwareTag);
        Assert.AreEqual("HW:4", host.GetEffects(LightingKeyboardTopology.ThreeZone).Single(e => e.Id == "kb-ripple").HardwareTag);
    }

    [TestMethod]
    public void PerKeySoftwareEffects_UseIndependentColorsAndSparseBluePulses()
    {
        var frame = new Frame();
        var settings = new EffectSettings();
        var context = new EffectContext(0.5, 0.5, 0.016, settings, null, []);
        new DazzlingEffect().Render(frame, context);
        Assert.IsTrue(KeyGeometry.Cells.All(c => frame[c] != LightingRgb.Black));
        Assert.IsGreaterThan(30, KeyGeometry.Cells.Select(c => frame[c]).Distinct().Count());
        frame.Fill(LightingRgb.Black);
        new BlueMatrixEffect().Render(frame, context);
        var lit = KeyGeometry.Cells.Where(c => frame[c] != LightingRgb.Black).ToArray();
        Assert.IsInRange(4, 5, lit.Length);
        Assert.IsTrue(lit.All(c => frame[c].B > frame[c].G && frame[c].R == 0));
    }

    [TestMethod]
    public void PreySenseKeyPressSource_ReusesActiveKeyboardHookWithoutRepeatsOrAltGrFakeCtrl()
    {
        KeyboardActivity.RegisterScanHook();
        try
        {
            var received = new List<int>();
            using var source = new PreySenseKeyPressSource();
            source.CellPressed += received.Add;

            // AltGr fake Ctrl (0x21D) must be ignored.
            KeyboardActivity.NotePhysicalScanKey(0x21Du, extended: false, isKeyDown: true);
            Assert.IsEmpty(received);

            // 'W' (scan code 0x11): press fires once; auto-repeat suppressed until release.
            KeyboardActivity.NotePhysicalScanKey(0x11u, extended: false, isKeyDown: true);
            KeyboardActivity.NotePhysicalScanKey(0x11u, extended: false, isKeyDown: true);
            Assert.HasCount(1, received);
            Assert.AreEqual(KeyMap.Find("W")!.Cell, received[0]);

            KeyboardActivity.NotePhysicalScanKey(0x11u, extended: false, isKeyDown: false);
            KeyboardActivity.NotePhysicalScanKey(0x11u, extended: false, isKeyDown: true);
            Assert.HasCount(2, received);
            KeyboardActivity.NotePhysicalScanKey(0x11u, extended: false, isKeyDown: false);
        }
        finally
        {
            KeyboardActivity.UnregisterScanHook();
        }
    }

    [TestMethod]
    public void AcerEcThreeZoneSink_ProjectsThreeZoneFramesAndHardwareModes()
    {
        var invoked = new List<(string Method, object Value)>();
        var caps = new AcerEcLightingCapabilities(1, 0, Keyboard: true, Lightbars: false, KeyboardZoneCount: 3);
        using var ec = new AcerEcLightingDevice(caps, sideSelector: 0, count: 3, (m, v) => invoked.Add((m, v)));
        var sink = new AcerEcTransportSink(ec);

        Assert.AreEqual(LightingSinkKind.ZoneKeyboard, sink.Kind);
        Assert.AreEqual(3, sink.LedCount);
        Assert.AreEqual(10, sink.MaxTargetFps);

        var frame = new Frame();
        foreach (var k in KeyMap.Keys)
        {
            int z = ZoneLayout.ZoneOf(k.Cell, 3);
            frame[k.Cell] = z switch
            {
                0 => new LightingRgb(255, 0, 0),
                1 => new LightingRgb(0, 255, 0),
                _ => new LightingRgb(0, 0, 255),
            };
        }

        Assert.IsTrue(sink.ApplyFrame(frame.Cells, 80));
        Assert.IsTrue(invoked.Any(x => x.Method == "SetGamingRgbKb"));

        invoked.Clear();
        Assert.IsTrue(sink.ApplyHardwareEffect((int)BuiltInEffect.Wave, new LightingRgb(10, 20, 30), 50, 75, 1, false));
        Assert.IsTrue(invoked.Any(x => x.Method == "SetGamingKBBacklight"));
    }

    [TestMethod]
    public void LocalLightingEditorHost_UsesPreySenseLightingCatalogPreviewAndStores()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "ps-lighting-int-" + Guid.NewGuid().ToString("N"));
        try
        {
            using var engine = new UnifiedLightingEngine { DispatchSynchronously = true };
            var host = new LocalLightingEditorHost(engine, tempRoot);

            var perKeyEffects = host.GetEffects(LightingKeyboardTopology.PerKey);
            var threeZoneEffects = host.GetEffects(LightingKeyboardTopology.ThreeZone);

            Assert.IsGreaterThan(100, perKeyEffects.Count, "Per-key catalog must expose all RaptorSense effects");
            Assert.IsTrue(threeZoneEffects.Any(e => e.Id == "nitro-drift"), "Zone catalog must expose real RaptorSense zone IDs");

            // Preview renders real RaptorSense effect output including demo audio and Zoom/Disco hardware previews.
            var cells = new UiLightingRgb[LightingCellGeometry.CellCount];
            var state = host.CreatePreviewState("spectrum");
            host.RenderEffectPreview("spectrum", 0.5, 0.016, host.Settings, demoAudio: true, Array.Empty<int>(), cells, state);
            Assert.IsTrue(cells.Any(c => c != UiLightingRgb.Black), "Music spectrum with DemoAudio must light cells");

            var zoomState = host.CreatePreviewState("kb-zoom");
            host.RenderEffectPreview("kb-zoom", 0.5, 0.016, host.Settings, demoAudio: false, Array.Empty<int>(), cells, zoomState);
            Assert.IsTrue(cells.Any(c => c != UiLightingRgb.Black), "Hardware Zoom preview must illuminate center zones.");

            var discoState = host.CreatePreviewState("kb-disco");
            host.RenderEffectPreview("kb-disco", 0.4, 0.016, host.Settings, demoAudio: false, Array.Empty<int>(), cells, discoState);
            Assert.IsTrue(cells.Any(c => c != UiLightingRgb.Black), "Hardware Disco preview must light zones.");

            // Reserved Windows device name hardening and single lighting.json persistence check.
            var starter = host.CreateStarterAnimation("Pulse", UiLightingRgb.PredatorTeal)!;
            host.SaveAnimation(starter with { Name = "CON" });
            host.SetFavorite("rainbow", true);
            host.SaveCustomSwatches(new[] { UiLightingRgb.PredatorTeal, new UiLightingRgb(255, 10, 20) });

            Assert.IsTrue(File.Exists(Path.Combine(tempRoot, "lighting.json")), "Favorites, swatches, and animations must live in one lighting.json file.");
            Assert.IsFalse(Directory.Exists(Path.Combine(tempRoot, "animations")), "No animations subfolder should be created.");
            Assert.IsFalse(File.Exists(Path.Combine(tempRoot, "favorites.json")), "No separate favorites.json should be created.");

            var reloadedHost = new LocalLightingEditorHost(tempRoot);
            var loaded = reloadedHost.LoadAnimation("CON");
            Assert.IsNotNull(loaded);
            Assert.AreEqual("CON", loaded.Name);
            Assert.Contains("rainbow", reloadedHost.GetFavorites());
            Assert.HasCount(2, reloadedHost.LoadCustomSwatches());
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    }

    [TestMethod]
    public void LegacyDynEffectTagAndRaptorSenseTagMapToRealEffects()
    {
        Assert.AreEqual("rainbow", LightingEditorViewModel.LegacyDynToEffectId("RainbowCycle", isZone: false));
        Assert.AreEqual("nitro-drift", LightingEditorViewModel.LegacyDynToEffectId("RainbowCycle", isZone: true));
        Assert.AreEqual("fire", LightingEditorViewModel.LegacyDynToEffectId("FireEmber", isZone: false));
        Assert.AreEqual("nitro-embers", LightingEditorViewModel.LegacyDynToEffectId("FireEmber", isZone: true));

        Assert.IsTrue(MainViewModel.IsSoftwareEffectTag("DYN:RainbowCycle"));
        Assert.IsTrue(MainViewModel.IsSoftwareEffectTag("RS:rainbow"));
        Assert.IsFalse(MainViewModel.IsSoftwareEffectTag("HW:0"));
        Assert.IsFalse(MainViewModel.IsSoftwareEffectTag("MODE"));
    }

    [TestMethod]
    public void ScanCodesAndKeyPressSource_CoverIsoMediaRShiftAndPredatorKeys()
    {
        Assert.AreEqual(KeyMap.Find("Z")!.Cell, ScanCodes.CellFor(0x56, extended: false));
        Assert.AreEqual(KeyMap.Find("RShift")!.Cell, ScanCodes.CellFor(0x36, extended: true));
        Assert.AreEqual(KeyMap.Find("Next")!.Cell, ScanCodes.CellFor(0x20, extended: true));
        Assert.AreEqual(KeyMap.Find("Prev")!.Cell, ScanCodes.CellFor(0x2E, extended: true));
        Assert.AreEqual(KeyMap.Find("Play")!.Cell, ScanCodes.CellFor(0x30, extended: true));
        Assert.AreEqual(KeyMap.Find("Predator")!.Cell, ScanCodes.CellFor(0x75, extended: true));

        // Virtual-key fallback for HID/consumer keys that report scanCode=0.
        Assert.AreEqual(KeyMap.Find("Next")!.Cell, ScanCodes.CellFor(0, extended: false, vkCode: 0xAD));
        Assert.AreEqual(KeyMap.Find("Prev")!.Cell, ScanCodes.CellFor(0, extended: false, vkCode: 0xAE));
        Assert.AreEqual(KeyMap.Find("Play")!.Cell, ScanCodes.CellFor(0, extended: false, vkCode: 0xAF));
        Assert.AreEqual(KeyMap.Find("Z")!.Cell, ScanCodes.CellFor(0, extended: false, vkCode: 0xE2));

        var received = new List<int>();
        KeyboardActivity.RegisterScanHook();
        using var source = new PreySenseKeyPressSource();
        source.CellPressed += cell => received.Add(cell);
        try
        {
            KeyboardActivity.NotePhysicalScanKey(0x56u, extended: false, isKeyDown: true, vkCode: 0xE2u);
            KeyboardActivity.NotePhysicalScanKey(0x36u, extended: true, isKeyDown: true, vkCode: 0xA1u);
            KeyboardActivity.NotePhysicalScanKey(0x00u, extended: true, isKeyDown: true, vkCode: 0xAFu);
            KeyboardActivity.NotePhysicalScanKey(0x00u, extended: true, isKeyDown: true, vkCode: 0xAFu); // repeat suppressed
            KeyboardActivity.NotePhysicalScanKey(HotkeyCodeTable.PredatorScanCode, extended: true, isKeyDown: true);

            CollectionAssert.AreEqual(
                new[]
                {
                    KeyMap.Find("Z")!.Cell,
                    KeyMap.Find("RShift")!.Cell,
                    KeyMap.Find("Play")!.Cell,
                    KeyMap.Find("Predator")!.Cell,
                },
                received);
        }
        finally
        {
            KeyboardActivity.NotePhysicalScanKey(0x56u, extended: false, isKeyDown: false, vkCode: 0xE2u);
            KeyboardActivity.NotePhysicalScanKey(0x36u, extended: true, isKeyDown: false, vkCode: 0xA1u);
            KeyboardActivity.NotePhysicalScanKey(0x00u, extended: true, isKeyDown: false, vkCode: 0xAFu);
            KeyboardActivity.NotePhysicalScanKey(HotkeyCodeTable.PredatorScanCode, extended: true, isKeyDown: false);
            KeyboardActivity.UnregisterScanHook();
        }
    }
}
