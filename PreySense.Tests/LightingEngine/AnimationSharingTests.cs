// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting;
using LightingRgb = PreySense.Lighting.Rgb;
using PreySense.Lighting.Profiles;

namespace PreySense.Tests.LightingEngine;

[TestClass]
public sealed class AnimationSharingTests
{
    static readonly LightingRgb Red = new(255, 0, 0);

    string folder = null!;
    string store = null!;
    string outside = null!;

    [TestInitialize]
    public void Setup()
    {
        folder = Path.Combine(Path.GetTempPath(), "preysense-lighting-tests", Guid.NewGuid().ToString("N"));
        store = Path.Combine(folder, "store");
        outside = Path.Combine(folder, "outside");
        Directory.CreateDirectory(outside);
    }

    [TestCleanup]
    public void Cleanup()
    {
        if (Directory.Exists(folder)) Directory.Delete(folder, recursive: true);
    }

    string Shared(string fileName, string json)
    {
        var path = Path.Combine(outside, fileName);
        File.WriteAllText(path, json);
        return path;
    }

    public static IEnumerable<object[]> Starters()
    {
        foreach (var name in AnimationStarters.Names)
            yield return [name];
    }

    [TestMethod]
    [DynamicData(nameof(Starters))]
    public void EveryStarterIsAPlayableAnimationThatLightsKeys(string name)
    {
        var animation = AnimationStarters.Create(name, Red)!;

        Assert.AreEqual(name, animation.Name);
        Assert.IsInRange(2, KeyAnimation.MaxFrames, animation.Frames.Count);
        foreach (var f in animation.Frames)
        {
            Assert.IsInRange(0, AnimationFrame.MaxHold, f.Hold);
            Assert.IsInRange(0, AnimationFrame.MaxFade, f.Fade);
        }
        Assert.IsTrue(animation.Frames.Any(f => f.Keys.Count > 0));

        var compiled = animation.Compile();
        Assert.IsInRange(0.5, 20.0, compiled.Length);
        var frame = new Frame();
        bool lit = false;
        for (double t = 0; t < compiled.Length; t += 1 / 60.0)
        {
            compiled.Render(frame, t);
            foreach (int cell in KeyGeometry.Cells) lit |= frame[cell] != LightingRgb.Black;
        }
        Assert.IsTrue(lit);
    }

    [TestMethod]
    public void StartersUseTheColourGivenExceptTheRainbow()
    {
        var sweep = AnimationStarters.Create("Sweep", Red)!;
        foreach (var hex in sweep.Frames.SelectMany(f => f.Keys.Values))
            Assert.EndsWith("0000", hex, StringComparison.Ordinal);

        var rainbow = AnimationStarters.Create("Rainbow drift", Red)!;
        Assert.IsGreaterThan(10, rainbow.Frames[0].Keys.Values.Distinct().Count());
    }

    [TestMethod]
    public void AnUnknownStarterIsNull() =>
        Assert.IsNull(AnimationStarters.Create("No such starter", Red));

    [TestMethod]
    public void AnExportedAnimationImportsBackTheSame()
    {
        var original = AnimationStarters.Create("Ripple", Red)! with { Name = "My ripple" };
        var file = Path.Combine(outside, "ripple.json");
        AnimationStore.Export(original, file);

        var imported = AnimationStore.Import(file, store);

        Assert.AreEqual("My ripple", imported.Name);
        CollectionAssert.AreEqual(new[] { "My ripple" }, AnimationStore.List(store).ToArray());
        var loaded = AnimationStore.Load("My ripple", store)!;
        Assert.HasCount(original.Frames.Count, loaded.Frames);
        for (int i = 0; i < original.Frames.Count; i++)
        {
            Assert.AreEqual(original.Frames[i].Hold, loaded.Frames[i].Hold);
            Assert.AreEqual(original.Frames[i].Fade, loaded.Frames[i].Fade);
            CollectionAssert.AreEqual(original.Frames[i].ToCells(), loaded.Frames[i].ToCells());
        }
    }

    [TestMethod]
    public void ImportingNeverReplacesAnAnimationThatIsAlreadyThere()
    {
        AnimationStore.Save(new KeyAnimation { Name = "Wave", Frames = [new AnimationFrame { Keys = new() { ["W"] = "FF0000" } }] }, store);
        var file = Shared("anything.json", """{ "Name": "Wave", "Frames": [ { "Hold": 1, "Keys": { "A": "0000FF" } } ] }""");

        var first = AnimationStore.Import(file, store);
        var second = AnimationStore.Import(file, store);

        Assert.AreEqual("Wave 2", first.Name);
        Assert.AreEqual("Wave 3", second.Name);
        CollectionAssert.AreEqual(new[] { "Wave", "Wave 2", "Wave 3" }, AnimationStore.List(store).ToArray());
        Assert.AreEqual("FF0000", AnimationStore.Load("Wave", store)!.Frames[0].Keys["W"]);
    }

    [TestMethod]
    public void AnImportKeepsOnlyKnownKeysValidColoursAndTimesInRange()
    {
        var file = Shared("odd.json", """
            {
              "Name": "  Odd one  ",
              "Script": "calc.exe",
              "Frames": [
                { "Hold": -3, "Fade": 1e12, "Keys": { "W": "ff0000", "NoSuchKey": "00FF00", "A": "red" }, "Run": "calc.exe" },
                null,
                { "Hold": 0.2 }
              ]
            }
            """);

        var imported = AnimationStore.Import(file, store);

        Assert.AreEqual("Odd one", imported.Name);
        Assert.HasCount(2, imported.Frames);
        Assert.AreEqual(0, imported.Frames[0].Hold);
        Assert.AreEqual(AnimationFrame.MaxFade, imported.Frames[0].Fade);
        CollectionAssert.AreEquivalent(new Dictionary<string, string> { ["W"] = "FF0000" }, imported.Frames[0].Keys);
        var saved = File.ReadAllText(Directory.GetFiles(store).Single());
        Assert.IsFalse(saved.Contains("calc", StringComparison.Ordinal));
        Assert.IsFalse(saved.Contains("NoSuchKey", StringComparison.Ordinal));
    }

    [TestMethod]
    public void AFileWithoutANameTakesItsFileNameAndLongNamesAreCut()
    {
        var unnamed = AnimationStore.Import(Shared("Cool sweep.json", """{ "Frames": [ { "Keys": { "W": "FF0000" } } ] }"""), store);
        Assert.AreEqual("Cool sweep", unnamed.Name);

        var longName = new string('x', 300);
        var cut = AnimationStore.Import(Shared("long.json", $$"""{ "Name": "{{longName}}", "Frames": [ { } ] }"""), store);
        Assert.AreEqual(60, cut.Name.Length);
    }

    [TestMethod]
    public void AnImportIsCutToTheFrameLimit()
    {
        var frames = string.Join(",", Enumerable.Repeat("""{ "Hold": 0.1, "Keys": { "W": "FF0000" } }""", KeyAnimation.MaxFrames + 40));
        var imported = AnimationStore.Import(Shared("many.json", $$"""{ "Name": "Many", "Frames": [ {{frames}} ] }"""), store);
        Assert.HasCount(KeyAnimation.MaxFrames, imported.Frames);
    }

    [TestMethod]
    [DataRow("not json at all")]
    [DataRow("[1, 2, 3]")]
    [DataRow("""{ "Name": "A profile", "Effect": "fire", "Keys": { "W": "FF0000" } }""")]
    [DataRow("""{ "Name": "Empty", "Frames": [] }""")]
    [DataRow("""{ "Name": "Nulls", "Frames": [ null, null ] }""")]
    [DataRow("""{ "Name": "Bad", "Frames": [ { "Hold": "soon" } ] }""")]
    public void FilesThatAreNotAnimationsAreRefusedAndNothingIsSaved(string json)
    {
        Assert.ThrowsExactly<InvalidDataException>(() => AnimationStore.Import(Shared("bad.json", json), store));
        Assert.IsEmpty(AnimationStore.List(store));
    }

    [TestMethod]
    public void AHugeOrMissingFileIsRefused()
    {
        var huge = Path.Combine(outside, "huge.json");
        using (var stream = File.Create(huge)) stream.SetLength(AnimationStore.MaxImportBytes + 1);
        var ex = Assert.ThrowsExactly<InvalidDataException>(() => AnimationStore.Import(huge, store));
        StringAssert.Contains(ex.Message, "too big");

        Assert.ThrowsExactly<InvalidDataException>(() => AnimationStore.Import(Path.Combine(outside, "gone.json"), store));
        Assert.IsEmpty(AnimationStore.List(store));
    }

    [TestMethod]
    public void UniqueNamesCountUpFromTwo()
    {
        Assert.AreEqual("Animation", AnimationStore.UniqueName("Animation", store));
        AnimationStore.Save(new KeyAnimation { Name = "Animation", Frames = [new AnimationFrame()] }, store);
        Assert.AreEqual("Animation 2", AnimationStore.UniqueName(" Animation ", store));
        AnimationStore.Save(new KeyAnimation { Name = "Animation 2", Frames = [new AnimationFrame()] }, store);
        Assert.AreEqual("Animation 3", AnimationStore.UniqueName("Animation", store));
    }
}
