// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting;
using LightingRgb = PreySense.Lighting.Rgb;
using PreySense.Lighting.Audio;
using PreySense.Lighting.Layout;
using PreySense.Lighting.Profiles;

namespace PreySense.Tests.LightingEngine;

[TestClass]
public sealed class MusicAnimationTests
{
    const int SampleRate = 48000, Fps = 60;

    static readonly LightingRgb Red = new(255, 0, 0), Green = new(0, 255, 0), Blue = new(0, 0, 255);

    static int W => KeyMap.Find("W")!.Cell;

    sealed class FakeAudio : IAudioSpectrum
    {
        public float Bass { get; set; }
        public float Level { get; set; }
        public float Volume => Level;
        public int Analyses { get; private set; }

        public float[] GetBands(int count)
        {
            Analyses++;
            return new float[count];
        }

        public void CopyBands(Span<float> destination) => Analyses++;

        public void Dispose() { }
    }

    static CompiledAnimation Three(MusicReaction music, double hold = 1, double fade = 0)
    {
        LightingRgb[] Cells(LightingRgb color)
        {
            var cells = new LightingRgb[Frame.CellCount];
            cells[W] = color;
            return cells;
        }
        return new CompiledAnimation("a", [(Cells(Red), hold, fade), (Cells(Green), hold, fade), (Cells(Blue), hold, fade)], music);
    }

    sealed class Player(AnimationEffect effect, IAudioSpectrum? audio)
    {
        readonly EffectSettings settings = new();
        double time = 10;

        public LightingRgb Step(int frames = 1)
        {
            var frame = new Frame();
            for (int i = 0; i < frames; i++)
            {
                time += 1.0 / Fps;
                frame.Fill(LightingRgb.Black);
                effect.Render(frame, new EffectContext(time, time, 1.0 / Fps, settings, audio, []));
            }
            return frame[W];
        }
    }

    static float[] Music(double seconds, double beatsPerMinute, bool drone = false)
    {
        var samples = new float[(int)(seconds * SampleRate)];
        double beat = 60 / beatsPerMinute;
        for (int i = 0; i < samples.Length; i++)
        {
            double t = i / (double)SampleRate;
            double sinceKick = t % beat;
            double kick = Math.Exp(-sinceKick / 0.06) * Math.Sin(2 * Math.PI * (55 + 60 * Math.Exp(-sinceKick / 0.03)) * sinceKick);
            double pad = 0.25 * Math.Sin(2 * Math.PI * 440 * t) + 0.15 * Math.Sin(2 * Math.PI * 1320 * t);
            double bass = drone ? 0.35 * Math.Sin(2 * Math.PI * 82 * t) : 0;
            samples[i] = (float)(0.8 * kick + pad + bass);
        }
        return samples;
    }

    static int CountBeats(float[] samples, double skipSeconds = 0)
    {
        var analyzer = new SpectrumAnalyzer(SampleRate);
        var detector = new BeatDetector();
        int perFrame = SampleRate / Fps, beats = 0;
        for (int at = 0; at + perFrame <= samples.Length; at += perFrame)
        {
            analyzer.Add(samples.AsSpan(at, perFrame));
            analyzer.GetBands(16);
            if (detector.Update(analyzer.Bass, 1.0 / Fps) && at >= skipSeconds * SampleRate) beats++;
        }
        return beats;
    }

    [TestMethod]
    [DataRow(90)]
    [DataRow(120)]
    [DataRow(128)]
    [DataRow(174)]
    public void ABassDrumGivesOneBeatPerHit(double beatsPerMinute)
    {
        const double seconds = 12, skip = 2;
        int expected = (int)Math.Round((seconds - skip) * beatsPerMinute / 60);
        Assert.IsInRange(expected - 1, expected + 1, CountBeats(Music(seconds, beatsPerMinute), skip));
    }

    [TestMethod]
    public void TheDrumIsStillFoundOverABassNoteThatNeverStops() =>
        Assert.IsInRange(19, 21, CountBeats(Music(12, 120, drone: true), skipSeconds: 2));

    [TestMethod]
    public void AbsoluteOutputVolumeFollowsSampleAmplitude()
    {
        static float Measure(float amplitude)
        {
            var analyzer = new SpectrumAnalyzer(SampleRate);
            var samples = Enumerable.Range(0, 2048)
                .Select(i => (float)(amplitude * Math.Sin(2 * Math.PI * 440 * i / SampleRate)))
                .ToArray();
            analyzer.Add(samples);
            analyzer.GetBands(16);
            return analyzer.Volume;
        }

        float whisper = Measure(0.01f);
        float louder = Measure(0.2f);
        Assert.IsInRange(0.01f, 0.02f, whisper);
        Assert.IsInRange(0.25f, 0.30f, louder);
        Assert.IsGreaterThan(whisper * 15, louder);
    }

    static float[] Band(double seconds, double beatsPerMinute, bool drumOnEveryBeat)
    {
        var samples = new float[(int)(seconds * SampleRate)];
        var random = new Random(7);
        double beat = 60 / beatsPerMinute;
        double[] bassNotes = [55, 65.4, 49, 73.4];
        for (int i = 0; i < samples.Length; i++)
        {
            double t = i / (double)SampleRate;
            int beatIndex = (int)(t / beat);
            double sinceBeat = t - beatIndex * beat, sinceHalf = t % (beat / 2);
            bool kickHere = drumOnEveryBeat || beatIndex % 2 == 0;
            double kick = kickHere ? Math.Exp(-sinceBeat / 0.06) * Math.Sin(2 * Math.PI * (55 + 60 * Math.Exp(-sinceBeat / 0.03)) * sinceBeat) : 0;
            double noise = random.NextDouble() * 2 - 1;
            double snare = beatIndex % 2 == 1 ? 0.5 * Math.Exp(-sinceBeat / 0.05) * (0.7 * noise + 0.3 * Math.Sin(2 * Math.PI * 190 * sinceBeat)) : 0;
            double hat = 0.15 * Math.Exp(-sinceHalf / 0.015) * noise;
            double bass = 0.3 * Math.Sin(2 * Math.PI * bassNotes[beatIndex / 4 % bassNotes.Length] * t);
            double chords = 0.2 * Math.Sin(2 * Math.PI * 220 * t) + 0.15 * Math.Sin(2 * Math.PI * 277 * t) + 0.15 * Math.Sin(2 * Math.PI * 330 * t);
            samples[i] = (float)(0.8 * kick + snare + hat + bass + chords);
        }
        return samples;
    }

    [TestMethod]
    [DataRow(100, true)]
    [DataRow(126, true)]
    [DataRow(100, false)]
    [DataRow(140, false)]
    public void InAFullerMixTheBeatsFollowTheBassDrum(double beatsPerMinute, bool drumOnEveryBeat)
    {
        const double seconds = 14, skip = 2;
        double drums = (seconds - skip) * beatsPerMinute / 60 / (drumOnEveryBeat ? 1 : 2);
        Assert.IsInRange((int)(drums * 0.85), (int)Math.Ceiling(drums * 1.15), CountBeats(Band(seconds, beatsPerMinute, drumOnEveryBeat), skip));
    }

    [TestMethod]
    public void SilenceAndASteadyNoteGiveNoBeats()
    {
        Assert.AreEqual(0, CountBeats(new float[SampleRate * 5]));

        var steady = new float[SampleRate * 8];
        for (int i = 0; i < steady.Length; i++) steady[i] = (float)(0.5 * Math.Sin(2 * Math.PI * 80 * i / SampleRate));
        Assert.AreEqual(0, CountBeats(steady, skipSeconds: 1));
    }

    [TestMethod]
    public void ALongLoudStretchIsOneBeatAndBeatsCannotComeFasterThanTheLimit()
    {
        var detector = new BeatDetector();
        int beats = 0;
        for (int i = 0; i < Fps * 3; i++) if (detector.Update(0.9, 1.0 / Fps)) beats++;
        Assert.AreEqual(1, beats);

        detector.Reset();
        beats = 0;
        for (int i = 0; i < Fps * 2; i++) if (detector.Update(i % 2 == 0 ? 1 : 0, 1.0 / Fps)) beats++;
        Assert.IsInRange(1, (int)(2 / BeatDetector.MinGapSeconds) + 1, beats);

        Assert.IsFalse(detector.Update(double.NaN, 1.0 / Fps));
        Assert.IsFalse(detector.Update(1, -1));
    }

    [TestMethod]
    public void OnTheBeatEachBeatMovesOneFrameAndNothingMovesInBetween()
    {
        var effect = new AnimationEffect();
        var audio = new FakeAudio();
        var player = new Player(effect, audio);
        effect.Show(Three(MusicReaction.Beat, hold: 0.1), fromStart: true);

        Assert.AreEqual(Red, player.Step());
        Assert.AreEqual(Red, player.Step(Fps * 3));

        LightingRgb Hit()
        {
            audio.Bass = 1;
            var color = player.Step();
            audio.Bass = 0;
            player.Step(Fps / 2);
            return color;
        }
        Assert.AreEqual(Green, Hit());
        Assert.AreEqual(Blue, Hit());
        Assert.AreEqual(Red, Hit());
        Assert.IsGreaterThan(Fps, audio.Analyses);
    }

    [TestMethod]
    public void OnTheBeatAFadeBlendsFromWhatTheKeysShow()
    {
        var effect = new AnimationEffect();
        var audio = new FakeAudio();
        var player = new Player(effect, audio);
        effect.Show(Three(MusicReaction.Beat, fade: 0.5), fromStart: true);
        Assert.AreEqual(Red, player.Step(10));

        audio.Bass = 1;
        player.Step();
        audio.Bass = 0;
        var halfway = player.Step(Fps / 4);
        Assert.IsInRange(100, 155, halfway.R);
        Assert.IsInRange(100, 155, halfway.G);
        Assert.AreEqual(Green, player.Step(Fps / 2));
    }

    [TestMethod]
    public void FasterWhenLouderCoversMoreOfTheLoopWithLoudMusic()
    {
        int Changes(float level)
        {
            var effect = new AnimationEffect();
            var player = new Player(effect, new FakeAudio { Level = level });
            effect.Show(Three(MusicReaction.Speed, hold: 0.5), fromStart: true);
            int changes = 0;
            var last = player.Step();
            for (int i = 0; i < Fps * 4; i++)
            {
                var now = player.Step();
                if (now != last) changes++;
                last = now;
            }
            return changes;
        }

        int quiet = Changes(0), loud = Changes(1);
        Assert.IsInRange(1, 3, quiet);
        Assert.IsInRange(17, 20, loud);
    }

    [TestMethod]
    public void PulseKeepsItsOwnTimesAndDimsWithoutBass()
    {
        var effect = new AnimationEffect();
        var audio = new FakeAudio { Bass = 1 };
        var player = new Player(effect, audio);
        effect.Show(Three(MusicReaction.Pulse), fromStart: true);

        Assert.AreEqual(Red, player.Step(Fps / 2));
        audio.Bass = 0;
        var dim = player.Step();
        Assert.IsInRange(45, 56, dim.R);
        Assert.AreEqual(0, dim.G);
        audio.Bass = 1;
        Assert.AreEqual(Green, player.Step(Fps));
    }

    [TestMethod]
    public void WithoutAudioAMusicAnimationPlaysAtItsOwnTimes()
    {
        foreach (var music in Enum.GetValues<MusicReaction>())
        {
            var effect = new AnimationEffect();
            var player = new Player(effect, audio: null);
            effect.Show(Three(music), fromStart: true);
            Assert.AreEqual(Red, player.Step(Fps / 2));
            Assert.AreEqual(Green, player.Step(Fps));
            Assert.AreEqual(Blue, player.Step(Fps));
        }
    }

    [TestMethod]
    public void AFrameBeingEditedStaysStillAndAsksForNoAudio()
    {
        var effect = new AnimationEffect();
        var audio = new FakeAudio { Bass = 1, Level = 1 };
        var player = new Player(effect, audio);
        effect.Show(Three(MusicReaction.Beat), pinnedFrame: 2);
        Assert.AreEqual(Blue, player.Step(Fps));
        Assert.AreEqual(0, audio.Analyses);
        Assert.IsFalse(effect.UsesAudio);
    }

    [TestMethod]
    public void AShorterAnimationSwappedInMidPlayKeepsPlaying()
    {
        var effect = new AnimationEffect();
        var audio = new FakeAudio();
        var player = new Player(effect, audio);
        effect.Show(Three(MusicReaction.Beat), fromStart: true);
        for (int i = 0; i < 2; i++) { audio.Bass = 1; player.Step(); audio.Bass = 0; player.Step(Fps / 2); }

        var cells = new LightingRgb[Frame.CellCount];
        cells[W] = Red;
        effect.Show(new CompiledAnimation("a", [(cells, 1, 0)], MusicReaction.Beat));
        Assert.AreEqual(Red, player.Step(5));
    }

    [TestMethod]
    public void TheEffectNeedsAudioOnlyWhileItsAnimationFollowsTheMusic()
    {
        var effect = new AnimationEffect();
        Assert.IsFalse(effect.UsesAudio);
        effect.Show(Three(MusicReaction.None));
        Assert.IsFalse(effect.UsesAudio);
        effect.Show(Three(MusicReaction.Pulse));
        Assert.IsTrue(effect.UsesAudio);
        effect.Show(null);
        Assert.IsFalse(effect.UsesAudio);
    }

    [TestMethod]
    [DataRow("beat", MusicReaction.Beat)]
    [DataRow(" Speed ", MusicReaction.Speed)]
    [DataRow("PULSE", MusicReaction.Pulse)]
    [DataRow("disco", MusicReaction.None)]
    [DataRow("", MusicReaction.None)]
    [DataRow(null, MusicReaction.None)]
    public void TheWordInAFileIsReadLeniently(string? text, MusicReaction expected)
    {
        Assert.AreEqual(expected, MusicReactions.Parse(text));
        Assert.AreEqual(expected, new KeyAnimation { Name = "a", Frames = [new AnimationFrame()], Music = text }.Compile().Music);
    }

    [TestMethod]
    public void TheReactionIsSavedWithTheAnimationAndLeftOutWhenThereIsNone()
    {
        var folder = Path.Combine(Path.GetTempPath(), "preysense-lighting-tests", Guid.NewGuid().ToString("N"));
        try
        {
            var frames = new[] { new AnimationFrame { Keys = new() { ["W"] = "FF0000" } } };
            AnimationStore.Save(new KeyAnimation { Name = "Thump", Frames = frames, Music = MusicReactions.ToText(MusicReaction.Beat) }, folder);
            AnimationStore.Save(new KeyAnimation { Name = "Plain", Frames = frames }, folder);

            Assert.AreEqual("beat", AnimationStore.Load("Thump", folder)!.Music);
            Assert.AreEqual(MusicReaction.Beat, AnimationStore.Load("Thump", folder)!.Compile().Music);
            Assert.IsNull(AnimationStore.Load("Plain", folder)!.Music);
            Assert.IsFalse(File.ReadAllText(Path.Combine(folder, "Plain.json")).Contains("Music", StringComparison.Ordinal));

            var shared = Path.Combine(folder, "shared");
            Directory.CreateDirectory(shared);
            var odd = Path.Combine(shared, "odd.json");
            File.WriteAllText(odd, """{ "Name": "Odd", "Music": "run a program", "Frames": [ { "Keys": { "W": "FF0000" } } ] }""");
            Assert.IsNull(AnimationStore.Import(odd, folder).Music);
            var good = Path.Combine(shared, "good.json");
            AnimationStore.Export(new KeyAnimation { Name = "Good", Frames = frames, Music = "Pulse" }, good);
            Assert.AreEqual("pulse", AnimationStore.Import(good, folder).Music);
        }
        finally
        {
            if (Directory.Exists(folder)) Directory.Delete(folder, recursive: true);
        }
    }
}
