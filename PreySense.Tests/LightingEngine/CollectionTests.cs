// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Diagnostics;
using PreySense.Lighting;
using LightingRgb = PreySense.Lighting.Rgb;
using PreySense.Lighting.Audio;
using PreySense.Lighting.Layout;

namespace PreySense.Tests.LightingEngine;

[TestClass]
public sealed class CollectionTests
{
    static readonly string[] NewCategories =
    [
        EffectCategory.Ambient, EffectCategory.Patterns, EffectCategory.Space, EffectCategory.Retro,
        EffectCategory.SciFi, EffectCategory.Celebrations, EffectCategory.Handy,
    ];

    public static IEnumerable<object[]> Software()
    {
        foreach (var e in Effects.All.Where(e => e is not (KeyboardEffect or PaintedEffect or AnimationEffect)))
            yield return [e.Id];
    }

    [TestMethod]
    public void ThereAreAHundredOfThemAllOnThePerKeyList()
    {
        Assert.HasCount(100, Effects.Collections);
        foreach (var e in Effects.Collections)
            Assert.Contains(e, Effects.All);
        Assert.IsFalse(Effects.Collections.Intersect(Effects.Nitro).Any());
    }

    [TestMethod]
    public void SoftwareEffectNamesAreUniqueOnThePerKeyList()
    {
        var names = Effects.All.Where(e => e is not KeyboardEffect).Select(e => e.Name).ToList();
        Assert.AreEqual(names.Count, names.Distinct(StringComparer.OrdinalIgnoreCase).Count());
    }

    [TestMethod]
    public void EveryNewCategoryHasAtLeastFiveEffectsAndADescription()
    {
        foreach (var category in NewCategories)
        {
            Assert.IsGreaterThanOrEqualTo(5, Effects.All.Count(e => e.Category == category), category);
            Assert.AreNotEqual(string.Empty, EffectCategory.Describe(category));
        }
        foreach (var c in EffectCategory.Order)
            Assert.AreNotEqual(string.Empty, EffectCategory.Describe(c));
    }

    [TestMethod]
    [DynamicData(nameof(Software))]
    public void EachLightsKeysWithTheDemoMusicAndSomeTyping(string id)
    {
        var effect = Effects.CreateCopy(Effects.Find(id)!)!;
        var audio = new DemoAudio();
        var frame = new Frame();
        bool lit = false;
        Run(effect, audio, 1.0, 600, frame, _ => lit |= KeyGeometry.Cells.Any(c => frame[c] != LightingRgb.Black));
        Assert.IsTrue(lit, $"{id} never lit a key");
    }

    [TestMethod]
    [DynamicData(nameof(Software))]
    public void NoneFlashesMoreThanThreeTimesASecond(string id)
    {
        foreach (double speed in new[] { 1.0, 2.0 })
        {
            var effect = Effects.CreateCopy(Effects.Find(id)!)!;
            var levels = new List<double>(1200);
            var frame = new Frame();
            Run(effect, new DemoAudio(), speed, 1200, frame, _ => levels.Add(KeyGeometry.Cells.Average(c => Luminance(frame[c]))));
            int worst = MostSwingsInASecond(levels);
            Assert.IsLessThanOrEqualTo(6, worst, $"{id} at speed {speed}: {worst} brightness swings within one second (at most 6 allowed, 3 flashes)");
        }
    }

    internal static int MostSwingsInASecond(IReadOnlyList<double> levels)
    {
        var turns = new List<int>();
        double extreme = levels[0];
        int direction = 0;
        for (int i = 1; i < levels.Count; i++)
        {
            double change = levels[i] - extreme;
            if (direction >= 0 && change <= -0.1 || direction <= 0 && change >= 0.1)
            {
                turns.Add(i);
                direction = Math.Sign(change);
                extreme = levels[i];
            }
            else if (direction > 0 && levels[i] > extreme || direction < 0 && levels[i] < extreme)
            {
                extreme = levels[i];
            }
        }
        int worst = 0;
        for (int i = 0; i < turns.Count; i++)
            worst = Math.Max(worst, turns.Count(t => t >= turns[i] && t < turns[i] + 60));
        return worst;
    }

    [TestMethod]
    [DynamicData(nameof(Software))]
    public void EachTakesUnderTwoMillisecondsAFrame(string id)
    {
        var effect = Effects.CreateCopy(Effects.Find(id)!)!;
        var frame = new Frame();
        Run(effect, new DemoAudio(), 1, 60, frame, _ => { });   // warm up
        var clock = Stopwatch.StartNew();
        Run(effect, new DemoAudio(), 1, 300, frame, _ => { });
        double perFrame = clock.Elapsed.TotalMilliseconds / 300;
        Assert.IsLessThan(2.0, perFrame, $"{id} took {perFrame:N2} ms a frame");
    }

    [TestMethod]
    public void CopiesAreNewObjectsOfTheSameEffect()
    {
        foreach (var effect in Effects.All.Concat(Effects.Nitro))
        {
            var copy = Effects.CreateCopy(effect);
            if (effect is PaintedEffect or AnimationEffect) { Assert.IsNull(copy); continue; }
            Assert.IsNotNull(copy);
            Assert.AreNotSame(effect, copy);
            if (effect is not KeyboardEffect) Assert.AreEqual(effect.Id, copy!.Id);
        }
    }

    [TestMethod]
    public void TheClockShowsTwentyFivePastThreeInTheAfternoon()
    {
        var clock = new ClockEffect { Now = () => new DateTime(2026, 11, 17, 15, 25, 0) };
        var frame = new Frame();
        clock.Render(frame, Context(1, 1));
        bool Bright(string label) => Luminance(frame[KeyMap.Find(label)!.Cell]) > 0.05;
        Assert.IsTrue(Bright("F1") && Bright("F2") && Bright("F3"));
        Assert.IsFalse(Bright("F4"));
        Assert.IsTrue(Bright("5"));
        Assert.IsFalse(Bright("6"));
        Assert.IsTrue(Bright("Esc"));
    }

    [TestMethod]
    public void TheFocusTimerFillsOverTwentyFiveMinutesThenTurnsGreenForTheBreak()
    {
        var timer = new FocusTimerEffect();
        var frame = new Frame();
        int first = KeyMap.Find("`")!.Cell, middle = KeyMap.Find("6")!.Cell, last = KeyMap.Find("=")!.Cell;
        timer.Render(frame, Context(0, 100));
        Assert.IsLessThan(0.05, Luminance(frame[first]));
        timer.Render(frame, Context(0, 100 + 12.5 * 60));
        Assert.IsGreaterThan(Luminance(frame[last]), Luminance(frame[first]));
        Assert.IsGreaterThan(0.05, Luminance(frame[middle]));
        timer.Render(frame, Context(0, 100 + 26 * 60));
        var rest = frame[first];
        Assert.IsTrue(rest.G > rest.R && rest.G > rest.B, $"break colour {rest}");
    }

    [TestMethod]
    public void DemoMusicBeatsTwiceASecond()
    {
        var audio = new DemoAudio();
        var beats = new BeatDetector();
        int count = 0;
        for (int i = 0; i < 600; i++)
        {
            audio.Time = i / 60.0;
            audio.GetBands(16);
            if (beats.Update(audio.Bass, 1 / 60.0)) count++;
        }
        Assert.IsInRange(17, 21, count);
    }

    static EffectContext Context(double time, double realTime) =>
        new(time, realTime, 1 / 60.0, new EffectSettings(), null, []);

    internal static void Run(IEffect effect, DemoAudio audio, double speed, int frames, Frame frame, Action<int> after)
    {
        var settings = new EffectSettings { Speed = speed };
        double time = 0;
        for (int i = 0; i < frames; i++)
        {
            double delta = 1 / 60.0;
            time += delta * speed;
            audio.Time = i * delta;
            IReadOnlyList<int> presses = i % 10 == 0 ? [KeyGeometry.Cells[(i * 7) % KeyGeometry.Cells.Count]] : [];
            frame.Fill(LightingRgb.Black);
            effect.Render(frame, new EffectContext(time, i * delta, delta, settings, audio, presses));
            after(i);
        }
    }

    internal static double Luminance(LightingRgb c)
    {
        static double Linear(byte v)
        {
            double s = v / 255.0;
            return s <= 0.04045 ? s / 12.92 : Math.Pow((s + 0.055) / 1.055, 2.4);
        }
        return 0.2126 * Linear(c.R) + 0.7152 * Linear(c.G) + 0.0722 * Linear(c.B);
    }
}
