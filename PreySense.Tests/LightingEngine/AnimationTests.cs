// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting;
using LightingRgb = PreySense.Lighting.Rgb;
using PreySense.Lighting.Engine;
using PreySense.Lighting.Layout;
using PreySense.Lighting.Profiles;

namespace PreySense.Tests.LightingEngine;

[TestClass]
[DoNotParallelize]
public sealed class AnimationTests
{
    static readonly LightingRgb Red = new(255, 0, 0), Blue = new(0, 0, 255);

    static int Cell(string label) => KeyMap.Find(label)!.Cell;

    static AnimationFrame Paint(string label, LightingRgb color, double hold = 1, double fade = 0) =>
        new() { Hold = hold, Fade = fade, Keys = new() { [label] = color.ToString() } };

    static LightingRgb At(CompiledAnimation animation, double time, string label)
    {
        var frame = new Frame();
        animation.Render(frame, time);
        return frame[Cell(label)];
    }

    [TestMethod]
    public void FramesHoldThenJumpAndLoop()
    {
        var animation = new KeyAnimation { Name = "a", Frames = [Paint("W", Red), Paint("W", Blue)] }.Compile();

        Assert.AreEqual(2, animation.Length, 1e-6);
        Assert.AreEqual(Red, At(animation, 0.5, "W"));
        Assert.AreEqual(Blue, At(animation, 1.5, "W"));
        Assert.AreEqual(Red, At(animation, 2.5, "W"));
        Assert.AreEqual(LightingRgb.Black, At(animation, 0.5, "A"));
    }

    [TestMethod]
    public void AFadeBlendsIntoTheNextFrameAndTheLastFadesIntoTheFirst()
    {
        var animation = new KeyAnimation { Name = "a", Frames = [Paint("W", Red, hold: 1, fade: 1), Paint("W", Blue, hold: 1, fade: 1)] }.Compile();

        Assert.AreEqual(Red, At(animation, 0.9, "W"));
        var halfway = At(animation, 1.5, "W");
        Assert.IsInRange(120, 135, halfway.R);
        Assert.IsInRange(120, 135, halfway.B);
        Assert.AreEqual(Blue, At(animation, 2.5, "W"));
        var wrapping = At(animation, 3.5, "W");
        Assert.IsInRange(120, 135, wrapping.R);
        Assert.AreEqual(Red, At(animation, 4.2, "W"));
    }

    [TestMethod]
    public void ZeroNegativeAndBrokenTimesStillGiveAPlayableAnimation()
    {
        var animation = new KeyAnimation
        {
            Name = "a",
            Frames =
            [
                new AnimationFrame { Hold = 0, Fade = 0 },
                new AnimationFrame { Hold = -5, Fade = double.NaN },
                new AnimationFrame { Hold = double.PositiveInfinity, Fade = 1e9 },
            ],
        }.Compile();

        Assert.IsTrue(double.IsFinite(animation.Length));
        Assert.AreEqual(2 / 60.0 + AnimationFrame.MaxFade, animation.Length, 1e-6);
        for (double t = -3; t < 40; t += 0.37) animation.Render(new Frame(), t);
    }

    [TestMethod]
    public void AnEmptyOrNullAnimationDrawsNothing()
    {
        var empty = new KeyAnimation { Name = "a", Frames = null! }.Compile();
        var frame = new Frame();
        frame.Fill(Red);
        empty.Render(frame, 1);
        Assert.AreEqual(0, empty.Count);
        Assert.AreEqual(Red, frame[0]);

        var effect = new AnimationEffect();
        var target = new Frame();
        effect.Render(target, new EffectContext(1, 1, 1 / 60.0, new EffectSettings(), null, []));
        foreach (int c in KeyGeometry.Cells) Assert.AreEqual(LightingRgb.Black, target[c]);
    }

    [TestMethod]
    public void UnknownKeysAndBadColoursAreSkipped()
    {
        var frame = new AnimationFrame { Keys = new() { ["W"] = "FF0000", ["NoSuchKey"] = "00FF00", ["A"] = "not a colour" } };
        var cells = frame.ToCells();
        Assert.AreEqual(Red, cells[Cell("W")]);
        Assert.AreEqual(LightingRgb.Black, cells[Cell("A")]);
        Assert.HasCount(Frame.CellCount, cells);
    }

    [TestMethod]
    public void FramesStoreOnlyLitKeysAndRoundTrip()
    {
        var cells = new LightingRgb[Frame.CellCount];
        cells[Cell("Space")] = Blue;
        cells[Cell("Esc")] = Red;
        var frame = AnimationFrame.FromCells(cells, hold: 0.25, fade: 0.1);

        Assert.HasCount(2, frame.Keys);
        Assert.AreEqual("0000FF", frame.Keys["Space"]);
        CollectionAssert.AreEqual(cells, frame.ToCells());
    }

    [TestMethod]
    public void TheStoreSavesListsLoadsAndDeletes()
    {
        var folder = Path.Combine(Path.GetTempPath(), "preysense-lighting-tests", Guid.NewGuid().ToString("N"));
        try
        {
            var animation = new KeyAnimation { Name = "Wave: left/right", Frames = [Paint("W", Red, 0.3, 0.2), Paint("A", Blue)] };
            AnimationStore.Save(animation, folder);

            CollectionAssert.AreEqual(new[] { "Wave: left/right" }, AnimationStore.List(folder).ToArray());
            var loaded = AnimationStore.Load("Wave: left/right", folder)!;
            Assert.HasCount(2, loaded.Frames);
            Assert.AreEqual(0.3, loaded.Frames[0].Hold);
            Assert.AreEqual(0.2, loaded.Frames[0].Fade);
            Assert.AreEqual("0000FF", loaded.Frames[1].Keys["A"]);
            Assert.IsEmpty(Directory.GetFiles(folder, "*.tmp"));

            AnimationStore.Delete("Wave: left/right", folder);
            Assert.IsEmpty(AnimationStore.List(folder));
            Assert.IsNull(AnimationStore.Load("Wave: left/right", folder));
        }
        finally
        {
            if (Directory.Exists(folder)) Directory.Delete(folder, recursive: true);
        }
    }

    [TestMethod]
    public void ABrokenFileLoadsAsNothing()
    {
        var folder = Path.Combine(Path.GetTempPath(), "preysense-lighting-tests", Guid.NewGuid().ToString("N"));
        try
        {
            Directory.CreateDirectory(folder);
            File.WriteAllText(Path.Combine(folder, "bad.json"), "{ \"Name\": \"bad\", \"Frames\": [ { \"Hold\": \"soon\" } ] }");
            Assert.IsNull(AnimationStore.Load("bad", folder));
            Assert.IsEmpty(AnimationStore.List(folder));
        }
        finally
        {
            if (Directory.Exists(folder)) Directory.Delete(folder, recursive: true);
        }
    }

    [TestMethod]
    [DataRow("Q", KeyShift.Direction.Right, "W")]
    [DataRow("W", KeyShift.Direction.Left, "Q")]
    [DataRow("Alt", KeyShift.Direction.Right, "Space")]
    [DataRow("Space", KeyShift.Direction.Right, "AltGr")]
    [DataRow("Space", KeyShift.Direction.Left, "Alt")]
    [DataRow("1", KeyShift.Direction.Up, "F1")]
    [DataRow("Q", KeyShift.Direction.Down, "A")]
    [DataRow("RShift", KeyShift.Direction.Right, "Up")]
    public void ShiftingMovesAKeyToItsRealNeighbour(string from, KeyShift.Direction direction, string to) =>
        Assert.AreEqual(Cell(to), KeyShift.Target(Cell(from), direction));

    [TestMethod]
    [DataRow("Esc", KeyShift.Direction.Left)]
    [DataRow("F5", KeyShift.Direction.Up)]
    [DataRow("Space", KeyShift.Direction.Down)]
    [DataRow("Num+", KeyShift.Direction.Right)]
    public void KeysAtTheEdgeFallOff(string from, KeyShift.Direction direction)
    {
        Assert.AreEqual(-1, KeyShift.Target(Cell(from), direction));
        var cells = new LightingRgb[Frame.CellCount];
        cells[Cell(from)] = Red;
        foreach (var c in KeyShift.Shift(cells, direction)) Assert.AreEqual(LightingRgb.Black, c);
    }

    [TestMethod]
    public void EveryKeyMovesSomewhereOrOffAndNeverOntoItself()
    {
        var validCells = KeyMap.Keys.Select(k => k.Cell).ToHashSet();
        foreach (var direction in Enum.GetValues<KeyShift.Direction>())
            foreach (var key in KeyMap.Keys)
            {
                int target = KeyShift.Target(key.Cell, direction);
                Assert.AreNotEqual(key.Cell, target);
                if (target >= 0) Assert.Contains(target, validCells);
            }
    }

    [TestMethod]
    public void WhereTwoKeysLandOnOneTheBrighterWins()
    {
        var (direction, pair) = Enum.GetValues<KeyShift.Direction>()
            .SelectMany(d => KeyMap.Keys.GroupBy(k => KeyShift.Target(k.Cell, d)).Where(g => g.Key >= 0 && g.Count() > 1).Select(g => (d, g.ToList())))
            .First();
        int target = KeyShift.Target(pair[0].Cell, direction);
        var cells = new LightingRgb[Frame.CellCount];
        cells[pair[0].Cell] = new LightingRgb(40, 0, 0);
        cells[pair[1].Cell] = Red;
        Assert.AreEqual(Red, KeyShift.Shift(cells, direction)[target]);
    }

    [TestMethod]
    public void TheEffectShowsAPinnedFrameAndPlaysFromTheStartWhenAsked()
    {
        var animation = new KeyAnimation { Name = "a", Frames = [Paint("W", Red), Paint("W", Blue)] }.Compile();
        var effect = new AnimationEffect();
        var settings = new EffectSettings();
        LightingRgb Draw(double time)
        {
            var frame = new Frame();
            effect.Render(frame, new EffectContext(time, time, 1 / 60.0, settings, null, []));
            return frame[Cell("W")];
        }

        effect.Show(animation, pinnedFrame: 1);
        Assert.AreEqual(Blue, Draw(100.2));
        Assert.AreEqual(Blue, Draw(101.2));

        effect.Show(animation, fromStart: true);
        Assert.AreEqual(Red, Draw(50.0));
        Assert.AreEqual(Red, Draw(50.9));
        Assert.AreEqual(Blue, Draw(51.5));
    }

    [TestMethod]
    public void AProfileWhoseAnimationIsMissingShowsThePaintedKeys()
    {
        using var engine = new UnifiedLightingEngine();
        new Profile { Effect = "animation", Animation = "missing-" + Guid.NewGuid().ToString("N") }.ApplyTo(engine);
        Assert.AreSame(Effects.Painted, engine.Effect);
    }
}
