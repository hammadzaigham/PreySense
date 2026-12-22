// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting;
using LightingRgb = PreySense.Lighting.Rgb;
using PreySense.Lighting.Audio;
using PreySense.Lighting.Layout;

namespace PreySense.Tests.LightingEngine;

[TestClass]
public sealed class NitroEffectTests
{
    sealed class FakeAudio(params float[] levels) : IAudioSpectrum
    {
        public float[] Levels = levels;
        public float? VolumeOverride { get; set; }
        public float[] GetBands(int count) => [.. Enumerable.Range(0, count).Select(i => i < Levels.Length ? Levels[i] : 0f)];
        public float Bass => Levels.Length > 0 ? Levels[0] : 0;
        public float Level => Levels.Length > 0 ? Levels.Average() : 0;
        public float Volume => VolumeOverride ?? Level;
        public void Dispose() { }
    }

    static readonly IEffect[] Shared = [Effects.Static, Effects.Painted, Effects.Animation];

    public static IEnumerable<object[]> NitroOnly()
    {
        foreach (var effect in Effects.Nitro.Except(Shared))
            yield return [effect.Id];
    }

    public static IEnumerable<object[]> NitroOnlyAcrossZoneCounts()
    {
        foreach (int zoneCount in new[] { 3, 4 })
            foreach (var effect in Effects.Nitro.Except(Shared))
                yield return [effect.Id, zoneCount];
    }

    static IEffect Fresh(string id) => (IEffect)Activator.CreateInstance(Effects.Find(id)!.GetType())!;

    static int Cell(string label) => KeyMap.Find(label)!.Cell;

    static LightingRgb[] Zones(Frame frame, int zoneCount = 4) => ZoneLayout.Average(frame.Cells, zoneCount);

    static EffectContext At(double t, IAudioSpectrum? audio = null, IReadOnlyList<int>? presses = null, EffectSettings? settings = null) =>
        new(t, t, 0.1, settings ?? new EffectSettings(), audio, presses ?? []);

    [TestMethod]
    public void TheNitroHasAtLeastTenEffectsOfItsOwn() =>
        Assert.IsGreaterThanOrEqualTo(10, Effects.Nitro.Except(Shared).Count());

    [TestMethod]
    public void NoneOfTheHeliosPerKeyEffectsAreInTheNitroList() =>
        Assert.IsFalse(Effects.Nitro.Except(Shared).Intersect(Effects.All).Any());

    [TestMethod]
    public void TheNitroHasNoKeyboardBuiltInEffects() =>
        Assert.IsFalse(Effects.Nitro.Any(e => e.Category == EffectCategory.Keyboard));

    [TestMethod]
    public void EveryCoreCategoryHasNitroEffects()
    {
        foreach (var category in new[] { EffectCategory.Basic, EffectCategory.Animated, EffectCategory.Nature, EffectCategory.Music, EffectCategory.Typing })
            Assert.IsTrue(Effects.Nitro.Any(e => e.Category == category));
    }

    [TestMethod]
    public void IdsAreUniqueAcrossBothLaptops()
    {
        var ids = Effects.All.Concat(Effects.Nitro).Distinct().Select(e => e.Id).ToList();
        Assert.AreEqual(ids.Count, ids.Distinct(StringComparer.OrdinalIgnoreCase).Count());
    }

    [TestMethod]
    public void ProfilesFindNitroEffectsAndEachLaptopHasADefault()
    {
        Assert.IsInstanceOfType<ColourDriftEffect>(Effects.Find("nitro-drift"));
        Assert.IsTrue(Effects.Nitro.Contains(Effects.DefaultFor(LaptopLayout.Nitro)));
        Assert.IsTrue(Effects.Nitro.Contains(Effects.DefaultFor(LaptopLayout.ThreeZones)));
        Assert.IsTrue(Effects.All.Contains(Effects.DefaultFor(LaptopLayout.Helios)));
        Assert.AreSame(Effects.Nitro, Effects.For(LaptopLayout.Nitro));
        Assert.AreSame(Effects.Nitro, Effects.For(LaptopLayout.ThreeZones));
        Assert.AreSame(Effects.All, Effects.For(LaptopLayout.Helios));
    }

    [TestMethod]
    [DynamicData(nameof(NitroOnlyAcrossZoneCounts))]
    public void EveryZoneEffectGivesEachZoneOneColourAndRunsForAMinute(string id, int zoneCount)
    {
        var effect = Fresh(id);
        var audio = new FakeAudio(0.9f, 0.5f, 0.3f, 0.1f);
        foreach (var settings in new[]
        {
            new EffectSettings { ZoneCount = zoneCount },
            new EffectSettings { AutoColor = true, Speed = 4, ZoneCount = zoneCount },
        })
        {
            bool lit = false;
            for (int i = 0; i < 600; i++)
            {
                audio.Levels[0] = i % 10 < 2 ? 0.95f : 0.05f;
                IReadOnlyList<int> presses = i % 3 == 0 ? [Cell("G")] : [];
                var frame = new Frame();
                effect.Render(frame, new EffectContext(i * 0.1 * settings.Speed, i * 0.1, 0.1, settings, audio, presses));
                foreach (var key in KeyMap.Keys)
                {
                    int zone = ZoneLayout.ZoneOf(key, zoneCount);
                    if (zone < 0) continue;
                    var first = KeyMap.Keys.First(k => ZoneLayout.ZoneOf(k, zoneCount) == zone);
                    Assert.AreEqual(frame[first.Cell], frame[key.Cell]);
                }
                lit |= Zones(frame, zoneCount).Any(z => z != LightingRgb.Black);
            }
            Assert.IsTrue(lit, $"{id} ({zoneCount}-zone) never lit a zone");
        }
    }

    [TestMethod]
    [DynamicData(nameof(NitroOnlyAcrossZoneCounts))]
    public void OverlaysStayDarkUntilAKeyIsPressed(string id, int zoneCount)
    {
        var effect = Fresh(id);
        if (!effect.WorksAsOverlay) return;
        var settings = new EffectSettings { ZoneCount = zoneCount };
        for (int i = 1; i <= 20; i++)
        {
            var frame = new Frame();
            effect.Render(frame, At(i * 0.1, settings: settings));
            foreach (var z in Zones(frame, zoneCount))
                Assert.AreEqual(LightingRgb.Black, z);
        }
        var pressed = new Frame();
        effect.Render(pressed, At(2.1, presses: [Cell("Q")], settings: settings));
        Assert.AreNotEqual(LightingRgb.Black, Zones(pressed, zoneCount)[0]);
    }

    [TestMethod]
    [DynamicData(nameof(NitroOnly))]
    public void NoneFlashesMoreThanThreeTimesASecond(string id)
    {
        if (id is "nitro-party" or "nitro-siren") return;
        foreach (double speed in new[] { 1.0, 2.0 })
        {
            var effect = Fresh(id);
            var levels = new List<double>();
            var frame = new Frame();
            CollectionTests.Run(effect, new DemoAudio(), speed, 1200, frame, _ => levels.Add(Zones(frame).Average(CollectionTests.Luminance)));
            int worst = CollectionTests.MostSwingsInASecond(levels);
            Assert.IsLessThanOrEqualTo(6, worst, $"{id} at speed {speed}: {worst} brightness swings within one second");
        }
    }

    [TestMethod]
    [DataRow(3)]
    [DataRow(4)]
    public void TheLevelMeterFillsWithTheMusicAndEmptiesSlowly(int zoneCount)
    {
        var effect = new LevelMeterEffect();
        var loud = new FakeAudio(1f, 1f, 1f, 1f) { VolumeOverride = 1f };
        var whisper = new FakeAudio(1f, 1f, 1f, 1f) { VolumeOverride = 0.02f };
        var settings = new EffectSettings { ZoneCount = zoneCount };
        var frame = new Frame();
        for (int i = 0; i < 10; i++) { frame = new Frame(); effect.Render(frame, At(i * 0.1, whisper, settings: settings)); }
        Assert.IsLessThan(0.1, effect.Shown);

        for (int i = 10; i < 20; i++) { frame = new Frame(); effect.Render(frame, At(i * 0.1, loud, settings: settings)); }
        var zones = Zones(frame, zoneCount);
        Assert.IsTrue(zones[zoneCount - 1].R > 200 && zones[zoneCount - 1].G < 40, "red on the right when loud");
        Assert.IsTrue(zones[0].G > 200 && zones[0].R < 40, "green on the left");

        var quiet = new FakeAudio(0f, 0f, 0f, 0f);
        effect.Render(new Frame(), At(1.1, quiet, settings: settings));
        Assert.IsGreaterThan(0.8, effect.Shown);
        for (int i = 0; i < 20; i++) effect.Render(new Frame(), At(1.2 + i * 0.1, quiet, settings: settings));
        Assert.IsLessThan(0.01, effect.Shown);
    }

    [TestMethod]
    public void EachKeyMovesTheTypingRainbowOn()
    {
        var effect = new TypingRainbowEffect();
        for (int i = 0; i < 5; i++) effect.Render(new Frame(), At(i * 0.1, presses: [Cell("A")]));
        for (int i = 5; i < 40; i++) effect.Render(new Frame(), At(i * 0.1));
        Assert.AreEqual(5 * 18, effect.Hue, 1);
    }

    [TestMethod]
    public void TheCometCrossesFromLeftToRight()
    {
        var effect = new ZoneCometEffect();
        int Brightest(double t)
        {
            var frame = new Frame();
            effect.Render(frame, At(t));
            var zones = Zones(frame);
            return Array.IndexOf(zones, zones.MaxBy(z => z.R + z.G + z.B));
        }
        Assert.IsLessThan(Brightest(1.2), Brightest(0.6));
    }

    [TestMethod]
    public void ZoneFlashLightsOnlyTheZoneTyped()
    {
        var effect = new ZoneFlashEffect();
        var frame = new Frame();
        var settings = new EffectSettings { Color = new LightingRgb(200, 40, 10), Color2 = new LightingRgb(10, 20, 200) };
        effect.Render(frame, At(1, presses: [Cell("Enter")], settings: settings));
        var zones = Zones(frame);
        Assert.AreNotEqual(LightingRgb.Black, zones[2]);
        Assert.IsGreaterThan(zones[2].B, zones[2].R, "ZoneFlash should use primary Color when AutoColor is off.");
        Assert.AreEqual(LightingRgb.Black, zones[0]);
        Assert.AreEqual(LightingRgb.Black, zones[3]);

        for (int i = 1; i <= 10; i++) { frame = new Frame(); effect.Render(frame, At(1 + i * 0.1, settings: settings)); }
        foreach (var z in Zones(frame)) Assert.AreEqual(LightingRgb.Black, z);
    }

    [TestMethod]
    public void ARippleReachesTheFarZoneAfterTheNearOne()
    {
        var effect = new TypingRippleEffect();
        var frame = new Frame();
        var settings = new EffectSettings { Color = new LightingRgb(20, 220, 40), Color2 = new LightingRgb(220, 20, 40) };
        effect.Render(frame, new EffectContext(1, 1, 0.1, settings, null, [Cell("Q")]));
        var start = Zones(frame);
        Assert.IsGreaterThan(start[3].R + start[3].G + start[3].B, start[0].R + start[0].G + start[0].B);
        Assert.IsGreaterThan(start[0].R, start[0].G, "TypingRipple should use primary Color when AutoColor is off.");

        frame = new Frame();
        effect.Render(frame, new EffectContext(1.36, 1.36, 0.1, settings, null, []));
        var later = Zones(frame);
        Assert.IsGreaterThan(later[0].R + later[0].G + later[0].B, later[3].R + later[3].G + later[3].B);
    }

    [TestMethod]
    public void TypingFasterMakesTheKeyboardHotter()
    {
        var effect = new TypingSpeedEffect();
        var frame = new Frame();
        for (int i = 0; i < 30; i++) effect.Render(frame, At(i * 0.1));
        Assert.IsLessThan(0.05, effect.Intensity);

        for (int i = 30; i < 60; i++) effect.Render(frame, At(i * 0.1, presses: [Cell("A")]));
        Assert.IsGreaterThan(0.7, effect.Intensity);

        for (int i = 60; i < 120; i++) effect.Render(frame, At(i * 0.1));
        Assert.IsLessThan(0.1, effect.Intensity);
    }

    [TestMethod]
    public void ZoneHeatBuildsWhereYouType()
    {
        var effect = new ZoneHeatEffect();
        var frame = new Frame();
        effect.Render(frame, At(0.05, presses: [Cell("Num5")]));
        var firstTap = Zones(frame);
        Assert.IsGreaterThan(80, (int)firstTap[3].R, "A single keystroke should produce a clearly visible warm glow.");
        Assert.AreEqual(LightingRgb.Black, firstTap[0]);

        for (int i = 1; i < 10; i++) { frame = new Frame(); effect.Render(frame, At(0.05 + i * 0.1, presses: [Cell("Num5")])); }
        var zones = Zones(frame);
        Assert.AreNotEqual(LightingRgb.Black, zones[3]);
        Assert.AreEqual(LightingRgb.Black, zones[0]);
    }

    [TestMethod]
    public void MusicZonesPutBassOnTheLeft()
    {
        var effect = new MusicZonesEffect();
        var frame = new Frame();
        effect.Render(frame, At(1, new FakeAudio(1f, 0f, 0f, 0f), settings: new EffectSettings
        {
            Color = LightingRgb.White, Color2 = LightingRgb.White, Color3 = LightingRgb.White, Color4 = LightingRgb.White
        }));
        var zones = Zones(frame);
        Assert.IsGreaterThan(200, zones[0].R);
        Assert.IsLessThan(40, zones[3].R);
    }

    [TestMethod]
    public void MusicEffectsStayDarkWithoutSound()
    {
        foreach (var effect in Effects.Nitro.Where(e => e.UsesAudio))
        {
            var frame = new Frame();
            effect.Render(frame, At(1));
            foreach (var z in Zones(frame)) Assert.AreEqual(LightingRgb.Black, z);
        }
    }

    [TestMethod]
    public void BeatColourChangesColourOnABeat()
    {
        var effect = new BeatColourEffect();
        var audio = new FakeAudio(0f);
        var settings = new EffectSettings { AutoColor = true };
        var frame = new Frame();
        for (int i = 0; i < 20; i++) effect.Render(frame, At(i * 0.1, audio, settings: settings));
        var before = Zones(frame)[0];
        audio.Levels[0] = 1f;
        frame = new Frame();
        effect.Render(frame, At(2.0, audio, settings: settings));
        var after = Zones(frame)[0];
        Assert.AreNotEqual(before, after);
        Assert.IsGreaterThan(before.R + before.G + before.B, after.R + after.G + after.B);
    }

    [TestMethod]
    [DataRow(3)]
    [DataRow(4)]
    public void TheScannerVisitsBothEnds(int zoneCount)
    {
        var effect = new ScannerEffect();
        var settings = new EffectSettings { ZoneCount = zoneCount };
        int[] brightest = new int[zoneCount];
        for (int i = 0; i < 48; i++)
        {
            var frame = new Frame();
            effect.Render(frame, At(i * 0.05, settings: settings));
            var zones = Zones(frame, zoneCount);
            int top = Enumerable.Range(0, zoneCount).OrderByDescending(z => zones[z].R + zones[z].G + zones[z].B).First();
            brightest[top]++;
        }
        Assert.IsTrue(brightest[0] > 0 && brightest[zoneCount - 1] > 0);
    }

    [TestMethod]
    [DataRow(3)]
    [DataRow(4)]
    public void TheSirenIsRedOnTheLeftAndBlueOnTheRight(int zoneCount)
    {
        var effect = new SirenEffect();
        var settings = new EffectSettings
        {
            ZoneCount = zoneCount,
            Color = new(255, 0, 0),
            Color2 = new(0, 40, 255),
        };
        bool red = false, blue = false;
        for (int i = 0; i < 20; i++)
        {
            var frame = new Frame();
            effect.Render(frame, At(i * 0.05, settings: settings));
            var zones = Zones(frame, zoneCount);
            red |= zones[0].R > 200 && zones[0].B < 50;
            blue |= zones[zoneCount - 1].B > 200 && zones[zoneCount - 1].R < 50;
        }
        Assert.IsTrue(red && blue);
    }

    [TestMethod]
    public void TheSirenSupportsCustomColorsAndAutoColor()
    {
        var effect = new SirenEffect();
        var customSettings = new EffectSettings
        {
            ZoneCount = 4,
            Color = new(0, 255, 80),
            Color2 = new(200, 0, 255),
        };
        var fCustom = new Frame();
        effect.Render(fCustom, At(0.05, settings: customSettings));
        var zCustom = Zones(fCustom, 4);
        Assert.IsGreaterThan(200, (int)zCustom[0].G);
        Assert.AreEqual(0, zCustom[0].R);

        var fAuto = new Frame();
        effect.Render(fAuto, At(0.05, settings: new EffectSettings { ZoneCount = 4, AutoColor = true }));
        var zAuto = Zones(fAuto, 4);
        Assert.AreNotEqual(zCustom[0], zAuto[0]);
    }

    [TestMethod]
    [DataRow(0.0)]
    [DataRow(0.3)]
    [DataRow(0.55)]
    [DataRow(0.999)]
    [DataRow(1.0)]
    public void TheSkyHasAColourAtEveryTimeOfDay(double t)
    {
        var sky = DayAndNightEffect.SkyAt(t);
        Assert.IsGreaterThan(0, sky.R + sky.G + sky.B);
    }
}
