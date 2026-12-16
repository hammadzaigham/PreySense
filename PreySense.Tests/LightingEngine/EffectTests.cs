// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting;
using LightingRgb = PreySense.Lighting.Rgb;
using PreySense.Lighting.Layout;

namespace PreySense.Tests.LightingEngine;

[TestClass]
public sealed class EffectTests
{
    public static IEnumerable<object[]> AllEffects()
    {
        foreach (var effect in Effects.All)
            yield return [effect.Id];
    }

    // Effects that legitimately stay dark without input (music, typing) or are painted by the user.
    static readonly HashSet<string> DarkWithoutInput = ["spectrum", "pulse", "ripple", "custom", "animation"];

    [TestMethod]
    [DynamicData(nameof(AllEffects))]
    public void EveryEffectRendersTenSecondsAtAnySpeedAndColourMode(string id)
    {
        var shared = Effects.Find(id)!;
        var effect = Effects.CreateCopy(shared) ?? shared;
        foreach (var (speed, auto) in new[] { (0.1, false), (1.0, false), (4.0, true) })
        {
            var settings = new EffectSettings { Speed = speed, AutoColor = auto };
            var frame = new Frame();
            bool lit = false;
            double time = 0;
            for (int i = 0; i < 600; i++)   // 10 s at 60 fps
            {
                double delta = 1.0 / 60;
                time += delta * speed;
                IReadOnlyList<int> presses = i % 30 == 0 ? [KeyGeometry.Cells[i % KeyGeometry.Cells.Count]] : [];
                frame.Fill(LightingRgb.Black);
                effect.Render(frame, new EffectContext(time, i * delta, delta, settings, null, presses));
                foreach (int cell in KeyGeometry.Cells) lit |= frame[cell] != LightingRgb.Black;
            }
            if (!DarkWithoutInput.Contains(id) && !effect.UsesAudio)
                Assert.IsTrue(lit, $"{id} never lit a key (speed {speed}, auto {auto})");
        }
    }

    [TestMethod]
    public void OverlayEffectsStayDarkUntilAKeyIsPressedThenLightUp()
    {
        var overlays = Effects.All.Where(e => e.WorksAsOverlay).ToList();
        Assert.IsGreaterThanOrEqualTo(10, overlays.Count);
        foreach (var shared in overlays)
        {
            var effect = (IEffect)Activator.CreateInstance(shared.GetType())!;   // fresh state
            var frame = new Frame();
            var settings = new EffectSettings();
            for (int i = 1; i <= 60; i++)
            {
                frame.Fill(LightingRgb.Black);
                effect.Render(frame, new EffectContext(i / 60.0, i / 60.0, 1 / 60.0, settings, null, []));
                foreach (int cell in KeyGeometry.Cells)
                    Assert.AreEqual(LightingRgb.Black, frame[cell]);
            }

            int pressed = KeyMap.Find("G")!.Cell;
            frame.Fill(LightingRgb.Black);
            effect.Render(frame, new EffectContext(1.05, 1.05, 1 / 60.0, settings, null, [pressed]));
            // A press must show within 0.1 s (6 frames): any later and typing feels laggy.
            for (int i = 0; i < 6 && KeyGeometry.Cells.All(c => frame[c] == LightingRgb.Black); i++)
            {
                frame.Fill(LightingRgb.Black);
                effect.Render(frame, new EffectContext(1.07 + i / 60.0, 1.07 + i / 60.0, 1 / 60.0, settings, null, []));
            }
            Assert.IsTrue(KeyGeometry.Cells.Any(cell => frame[cell] != LightingRgb.Black), $"{shared.Id} did not react to keypress");
        }
    }

    [TestMethod]
    [DataRow("00AEC7")]
    [DataRow("FF0080")]
    [DataRow("FFFFFF")]
    [DataRow("000000")]
    [DataRow("7F3A12")]
    public void ColoursSurviveARoundTripThroughHsv(string hex)
    {
        var color = LightingRgb.Parse(hex);
        var (h, s, v) = color.ToHsv();
        var back = LightingRgb.FromHsv(h, s, v);
        Assert.IsLessThanOrEqualTo(1, Math.Abs(back.R - color.R));
        Assert.IsLessThanOrEqualTo(1, Math.Abs(back.G - color.G));
        Assert.IsLessThanOrEqualTo(1, Math.Abs(back.B - color.B));
    }

    [TestMethod]
    public void EffectIdsAreUnique()
    {
        var ids = Effects.All.Select(e => e.Id).ToList();
        Assert.AreEqual(ids.Count, ids.Distinct(StringComparer.OrdinalIgnoreCase).Count());
    }

    [TestMethod]
    public void EveryEffectHasAKnownCategory()
    {
        foreach (var effect in Effects.All)
            Assert.IsTrue(EffectCategory.Order.Contains(effect.Category), $"Unknown category {effect.Category} on {effect.Id}");
    }

    [TestMethod]
    public void EveryKeyboardEffectHasAPreview()
    {
        var frame = new Frame();
        foreach (var effect in Effects.All.OfType<KeyboardEffect>())
        {
            frame.Fill(LightingRgb.Black);
            for (int i = 0; i < 120; i++)
                effect.Render(frame, new EffectContext(i / 60.0, i / 60.0, 1 / 60.0, new EffectSettings(), null, []));
            Assert.IsTrue(KeyGeometry.Cells.Any(cell => frame[cell] != LightingRgb.Black), $"{effect.Id} preview never lit");
        }
    }

    [TestMethod]
    public void FallingBlocksSurvivesLargeDeltaTimeWithoutOutOfBounds()
    {
        var effect = Effects.CreateCopy(Effects.Find("ret-blocks")!)!;
        var settings = new EffectSettings { Speed = 4.0 };
        var frame = new Frame();
        double time = 0;
        for (int i = 0; i < 600; i++)
        {
            time += 0.1;
            effect.Render(frame, new EffectContext(time * 4.0, time, 0.1, settings, null, []));
        }
        Assert.IsTrue(KeyGeometry.Cells.Any(c => frame[c] != LightingRgb.Black));
    }
}
