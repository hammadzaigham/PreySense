using System;
using System.IO;
using System.Linq;
using PreySense.Frontend.Controls.Lighting;
using PreySense.Lighting;
using EngineRgb = PreySense.Lighting.Rgb;

namespace PreySense.Tests.LightingEngine;

[TestClass]
public sealed class EffectCustomizationTests
{
    [TestMethod]
    public void OptionalPalettePreservesTwoColorAndRainbowBehavior()
    {
        var settings = new EffectSettings
        {
            Color = new(255, 0, 0), Color2 = new(0, 255, 0),
            Color3 = new(0, 0, 255), Color4 = new(255, 255, 0)
        };
        var context = new EffectContext(0, 0, 0.016, settings, null, []);
        Assert.AreEqual(EngineRgb.Lerp(settings.Color, settings.Color2, 0.5), context.Blend(0.5, 0.2));
        settings.UseFourColors = true;
        Assert.AreEqual(settings.Color, context.Blend(0, 0.2));
        Assert.AreEqual(settings.Color2, context.Blend(1.0 / 3, 0.2));
        Assert.AreEqual(settings.Color3, context.Blend(2.0 / 3, 0.2));
        Assert.AreEqual(settings.Color4, context.Blend(1, 0.2));
        settings.AutoColor = true;
        var rainbow = context.Blend(0.42, 0.2);
        settings.UseFourColors = false;
        Assert.AreEqual(rainbow, context.Blend(0.42, 0.2));
    }

    [TestMethod]
    [DataRow(LightingKeyboardTopology.PerKey, "pat-dissolve")]
    [DataRow(LightingKeyboardTopology.ThreeZone, "nitro-chase")]
    [DataRow(LightingKeyboardTopology.FourZone, "nitro-sweep")]
    public void CaptureUsesAllColorsAndLeavesLiveStateUntouched(LightingKeyboardTopology topology, string id)
    {
        var host = new LocalLightingEditorHost(rootFolderOverride: Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N")));
        Assert.IsTrue(host.GetEffects(topology).Single(e => e.Id == id).SupportsFourColors);
        host.SelectEffect("mode");
        var settings = new LightingStudioSettings
        {
            Color = new(255, 0, 0), Color2 = new(0, 255, 0),
            Color3 = new(0, 0, 255), Color4 = new(255, 255, 0), Speed = 1.6
        };
        var two = host.CreateEffectAnimation(id, topology, settings, 5.0)!;
        settings.UseFourColors = true;
        var four = host.CreateEffectAnimation(id, topology, settings, 5.0)!;
        Assert.IsNotNull(two);
        Assert.IsNotNull(four);
        Assert.IsTrue(four.Frames.Count > 1);
        Assert.IsTrue(four.Frames.Count <= 50);
        Assert.AreEqual(5.0, four.Frames.Sum(frame => frame.Hold + frame.Fade) / settings.Speed, 0.001);
        Assert.IsTrue(four.Frames.Any(f => f.ToCells().Any(c => c.B > 0)),
            "The third palette stop must contribute blue to the captured frames.");
        Assert.IsFalse(two.Frames.Any(f => f.ToCells().Any(c => c.B > 0)));
        Assert.AreEqual("mode", host.Settings.ActiveEffectId);
        Assert.IsFalse(host.Settings.UseFourColors);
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
}
