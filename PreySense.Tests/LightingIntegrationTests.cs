// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Core.Configuration;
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

            // Reserved Windows device name hardening check on AnimationStore.
            var starter = host.CreateStarterAnimation("Pulse", UiLightingRgb.PredatorTeal)!;
            host.SaveAnimation(starter with { Name = "CON" });
            var loaded = host.LoadAnimation("CON");
            Assert.IsNotNull(loaded);
            Assert.AreEqual("CON", loaded.Name);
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
}
