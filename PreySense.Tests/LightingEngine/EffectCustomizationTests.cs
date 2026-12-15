using System;
using System.IO;
using System.Linq;
using PreySense.Frontend.Controls.Lighting;
using PreySense.Lighting;

namespace PreySense.Tests.LightingEngine;

[TestClass]
public sealed class EffectCustomizationTests
{
    [TestMethod]
    public void FourStopPaletteAndRainbowUseAllSupportedInputs()
    {
        var settings = new EffectSettings
        {
            Color = new(255, 0, 0), Color2 = new(0, 255, 0),
            Color3 = new(0, 0, 255), Color4 = new(255, 255, 0)
        };
        var context = new EffectContext(0, 0, 0.016, settings, null, []);
        Assert.AreEqual(settings.Color, context.Blend(0, 0.2));
        Assert.AreEqual(settings.Color2, context.Blend(1.0 / 3, 0.2));
        Assert.AreEqual(settings.Color3, context.Blend(2.0 / 3, 0.2));
        Assert.AreEqual(settings.Color4, context.Blend(1, 0.2));
        settings.AutoColor = true;
        var rainbow = context.Blend(0.42, 0.2);
        settings.Color3 = new(99, 55, 12);
        settings.Color4 = new(12, 55, 99);
        Assert.AreEqual(rainbow, context.Blend(0.42, 0.2));
    }

    [TestMethod]
    [DataRow(LightingKeyboardTopology.PerKey, "pat-dissolve")]
    [DataRow(LightingKeyboardTopology.ThreeZone, "nitro-chase")]
    [DataRow(LightingKeyboardTopology.FourZone, "nitro-sweep")]
    public void CaptureUsesAllColorsAndLeavesLiveStateUntouched(LightingKeyboardTopology topology, string id)
    {
        var host = new LocalLightingEditorHost(rootFolderOverride: Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N")));
        Assert.AreEqual(4, host.GetEffects(topology).Single(e => e.Id == id).ColorCount);
        host.SelectEffect("mode");
        var settings = new LightingStudioSettings
        {
            Color = new(255, 0, 0), Color2 = new(0, 255, 0),
            Color3 = new(0, 0, 255), Color4 = new(255, 255, 0), Speed = 1.6
        };
        var four = host.CreateEffectAnimation(id, topology, settings, 5.0)!;
        Assert.IsNotNull(four);
        Assert.IsGreaterThan(1, four.Frames.Count);
        Assert.IsLessThanOrEqualTo(50, four.Frames.Count);
        Assert.AreEqual(5.0, four.Frames.Sum(frame => frame.Hold + frame.Fade) / settings.Speed, 0.001);
        Assert.IsTrue(four.Frames.Any(f => f.ToCells().Any(c => c.B > 0)),
            "The third palette stop must contribute blue to the captured frames.");
        Assert.AreEqual("mode", host.Settings.ActiveEffectId);
        if (topology != LightingKeyboardTopology.PerKey)
        {
            int zones = topology == LightingKeyboardTopology.ThreeZone ? 3 : 4;
            foreach (var frame in four.Frames)
            {
                var cells = frame.ToCells();
                foreach (var group in LightingCellGeometry.Keys.GroupBy(key => LightingCellGeometry.ZoneOf(key.Cell, zones)))
                    Assert.AreEqual(1, group.Select(key => cells[key.Cell]).Distinct().Count());
            }
        }
    }

    [TestMethod]
    [DataRow(LightingKeyboardTopology.PerKey, "rainbow", 0)]
    [DataRow(LightingKeyboardTopology.PerKey, "static", 1)]
    [DataRow(LightingKeyboardTopology.PerKey, "reactive", 2)]
    [DataRow(LightingKeyboardTopology.PerKey, "pat-dissolve", 4)]
    [DataRow(LightingKeyboardTopology.FourZone, "nitro-forest", 0)]
    [DataRow(LightingKeyboardTopology.FourZone, "nitro-scanner", 1)]
    [DataRow(LightingKeyboardTopology.ThreeZone, "nitro-comet", 2)]
    [DataRow(LightingKeyboardTopology.FourZone, "nitro-chase", 4)]
    public void CatalogReportsActualManualColorCount(LightingKeyboardTopology topology, string id, int expected)
    {
        var host = new LocalLightingEditorHost(rootFolderOverride: Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N")));
        Assert.AreEqual(expected, host.GetEffects(topology).Single(e => e.Id == id).ColorCount);
    }

    [TestMethod]
    public void CaptureRejectsLiveInputsAndNativeEffectsAndCollapsesStaticSamples()
    {
        var host = new LocalLightingEditorHost(rootFolderOverride: Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N")));
        var settings = new LightingStudioSettings();
        foreach (string id in new[] { "mode", "animation", "static", "ripple", "spectrum", "kb-wave", "not-an-effect" })
            Assert.IsNull(host.CreateEffectAnimation(id, LightingKeyboardTopology.PerKey, settings, 5));
        var gradient = host.CreateEffectAnimation("gradient", LightingKeyboardTopology.PerKey, settings, 5)!;
        Assert.IsNotNull(gradient);
        Assert.HasCount(1, gradient.Frames);
        Assert.AreEqual(5.0, gradient.Frames[0].Hold + gradient.Frames[0].Fade, 0.001);
    }

    [TestMethod]
    public void DeterministicCatalogCapabilitiesMatchRenderers()
    {
        var host = new LocalLightingEditorHost(rootFolderOverride: Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N")));
        var nonDeterministic = new HashSet<string>(StringComparer.Ordinal)
        {
            "ripples", "raindrop", "matrix", "snow", "stars", "lightning",
            "reactive", "ripple",
            "nat-rainstorm", "nat-leaves", "nat-bubbles", "nat-volcano",
            "spc-warp", "spc-shooting-stars",
            "ret-life", "ret-blocks", "ret-bounce", "ret-rally", "ret-snake-hunt", "ret-sort",
            "sci-glitch", "sci-terminal",
            "cel-fireworks", "cel-colour-festival", "cel-hearts",
            "mus-beat-rings", "mus-treble-sparkle", "mus-disco", "mus-bass-wave",
            "typing-lightning", "typing-fireball", "typing-comet", "typing-burst", "typing-splash",
            "typing-cross", "typing-heatmap", "typing-confetti", "typing-sparkle",
            "typ-rainbow", "typ-trail", "typ-column", "typ-row-sweep", "typ-fireworks", "typ-frost",
            "typ-paint", "typ-bloom", "typ-arc", "typ-gravity", "typ-chain",
            "nitro-party", "nitro-type-flash", "nitro-type-ripple", "nitro-type-heat",
            "hnd-clock"
        };

        var failures = new List<string>();
        foreach (var topology in new[] { LightingKeyboardTopology.PerKey, LightingKeyboardTopology.FourZone })
        {
            foreach (var fx in host.GetEffects(topology))
            {
                if (fx.IsHardwareEffect || fx.Id is "static" or "custom" or "animation" || nonDeterministic.Contains(fx.Id))
                    continue;

                byte[] Render(LightingStudioSettings s, double speed = 1.0)
                {
                    var state = host.CreatePreviewState(fx.Id);
                    var buf = new LightingRgb[LightingCellGeometry.CellCount];
                    var bytes = new List<byte>();
                    var clone = new LightingStudioSettings
                    {
                        Color = s.Color, Color2 = s.Color2, Color3 = s.Color3, Color4 = s.Color4,
                        AutoColor = s.AutoColor, Speed = speed
                    };
                    double step = 0.05;
                    int frames = fx.Id switch
                    {
                        "nitro-fill" => 440,
                        "nitro-beat" => 240,
                        _ => 160
                    };
                    for (int i = 0; i < frames; i++)
                    {
                        double t = i * step;
                        int[] presses = fx.UsesKeys ? [LightingCellGeometry.Keys[20].Cell] : [];
                        host.RenderEffectPreview(fx.Id, t, step, clone, demoAudio: fx.UsesAudio, presses, buf, state);
                        foreach (var c in buf) { bytes.Add(c.R); bytes.Add(c.G); bytes.Add(c.B); }
                    }
                    return bytes.ToArray();
                }

                var baseSettings = new LightingStudioSettings
                {
                    Color = new(240, 20, 20),
                    Color2 = new(20, 240, 20),
                    Color3 = new(20, 20, 240),
                    Color4 = new(240, 240, 20),
                    AutoColor = false,
                    Speed = 1.0
                };
                var baseline = Render(baseSettings);

                static bool Differs(byte[] a, byte[] b) => !a.AsSpan().SequenceEqual(b);

                var c1 = Render(new LightingStudioSettings { Color = new(10, 200, 190), Color2 = baseSettings.Color2, Color3 = baseSettings.Color3, Color4 = baseSettings.Color4 });
                var c2 = Render(new LightingStudioSettings { Color = baseSettings.Color, Color2 = new(190, 10, 200), Color3 = baseSettings.Color3, Color4 = baseSettings.Color4 });
                var c3 = Render(new LightingStudioSettings { Color = baseSettings.Color, Color2 = baseSettings.Color2, Color3 = new(200, 190, 10), Color4 = baseSettings.Color4 });
                var c4 = Render(new LightingStudioSettings { Color = baseSettings.Color, Color2 = baseSettings.Color2, Color3 = baseSettings.Color3, Color4 = new(10, 120, 220) });
                var auto = Render(new LightingStudioSettings { Color = baseSettings.Color, Color2 = baseSettings.Color2, Color3 = baseSettings.Color3, Color4 = baseSettings.Color4, AutoColor = true });
                var fast = Render(baseSettings, speed: 3.0);

                bool expectC1 = fx.UsesColor;
                bool expectC2 = fx.UsesColor2;
                bool expectC34 = fx.ColorCount >= 4;

                if (Differs(baseline, c1) != expectC1) failures.Add($"{topology}/{fx.Id}: UsesColor={expectC1} actual={Differs(baseline, c1)}");
                if (Differs(baseline, c2) != expectC2) failures.Add($"{topology}/{fx.Id}: UsesColor2={expectC2} actual={Differs(baseline, c2)}");
                if (Differs(baseline, c3) != expectC34) failures.Add($"{topology}/{fx.Id}: Color3 expected={expectC34} actual={Differs(baseline, c3)}");
                if (Differs(baseline, c4) != expectC34) failures.Add($"{topology}/{fx.Id}: Color4 expected={expectC34} actual={Differs(baseline, c4)}");
                if (Differs(baseline, auto) != fx.SupportsAutoColor) failures.Add($"{topology}/{fx.Id}: SupportsAutoColor={fx.SupportsAutoColor} actual={Differs(baseline, auto)}");
                if (!fx.UsesAudio && !fx.UsesKeys && Differs(baseline, fast) != fx.SupportsSpeed) failures.Add($"{topology}/{fx.Id}: SupportsSpeed={fx.SupportsSpeed} actual={Differs(baseline, fast)}");
            }
        }

        Assert.IsEmpty(failures, string.Join(Environment.NewLine, failures));
    }

    [TestMethod]
    public void BassWaveUsesAllFourPaletteStopsWithSustainedBass()
    {
        var seen = new HashSet<PreySense.Lighting.Rgb>();
        foreach (int slot in new[] { 0, 1, 2, 3 })
        {
            var effect = new BassWaveEffect();
            var settings = new EffectSettings
            {
                Color = slot == 0 ? new(255, 0, 0) : new(0, 0, 0),
                Color2 = slot == 1 ? new(0, 255, 0) : new(0, 0, 0),
                Color3 = slot == 2 ? new(0, 0, 255) : new(0, 0, 0),
                Color4 = slot == 3 ? new(255, 255, 0) : new(0, 0, 0),
            };
            var audio = new FixedBassAudio(slot == 0 ? 0.0f : slot == 1 ? 0.34f : slot == 2 ? 0.67f : 1.0f);
            var frame = new Frame();
            for (int i = 0; i < 30; i++)
            {
                frame.Fill(PreySense.Lighting.Rgb.Black);
                effect.Render(frame, new EffectContext(i * 0.05, i * 0.05, 0.05, settings, audio, []));
            }
            var lit = PreySense.Lighting.KeyGeometry.Cells.Select(c => frame[c]).First(c => c.R > 40 || c.G > 40 || c.B > 40);
            seen.Add(lit);
        }
        Assert.HasCount(4, seen);
    }

    [TestMethod]
    public void DemoAudioAdvancesAcrossPreviewRenders()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "ps-demo-audio-" + Guid.NewGuid().ToString("N"));
        try
        {
            using var engine = new PreySense.Lighting.Engine.UnifiedLightingEngine { DispatchSynchronously = true };
            var host = new LocalLightingEditorHost(engine, tempRoot);
            var settings = new LightingStudioSettings
            {
                Color = new(240, 20, 20),
                Color2 = new(20, 240, 20),
                Color3 = new(20, 20, 240),
                Color4 = new(240, 240, 20),
                AutoColor = false,
                Speed = 1.0
            };

            var cellsA = new LightingRgb[LightingCellGeometry.CellCount];
            var cellsB = new LightingRgb[LightingCellGeometry.CellCount];
            var state = host.CreatePreviewState("spectrum");
            host.RenderEffectPreview("spectrum", 0.25, 0.016, settings, demoAudio: true, Array.Empty<int>(), cellsA, state);
            host.RenderEffectPreview("spectrum", 2.15, 0.016, settings, demoAudio: true, Array.Empty<int>(), cellsB, state);

            Assert.IsFalse(cellsA.SequenceEqual(cellsB), "DemoAudio previews at distinct timestamps must advance.");
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    }

    [TestMethod]
    public void GeneratedEffectAnimation_InterpolatesLoopBoundaryAndRoundTripsWithoutMutatingSourceEffect()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "ps-anim-roundtrip-" + Guid.NewGuid().ToString("N"));
        try
        {
            using var engine = new PreySense.Lighting.Engine.UnifiedLightingEngine { DispatchSynchronously = true };
            var host = new LocalLightingEditorHost(engine, tempRoot);
            var settings = new LightingStudioSettings
            {
                Color = new(255, 0, 0),
                Color2 = new(0, 255, 0),
                Color3 = new(0, 0, 255),
                Color4 = new(255, 255, 0),
                AutoColor = false,
                Speed = 1.5
            };

            var dissolveBefore = host.GetEffects(LightingKeyboardTopology.PerKey).First(e => e.Id == "pat-dissolve");
            var generated = host.CreateEffectAnimation("pat-dissolve", LightingKeyboardTopology.PerKey, settings, 5.0);
            Assert.IsNotNull(generated);
            Assert.IsGreaterThanOrEqualTo(2, generated.Frames.Count);

            // Edit frame 0 -> Red, last frame -> Blue, save & export, then evaluate loop wrap interpolation.
            var frame0 = new LightingRgb[LightingCellGeometry.CellCount];
            Array.Fill(frame0, new LightingRgb(200, 0, 0));
            var frameLast = new LightingRgb[LightingCellGeometry.CellCount];
            Array.Fill(frameLast, new LightingRgb(0, 0, 200));

            var edited = generated with
            {
                Name = "Dissolve Wrap Test",
                Frames = new[]
                {
                    LightingAnimationFrameData.FromCells(frame0, hold: 0.2, fade: 0.4),
                    LightingAnimationFrameData.FromCells(frameLast, hold: 0.2, fade: 0.4)
                }
            };
            host.SaveAnimation(edited);
            string exportPath = Path.Combine(tempRoot, "dissolve-wrap.json");
            host.ExportAnimation(edited, exportPath);
            Assert.IsTrue(File.Exists(exportPath));

            var loaded = host.LoadAnimation("Dissolve Wrap Test");
            Assert.IsNotNull(loaded);
            Assert.HasCount(2, loaded.Frames);

            // Compile loaded frames and render halfway through frame 1 fade (t = 1.0s out of 1.2s total):
            // should smoothly interpolate last frame (Blue) back toward frame 0 (Red) across the loop boundary.
            var compiled = new CompiledAnimation(
                loaded.Name,
                loaded.Frames.Select(f =>
                {
                    var uiCells = f.ToCells();
                    var coreCells = new PreySense.Lighting.Rgb[uiCells.Length];
                    for (int i = 0; i < uiCells.Length; i++)
                        coreCells[i] = new PreySense.Lighting.Rgb(uiCells[i].R, uiCells[i].G, uiCells[i].B);
                    return (coreCells, f.Hold, f.Fade);
                }).ToList());

            var outFrame = new Frame();
            compiled.Render(outFrame, time: 1.0);
            var cell0 = outFrame[PreySense.Lighting.KeyGeometry.Cells[0]];
            Assert.IsGreaterThan(40, cell0.R, "Loop boundary should smoothly blend last frame back toward frame 0 Red.");
            Assert.IsGreaterThan(40, cell0.B, "Loop boundary should still blend from last frame Blue.");

            // Original dissolve descriptor & runtime rendering must remain unaffected.
            var dissolveAfter = host.GetEffects(LightingKeyboardTopology.PerKey).First(e => e.Id == "pat-dissolve");
            Assert.AreEqual(dissolveBefore.ColorCount, dissolveAfter.ColorCount);
            Assert.AreEqual(dissolveBefore.DefaultName, dissolveAfter.DefaultName);
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    }

    private sealed class FixedBassAudio(float bass) : PreySense.Lighting.Audio.IAudioSpectrum
    {
        public float Bass => bass;
        public float Level => bass;
        public float Volume => bass;
        public float[] GetBands(int count) => Enumerable.Repeat(bass, count).ToArray();
        public void CopyBands(Span<float> bands) => bands.Fill(bass);
        public void Dispose() { }
    }
}
