// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using PreySense.Lighting;
using LightingRgb = PreySense.Lighting.Rgb;
using PreySense.Lighting.Audio;
using PreySense.Lighting.Engine;
using PreySense.Lighting.Input;
using PreySense.Lighting.Layout;
using PreySense.Lighting.Profiles;

namespace PreySense.Tests.LightingEngine;

[TestClass]
[DoNotParallelize]
public sealed class UnifiedLightingEngineTests
{
    sealed class FakeSink(string deviceId, LightingSinkKind kind, int ledCount, int maxFps, bool supportsHw = true)
        : ILightingTransportSink
    {
        readonly object _lock = new();
        public string DeviceId => deviceId;
        public LightingSinkKind Kind => kind;
        public int LedCount => ledCount;
        public int MaxTargetFps => maxFps;
        public bool SupportsHardwareEffects => supportsHw;

        public int FrameCalls { get; private set; }
        public int StaticCalls { get; private set; }
        public int HardwareCalls { get; private set; }
        public int LastBrightness { get; private set; } = -1;
        public LightingRgb[]? LastFrame { get; private set; }
        public IReadOnlyList<LightingRgb>? LastStaticColors { get; private set; }
        public (int ModeId, LightingRgb Color, int Speed, int Brightness, int Direction, bool RandomColors)? LastHardware { get; private set; }
        public int SimulatedDelayMs { get; set; }
        public ManualResetEventSlim? BlockGate { get; set; }
        public ManualResetEventSlim? EnteredWrite { get; set; }
        public Func<bool>? ApplyFrameResult { get; set; }
        public Func<bool>? ApplyStaticResult { get; set; }

        public bool ApplyFrame(ReadOnlySpan<LightingRgb> frameCells, int brightnessPercent)
        {
            EnteredWrite?.Set();
            BlockGate?.Wait(2000);
            if (SimulatedDelayMs > 0) Thread.Sleep(SimulatedDelayMs);
            lock (_lock)
            {
                FrameCalls++;
                LastBrightness = brightnessPercent;
                LastFrame = frameCells.ToArray();
            }
            return ApplyFrameResult?.Invoke() ?? true;
        }

        public bool ApplyStatic(IReadOnlyList<LightingRgb> ledColors, int brightnessPercent)
        {
            lock (_lock)
            {
                StaticCalls++;
                LastBrightness = brightnessPercent;
                LastStaticColors = ledColors.ToArray();
            }
            return ApplyStaticResult?.Invoke() ?? true;
        }

        public bool ApplyHardwareEffect(int modeId, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors)
        {
            lock (_lock)
            {
                HardwareCalls++;
                LastBrightness = brightnessPercent;
                LastHardware = (modeId, color, speedPercent, brightnessPercent, direction, randomColors);
            }
            return true;
        }
    }

    sealed class ScreenSource : IScreenCapture
    {
        public int Calls, Releases;
        public bool Fail, Still;

        public bool TrySample(int[] pixels)
        {
            Calls++;
            if (Fail) throw new InvalidOperationException("display changed");
            if (Still) return false;
            Array.Fill(pixels, 0x2378df);
            return true;
        }

        public void Dispose() => Releases++;
    }

    [TestMethod]
    public void ScreenMirrorSharesOneCaptureAndReleasesItWhenOutputIsInactive()
    {
        var source = new ScreenSource();
        using var engine = new UnifiedLightingEngine(clockSeconds: () => 0)
        {
            ScreenCaptureFactory = () => source,
            DispatchSynchronously = true,
            Effect = new ZoneScreenMirrorEffect()
        };
        engine.SetLivePreviewDemand(this, true);
        engine.StepOnce(0);
        var sink = new FakeSink("zones", LightingSinkKind.ZoneKeyboard, 4, 10);
        engine.OutputEnabled = false;
        engine.AddSink(sink);
        engine.StepOnce(0.2);
        Assert.AreEqual(0, source.Calls);
        engine.OutputEnabled = true;
        Assert.AreEqual(10, engine.EffectiveRenderFps);
        engine.StepOnce(0.2);
        Assert.AreEqual(new LightingRgb(35, 120, 223), sink.LastFrame![KeyMap.Find("Esc")!.Cell]);

        var second = new FakeSink("sync", LightingSinkKind.LightBar, 4, 60);
        engine.AddSink(second);
        Assert.AreEqual(15, engine.EffectiveRenderFps);
        for (int i = 0; i < 60; i++) engine.StepOnce(1.0 / 60);
        Assert.AreEqual(15, source.Calls);
        Assert.AreEqual(1, second.FrameCalls, "Identical frames should not resend.");
        source.Still = true;
        engine.StepOnce(0.7);
        Assert.AreEqual(5, engine.EffectiveRenderFps);
        source.Still = false;
        engine.StepOnce(0.2);
        Assert.AreEqual(15, engine.EffectiveRenderFps);
        int before = source.Calls;
        engine.SetDisplayOff(true);
        engine.StepOnce(0.3);
        engine.SetDisplayOff(false);
        engine.BrightnessPercent = 0;
        engine.StepOnce(0.3);
        Assert.AreEqual(before, source.Calls);
        Assert.AreEqual(1, source.Releases);
        engine.BrightnessPercent = 100;
        engine.StepOnce(0.3);
        engine.IsIdleDimmed = true;
        engine.StepOnce(0.3);
        Assert.AreEqual(2, source.Releases);
        engine.IsIdleDimmed = false;
        engine.StepOnce(0.3);
        engine.Effect = Effects.Static;
        engine.StepOnce(0.3);
        Assert.AreEqual(3, source.Releases);
        Assert.AreEqual(before + 2, source.Calls);
    }

    [TestMethod]
    public void ScreenMirrorBlanksOnAccessLossThenRetriesWithoutStaleColors()
    {
        var source = new ScreenSource();
        using var engine = new UnifiedLightingEngine(clockSeconds: () => 0)
        {
            ScreenCaptureFactory = () => source,
            DispatchSynchronously = true,
            Effect = new ScreenMirrorEffect()
        };
        var sink = new FakeSink("keys", LightingSinkKind.PerKeyKeyboard, 128, 60);
        engine.AddSink(sink);
        engine.StepOnce(0);
        foreach (int cell in KeyGeometry.Cells)
            Assert.AreEqual(new LightingRgb(35, 120, 223), sink.LastFrame![cell]);
        source.Fail = true;
        engine.StepOnce(0.2);
        Assert.AreEqual(1, source.Releases);
        Assert.IsTrue(sink.LastFrame!.All(c => c == LightingRgb.Black));
        source.Fail = false;
        engine.StepOnce(2.8);
        Assert.AreEqual(2, source.Calls);
        engine.StepOnce(0.3);
        Assert.AreEqual(3, source.Calls);
        Assert.AreEqual(new LightingRgb(35, 120, 223), sink.LastFrame![KeyMap.Find("Esc")!.Cell]);
        engine.Stop();
        Assert.AreEqual(2, source.Releases);
    }

    sealed class CountingAudio : IAudioSpectrum
    {
        public bool Disposed { get; private set; }
        public float Bass => 0.5f;
        public float Level => 0.5f;
        public float Volume => 0.5f;
        public float[] GetBands(int count) => new float[count];
        public void Dispose() => Disposed = true;
    }

    sealed class FakeKeySource : IKeyPressSource
    {
        public bool Disposed { get; private set; }
        public event Action<int>? CellPressed;
        public void Emit(int cell) => CellPressed?.Invoke(cell);
        public void Dispose() => Disposed = true;
    }

    [TestMethod]
    public void StaticAndHardwareAndIdleOffNeverRunContinuousLoop()
    {
        using var engine = new UnifiedLightingEngine();
        var sink = new FakeSink("usb:1", LightingSinkKind.PerKeyKeyboard, 128, 60);
        engine.AddSink(sink);
        engine.Effect = Effects.Static;

        engine.Start();
        Assert.IsTrue(SpinWait.SpinUntil(() => { engine.FlushSinks(50); return sink.FrameCalls >= 1; }, 1000));
        Thread.Sleep(120);
        Assert.IsFalse(engine.IsLoopActive);
        int staticCalls = sink.FrameCalls;
        Assert.AreEqual(1, staticCalls, "Static effect must render once and park with zero continuous ticks");

        // Switch to built-in hardware effect -> dispatches once and stays parked.
        engine.Effect = Effects.All.OfType<KeyboardEffect>().First(k => k.Effect == BuiltInEffect.Wave);
        Assert.IsTrue(SpinWait.SpinUntil(() => { engine.FlushSinks(50); return sink.HardwareCalls >= 1; }, 1000));
        Thread.Sleep(120);
        Assert.IsFalse(engine.IsLoopActive);
        Assert.AreEqual(1, sink.HardwareCalls);

        // Switch to animated effect -> continuous loop becomes active.
        engine.Effect = Effects.Find("rainbow")!;
        Assert.IsTrue(SpinWait.SpinUntil(() => engine.IsLoopActive && sink.FrameCalls > staticCalls + 2, 1000));

        // Idle dim -> sends black frame once and parks.
        engine.IsIdleDimmed = true;
        Assert.IsTrue(SpinWait.SpinUntil(() => !engine.IsLoopActive, 1000));
        engine.FlushSinks(500);
        int idleCount = sink.FrameCalls;
        Assert.AreEqual(0, sink.LastBrightness);
        Thread.Sleep(120);
        Assert.AreEqual(idleCount, sink.FrameCalls, "Idle-dimmed engine must not tick continuously");
    }

    [TestMethod]
    public void UnchangedFrameSuppressionSkipsIdenticalFramesUntilChanged()
    {
        double now = 1.0;
        using var engine = new UnifiedLightingEngine(clockSeconds: () => now) { DispatchSynchronously = true };
        var sink = new FakeSink("usb:1", LightingSinkKind.PerKeyKeyboard, 128, 60);
        engine.AddSink(sink);
        engine.Effect = Effects.Static;

        engine.StepOnce(0.016);
        now += 0.1;
        engine.StepOnce(0.016);
        now += 0.1;
        engine.StepOnce(0.016);
        Assert.AreEqual(1, sink.FrameCalls, "Identical static frames must be suppressed");

        engine.BrightnessPercent = 50;
        now += 0.1;
        engine.StepOnce(0.016);
        Assert.AreEqual(2, sink.FrameCalls);
        Assert.AreEqual(50, sink.LastBrightness);
    }

    [TestMethod]
    [DataRow(60, 10)]
    [DataRow(30, 10)]
    [DataRow(15, 10)]
    public void PerSinkRateLimitingRespectsMaxTargetFps(int fastFps, int slowFps)
    {
        double now = 10.0;
        using var engine = new UnifiedLightingEngine(clockSeconds: () => now) { DispatchSynchronously = true };
        var fastSink = new FakeSink("fast", LightingSinkKind.PerKeyKeyboard, 128, fastFps);
        var slowSink = new FakeSink("slow", LightingSinkKind.ZoneKeyboard, 4, slowFps);
        engine.AddSink(fastSink);
        engine.AddSink(slowSink);
        engine.Effect = Effects.Find("rainbow")!;

        // Simulate 0.5 seconds at 60 FPS (30 ticks, 1/60s apart).
        for (int i = 0; i < 30; i++)
        {
            now = 10.0 + i / 60.0;
            engine.StepOnce(1.0 / 60.0);
        }

        Assert.IsInRange((int)(fastFps * 0.45), (int)(fastFps * 0.55) + 1, fastSink.FrameCalls);
        Assert.IsInRange(4, 6, slowSink.FrameCalls);
    }

    [TestMethod]
    public void SlowSinkCoalescesOutdatedFramesWithoutBlockingFastSink()
    {
        using var engine = new UnifiedLightingEngine();
        using var gate = new ManualResetEventSlim(false);
        using var entered = new ManualResetEventSlim(false);

        var fastSink = new FakeSink("usb", LightingSinkKind.PerKeyKeyboard, 128, 60);
        var slowSink = new FakeSink("ec", LightingSinkKind.ZoneKeyboard, 4, 60) { BlockGate = gate, EnteredWrite = entered };
        engine.AddSink(fastSink);
        engine.AddSink(slowSink);

        var painted = Effects.Painted;
        painted.Fill(LightingRgb.Black);
        painted[KeyMap.Find("W")!.Cell] = new LightingRgb(10, 0, 0);
        engine.Effect = painted;

        // First frame enters slowSink and blocks on gate.
        engine.StepOnce(0.016);
        Assert.IsTrue(entered.Wait(1000));
        Assert.IsTrue(SpinWait.SpinUntil(() => fastSink.FrameCalls == 1, 1000));

        // While slowSink is still mid-write, produce 3 newer frames — all fastSink frames run immediately,
        // while slowSink coalesces them down to just the final frame!
        for (int i = 1; i <= 3; i++)
        {
            Thread.Sleep(30);
            painted[KeyMap.Find("W")!.Cell] = new LightingRgb((byte)(i * 60), 0, 0);
            engine.StepOnce(0.05);
            int expectedFastCalls = i + 1;
            Assert.IsTrue(SpinWait.SpinUntil(() => fastSink.FrameCalls == expectedFastCalls, 1000),
                $"fastSink stalled while slowSink was blocked (expected {expectedFastCalls}, got {fastSink.FrameCalls})");
        }

        // Release slowSink -> it receives the initial blocked frame + at most 1 coalesced latest frame (200, 0, 0).
        gate.Set();
        Assert.IsTrue(engine.FlushSinks(2000));
        Assert.AreEqual(2, slowSink.FrameCalls);
        Assert.AreEqual(new LightingRgb(180, 0, 0), slowSink.LastFrame![KeyMap.Find("W")!.Cell]);
    }

    [TestMethod]
    public void LazyAudioCaptureStartsOnlyWhenNeededAndDisposesImmediately()
    {
        int created = 0;
        CountingAudio? currentAudio = null;
        using var engine = new UnifiedLightingEngine(audioFactory: () =>
        {
            created++;
            currentAudio = new CountingAudio();
            return currentAudio;
        }) { DispatchSynchronously = true };

        engine.Effect = Effects.Static;
        engine.StepOnce(0.016);
        Assert.AreEqual(0, created);
        Assert.IsFalse(engine.HasActiveAudioCapture);

        // Switch to music effect -> audio capture starts lazily.
        engine.Effect = Effects.Find("spectrum")!;
        Assert.AreEqual(1, created);
        Assert.IsTrue(engine.HasActiveAudioCapture);
        Assert.IsFalse(currentAudio!.Disposed);

        // OverrideAudio (e.g. DemoAudio preview) disposes real loopback immediately.
        var demo = new DemoAudio();
        engine.OverrideAudio = demo;
        Assert.IsFalse(engine.HasActiveAudioCapture);
        Assert.IsTrue(currentAudio.Disposed);

        // Clear OverrideAudio -> restarts loopback while still on music effect.
        engine.OverrideAudio = null;
        Assert.AreEqual(2, created);
        Assert.IsTrue(engine.HasActiveAudioCapture);

        // Switch to AnimationEffect with Beat music reaction -> keeps audio; pinning frame disposes it.
        var anim = new KeyAnimation
        {
            Name = "beat",
            Music = "beat",
            Frames = [new AnimationFrame { Keys = new() { ["W"] = "FF0000" } }],
        }.Compile();
        Effects.Animation.Show(anim, pinnedFrame: -1);
        engine.Effect = Effects.Animation;
        Assert.IsTrue(engine.HasActiveAudioCapture);

        Effects.Animation.Show(anim, pinnedFrame: 0);
        engine.NotifyEffectContentChanged();
        Assert.IsFalse(engine.HasActiveAudioCapture);
        Assert.IsTrue(currentAudio.Disposed);
    }

    [TestMethod]
    public void WakeRebindsTypingInputWithoutChangingTheOverlayOrBindingStaticEffects()
    {
        var sources = new List<FakeKeySource>();
        using var engine = new UnifiedLightingEngine(keySourceFactory: () =>
        {
            var source = new FakeKeySource();
            sources.Add(source);
            return source;
        });
        engine.Effect = Effects.Static;
        engine.RefreshKeySourceAfterWake();
        Assert.IsEmpty(sources);
        var overlay = new RainbowKeysEffect();
        engine.Overlay = overlay;
        engine.RefreshKeySourceAfterWake();
        Assert.HasCount(2, sources);
        Assert.IsTrue(sources[0].Disposed);
        Assert.IsFalse(sources[1].Disposed);
        Assert.AreSame(overlay, engine.Overlay);
        Assert.IsTrue(engine.HasActiveKeySource);
        engine.IsIdleDimmed = true;
        engine.RefreshKeySourceAfterWake();
        Assert.HasCount(2, sources);
        Assert.IsFalse(engine.HasActiveKeySource);
    }

    [TestMethod]
    public void LazyKeySourceBindsOnlyWhenEffectOrOverlayUsesKeysAndDisposesImmediately()
    {
        int created = 0;
        FakeKeySource? currentSource = null;
        using var engine = new UnifiedLightingEngine(keySourceFactory: () =>
        {
            created++;
            currentSource = new FakeKeySource();
            return currentSource;
        }) { DispatchSynchronously = true };

        engine.Effect = Effects.Static;
        engine.StepOnce(0.016);
        Assert.AreEqual(0, created);
        Assert.IsFalse(engine.HasActiveKeySource);

        // Add typing overlay onto Static -> key source binds lazily.
        engine.Overlay = Effects.Find("ripple")!;
        Assert.AreEqual(1, created);
        Assert.IsTrue(engine.HasActiveKeySource);
        Assert.IsFalse(currentSource!.Disposed);

        // Emit keypress through source -> reactive overlay lights keys.
        currentSource.Emit(KeyMap.Find("G")!.Cell);
        engine.StepOnce(0.016);
        var preview = new Frame();
        engine.CopyLatestFrame(preview);
        Assert.AreNotEqual(LightingRgb.Black, preview[KeyMap.Find("G")!.Cell]);

        // Idle dim -> unbinds & disposes key source.
        engine.IsIdleDimmed = true;
        Assert.IsFalse(engine.HasActiveKeySource);
        Assert.IsTrue(currentSource.Disposed);

        // Un-dim with overlay cleared -> stays unbound.
        engine.Overlay = null;
        engine.IsIdleDimmed = false;
        Assert.AreEqual(1, created);
        Assert.IsFalse(engine.HasActiveKeySource);
    }

    [TestMethod]
    public void MultiSinkSynchronizationSupportsSyncedAndIndependentTargetsAndFrameProjection()
    {
        double now = 1.0;
        using var engine = new UnifiedLightingEngine(clockSeconds: () => now) { DispatchSynchronously = true };
        var usb = new FakeSink("usb", LightingSinkKind.PerKeyKeyboard, 128, 60);
        var bar = new FakeSink("bar", LightingSinkKind.LightBar, 3, 30);
        var logo = new FakeSink("logo", LightingSinkKind.CoverLogo, 1, 30);
        var modeKey = new FakeSink("mode", LightingSinkKind.ModeKey, 1, 30);

        engine.AddSink(usb);
        engine.AddSink(bar, new LightingSinkConfig { SyncMode = LightingSinkSyncMode.SyncWithKeyboard, BrightnessPercent = 75 });
        engine.AddSink(logo, new LightingSinkConfig { SyncMode = LightingSinkSyncMode.IndependentStatic, StaticColor = new LightingRgb(255, 100, 0), BrightnessPercent = 40 });
        engine.AddSink(modeKey, new LightingSinkConfig { SyncMode = LightingSinkSyncMode.Off });

        engine.UpdateSettings(s => s.Color = new LightingRgb(0, 200, 255));
        engine.BrightnessPercent = 90;
        engine.Effect = Effects.Static;

        engine.StepOnce(0.016);

        Assert.AreEqual(1, usb.FrameCalls);
        Assert.AreEqual(90, usb.LastBrightness);
        Assert.AreEqual(1, bar.FrameCalls);
        Assert.AreEqual(75, bar.LastBrightness);
        Assert.AreEqual(1, logo.StaticCalls);
        Assert.AreEqual(40, logo.LastBrightness);
        Assert.AreEqual(new LightingRgb(255, 100, 0), logo.LastStaticColors![0]);
        Assert.AreEqual(1, modeKey.StaticCalls);
        Assert.AreEqual(0, modeKey.LastBrightness);

        // Verify FrameProjection onto 3-LED lightbar and 1-LED logo.
        var barLeds = new LightingRgb[3];
        FrameProjection.ProjectToLeds(usb.LastFrame!, LightingSinkKind.LightBar, barLeds);
        foreach (var led in barLeds) Assert.AreEqual(new LightingRgb(0, 200, 255), led);

        var logoLed = new LightingRgb[1];
        FrameProjection.ProjectToLeds(usb.LastFrame!, LightingSinkKind.CoverLogo, logoLed);
        Assert.AreEqual(new LightingRgb(0, 200, 255), logoLed[0]);
    }

    [TestMethod]
    public void OutputDisabledUpdatesPreviewWithoutTouchingHardwareSinks()
    {
        using var engine = new UnifiedLightingEngine { DispatchSynchronously = true, OutputEnabled = false };
        var usb = new FakeSink("usb", LightingSinkKind.PerKeyKeyboard, 128, 60);
        engine.AddSink(usb);
        engine.UpdateSettings(s => s.Color = new LightingRgb(12, 34, 56));
        engine.Effect = Effects.Static;

        int renderedCount = 0;
        engine.FrameRendered += () => renderedCount++;
        engine.StepOnce(0.016);

        Assert.AreEqual(1, renderedCount);
        Assert.AreEqual(0, usb.FrameCalls);
        var frame = new Frame();
        engine.CopyLatestFrame(frame);
        Assert.AreEqual(new LightingRgb(12, 34, 56), frame[KeyMap.Find("W")!.Cell]);
    }

    [TestMethod]
    public void ProfileCaptureAndStoreUseExplicitFolderWithoutTouchingRaptorSenseAppData()
    {
        var tempRoot = Path.Combine(Path.GetTempPath(), "preysense-lighting-tests", Guid.NewGuid().ToString("N"));
        try
        {
            var profilesDir = Path.Combine(tempRoot, "profiles");
            using var engine = new UnifiedLightingEngine { DispatchSynchronously = true };
            Effects.Painted.Fill(LightingRgb.Black);
            Effects.Painted[KeyMap.Find("Esc")!.Cell] = new LightingRgb(255, 10, 20);
            engine.UpdateSettings(s => { s.Color = new LightingRgb(10, 20, 30); s.Color2 = new LightingRgb(40, 50, 60); s.Speed = 1.5; s.AutoColor = true; });
            engine.BrightnessPercent = 65;
            engine.Effect = Effects.Find("rainbow")!;
            engine.Overlay = Effects.Find("ripple")!;

            var profile = Profile.Capture("Gaming", engine);
            ProfileStore.Save(profile, profilesDir);
            ProfileStore.SaveSwatches(["00AEC7", "FF0080"], tempRoot);
            ProfileStore.SaveLast(profile, tempRoot);

            CollectionAssert.AreEqual(new[] { "Gaming" }, ProfileStore.List(profilesDir).ToArray());
            CollectionAssert.AreEqual(new[] { "00AEC7", "FF0080" }, ProfileStore.LoadSwatches(tempRoot).ToArray());
            var last = ProfileStore.LoadLast(tempRoot)!;
            Assert.AreEqual("rainbow", last.Effect);
            Assert.AreEqual("ripple", last.Overlay);
            Assert.AreEqual(65, last.Brightness);

            using var restored = new UnifiedLightingEngine { DispatchSynchronously = true };
            ProfileStore.Load("Gaming", profilesDir)!.ApplyTo(restored);
            Assert.AreEqual("rainbow", restored.Effect.Id);
            Assert.AreEqual("ripple", restored.Overlay?.Id);
            Assert.AreEqual(65, restored.BrightnessPercent);
            Assert.IsTrue(restored.Settings.AutoColor);
            Assert.AreEqual(new LightingRgb(255, 10, 20), Effects.Painted[KeyMap.Find("Esc")!.Cell]);
            Assert.IsFalse(ProfileStore.DefaultRoot.Contains("RaptorSense", StringComparison.OrdinalIgnoreCase));
        }
        finally
        {
            if (Directory.Exists(tempRoot)) Directory.Delete(tempRoot, recursive: true);
        }
    }

    [TestMethod]
    public void OverlaySettingsAreIndependentFromMainEffectSettings()
    {
        double now = 1.0;
        using var engine = new UnifiedLightingEngine(clockSeconds: () => now) { DispatchSynchronously = true };
        var sink = new FakeSink("kb", LightingSinkKind.PerKeyKeyboard, 128, 60);
        engine.AddSink(sink);
        Effects.Painted.Fill(LightingRgb.Black);
        engine.UpdateSettings(s =>
        {
            s.Color = new LightingRgb(0, 0, 20);
            s.Color2 = new LightingRgb(0, 255, 0); // Must NOT color the typing overlay
            s.AutoColor = true;                    // Main auto-color must NOT force overlay auto-color
        });
        engine.UpdateOverlaySettings(s =>
        {
            s.Color = new LightingRgb(255, 0, 0);
            s.Color2 = new LightingRgb(255, 0, 0);
            s.AutoColor = false;
        });
        engine.Effect = Effects.Painted;
        engine.Overlay = Effects.Find("typing-cross");

        int gCell = KeyMap.Find("G")!.Cell;
        engine.StepOnce(0.016);
        engine.NotifyKeyPress(gCell);
        now += 0.05;
        engine.StepOnce(0.05);

        var frame = new Frame();
        engine.CopyLatestFrame(frame.MutableCells);
        var rendered = frame[gCell];
        // Overlay must use its own OverlaySettings (pure red from OverlaySettings, zero G from Settings.Color2/AutoColor).
        Assert.IsGreaterThan(200, (int)rendered.R, $"Expected overlay red channel from OverlaySettings, got {rendered}.");
        Assert.AreEqual(0, rendered.G, $"Main Settings.Color2/AutoColor must not bleed into overlay, got {rendered}.");
    }

    [TestMethod]
    public void IndependentSoftwareEffectSinkDrivesAuxiliaryBarIndependently()
    {
        double now = 0.05;
        using var engine = new UnifiedLightingEngine(clockSeconds: () => now) { DispatchSynchronously = true };
        var kb = new FakeSink("kb", LightingSinkKind.ZoneKeyboard, 4, 60);
        var bar = new FakeSink("bar", LightingSinkKind.LightBar, 6, 30);
        engine.AddSink(kb);
        engine.AddSink(bar, new LightingSinkConfig
        {
            SyncMode = LightingSinkSyncMode.IndependentSoftwareEffect,
            BrightnessPercent = 100,
            SoftwareEffect = Effects.CreateCopy(Effects.Find("nitro-siren")!),
            SoftwareEffectSettings = new EffectSettings
            {
                Color = new LightingRgb(255, 0, 0),
                Color2 = new LightingRgb(0, 0, 255),
                ZoneCount = 4,
            }
        });
        engine.Effect = Effects.Static;
        engine.UpdateSettings(s => s.Color = new LightingRgb(0, 255, 0));

        engine.StepOnce(0.05);
        now += 0.5;
        engine.StepOnce(0.05);

        Assert.IsGreaterThan(0, bar.FrameCalls, "Independent software LightBar sink must receive rendered frames.");
        Assert.IsNotNull(bar.LastFrame);
        Assert.IsTrue(bar.LastFrame!.Any(c => c.R > 200 || c.B > 200),
            "Dynamic Bar sink must render its independent Siren effect colors even while keyboard shows static green.");
    }

    sealed class RecordingEffect : IEffect
    {
        readonly object _lock = new();
        readonly List<(double Time, double DeltaTime)> _renders = [];
        public ManualResetEventSlim? RenderedOnce { get; set; }
        public string Id => "test-recording";
        public string Name => "Test Recording";

        public void Reset()
        {
            lock (_lock) _renders.Clear();
            RenderedOnce?.Reset();
        }

        public (double Time, double DeltaTime)[] SnapshotRenders()
        {
            lock (_lock) return _renders.ToArray();
        }

        public void Render(Frame frame, in EffectContext ctx)
        {
            lock (_lock) _renders.Add((ctx.Time, ctx.DeltaTime));
            frame.Fill(new LightingRgb(0, 128, 255));
            RenderedOnce?.Set();
        }
    }

    [TestMethod]
    public void TransientFrameAndStaticFailuresRetryAndSucceed()
    {
        int frameAttempts = 0;
        int staticAttempts = 0;
        using var engine = new UnifiedLightingEngine();
        var frameSink = new FakeSink("usb", LightingSinkKind.PerKeyKeyboard, 128, 60)
        {
            ApplyFrameResult = () => Interlocked.Increment(ref frameAttempts) >= 3
        };
        var staticSink = new FakeSink("logo", LightingSinkKind.CoverLogo, 1, 30)
        {
            ApplyStaticResult = () => Interlocked.Increment(ref staticAttempts) >= 3
        };

        engine.AddSink(frameSink);
        engine.AddSink(staticSink, new LightingSinkConfig
        {
            SyncMode = LightingSinkSyncMode.IndependentStatic,
            StaticColor = new LightingRgb(255, 64, 0),
            BrightnessPercent = 80
        });
        engine.Effect = Effects.Static;

        engine.Start();
        Assert.IsTrue(SpinWait.SpinUntil(() => frameSink.FrameCalls >= 3 && staticSink.StaticCalls >= 3, 2000),
            $"Expected transient failures to retry and succeed (frame={frameSink.FrameCalls}, static={staticSink.StaticCalls}).");
        Assert.IsTrue(engine.FlushSinks(500));
        Thread.Sleep(150);
        Assert.AreEqual(3, frameSink.FrameCalls, "Frame sink must stop retrying once delivery succeeds.");
        Assert.AreEqual(3, staticSink.StaticCalls, "Static sink must stop retrying once delivery succeeds.");
    }

    [TestMethod]
    public void PersistentFrameAndStaticFailuresStopRetryingAfterMaxRetryAttempts()
    {
        using var engine = new UnifiedLightingEngine();
        var frameSink = new FakeSink("usb", LightingSinkKind.PerKeyKeyboard, 128, 60)
        {
            ApplyFrameResult = () => false
        };
        var staticSink = new FakeSink("logo", LightingSinkKind.CoverLogo, 1, 30)
        {
            ApplyStaticResult = () => false
        };

        engine.AddSink(frameSink);
        engine.AddSink(staticSink, new LightingSinkConfig
        {
            SyncMode = LightingSinkSyncMode.IndependentStatic,
            StaticColor = new LightingRgb(255, 0, 0),
            BrightnessPercent = 50
        });
        engine.Effect = Effects.Static;

        engine.Start();
        // 1 initial attempt + MaxRetryAttempts (5) = 6 total attempts (~1.55s cumulative backoff).
        Assert.IsTrue(SpinWait.SpinUntil(() => frameSink.FrameCalls == 6 && staticSink.StaticCalls == 6, 4000),
            $"Expected 6 attempts (1 initial + 5 retries), got frame={frameSink.FrameCalls}, static={staticSink.StaticCalls}.");
        Thread.Sleep(300);
        Assert.AreEqual(6, frameSink.FrameCalls, "Engine must stop retrying ApplyFrame after MaxRetryAttempts.");
        Assert.AreEqual(6, staticSink.StaticCalls, "Engine must stop retrying ApplyStatic after MaxRetryAttempts.");
        Assert.IsFalse(engine.IsLoopActive);
    }

    [TestMethod]
    public void StaticFailureRecoversAutomaticallyAfterMultiSecondTemporaryOutage()
    {
        bool transportHealthy = false;
        using var recovered = new ManualResetEventSlim(false);
        using var engine = new UnifiedLightingEngine();
        var staticSink = new FakeSink("logo", LightingSinkKind.CoverLogo, 1, 30)
        {
            ApplyStaticResult = () =>
            {
                if (!Volatile.Read(ref transportHealthy)) return false;
                recovered.Set();
                return true;
            }
        };

        engine.AddSink(staticSink, new LightingSinkConfig
        {
            SyncMode = LightingSinkSyncMode.IndependentStatic,
            StaticColor = new LightingRgb(0, 180, 255),
            BrightnessPercent = 90
        });
        engine.Effect = Effects.Static;

        engine.Start();
        // Wait for initial + 5 rapid retries (~1.55s cumulative) to settle before restoring transport.
        Assert.IsTrue(SpinWait.SpinUntil(() => staticSink.StaticCalls == 6, 4000),
            $"Expected 6 rapid attempts before slow recovery, got {staticSink.StaticCalls}.");
        Assert.IsFalse(recovered.IsSet);

        // Simulate transport coming back after >2s outage; slow 5s recovery attempt must restore static lighting automatically.
        Volatile.Write(ref transportHealthy, true);
        Assert.IsTrue(recovered.Wait(7500),
            $"Static lighting must recover automatically via slow periodic retry after temporary outage (calls={staticSink.StaticCalls}).");
    }

    [TestMethod]
    public void WakingFromParkedWaitHasZeroPhaseJumpDelta()
    {
        double clock = 10.0;
        using var rendered = new ManualResetEventSlim(false);
        var recording = new RecordingEffect { RenderedOnce = rendered };
        using var engine = new UnifiedLightingEngine(clockSeconds: () => Volatile.Read(ref clock));
        var sink = new FakeSink("usb", LightingSinkKind.PerKeyKeyboard, 128, 60);
        engine.AddSink(sink);
        engine.Effect = Effects.Static;

        engine.Start();
        Assert.IsTrue(SpinWait.SpinUntil(() => { engine.FlushSinks(50); return sink.FrameCalls >= 1 && !engine.IsLoopActive; }, 1000));
        // Allow RunLoop to enter _wake.WaitOne(Timeout.Infinite) after reporting IsLoopActive = false.
        Thread.Sleep(60);

        // Simulate a long parked interval before switching to a continuous effect.
        Volatile.Write(ref clock, 1010.0);
        recording.Reset();
        engine.Effect = recording;

        Assert.IsTrue(rendered.Wait(1000), "Continuous effect did not render after waking from parked wait.");
        var firstWakeRender = recording.SnapshotRenders()[0];
        Assert.AreEqual(0.0, firstWakeRender.DeltaTime, 1e-9, "First tick after parked wait must have zero delta.");
        Assert.AreEqual(0.0, firstWakeRender.Time, 1e-9, "First tick after parked wait must not jump effect phase.");

        // Park again via idle-dim, jump clock forward, and wake again.
        engine.IsIdleDimmed = true;
        Assert.IsTrue(SpinWait.SpinUntil(() => !engine.IsLoopActive, 1000));
        Thread.Sleep(60);

        double phaseBeforeSecondPark = recording.SnapshotRenders()[^1].Time;
        Volatile.Write(ref clock, 2010.0);
        recording.Reset();
        engine.IsIdleDimmed = false;

        Assert.IsTrue(rendered.Wait(1000), "Continuous effect did not render after waking from idle-dimmed park.");
        var secondWakeRender = recording.SnapshotRenders()[0];
        Assert.AreEqual(0.0, secondWakeRender.DeltaTime, 1e-9, "First tick after idle-dimmed wake must have zero delta.");
        Assert.AreEqual(phaseBeforeSecondPark, secondWakeRender.Time, 1e-9, "Phase must resume without jumping across idle-dimmed park.");
    }

    [TestMethod]
    public void IndependentSoftwareEffectPhaseRemainsMonotonicWhenSpeedChanges()
    {
        double now = 100.0;
        using var engine = new UnifiedLightingEngine(clockSeconds: () => now) { DispatchSynchronously = true };
        var sink = new FakeSink("bar", LightingSinkKind.LightBar, 8, 30);
        var speedEffect = new RecordingEffect();
        var settings = new EffectSettings { Speed = 3.0 };
        engine.AddSink(sink, new LightingSinkConfig
        {
            SyncMode = LightingSinkSyncMode.IndependentSoftwareEffect,
            SoftwareEffect = speedEffect,
            SoftwareEffectSettings = settings
        });
        engine.Effect = Effects.Static;

        engine.StepOnce(0.1);
        now += 0.1;
        engine.StepOnce(0.1);
        double phaseAtFast = speedEffect.SnapshotRenders()[^1].Time;

        // Lower speed after 100s of wall-clock time; phase must still advance rather than jumping backward.
        settings.Speed = 0.5;
        now += 0.1;
        engine.StepOnce(0.1);
        double phaseAfterSlow = speedEffect.SnapshotRenders()[^1].Time;

        Assert.IsGreaterThanOrEqualTo(phaseAtFast, phaseAfterSlow,
            $"Independent sink phase jumped backward on speed decrease ({phaseAtFast} -> {phaseAfterSlow}).");
    }

    [TestMethod]
    public void WakeFromInputDoesNotInvokeLazyFactoriesSynchronouslyOnCallerThread()
    {
        long idleMs = 0;
        int audioCalls = 0;
        int keyCalls = 0;
        using var engine = new UnifiedLightingEngine(
            audioFactory: () => { Interlocked.Increment(ref audioCalls); return new DemoAudio(); },
            keySourceFactory: () => { Interlocked.Increment(ref keyCalls); return new NullKeyPressSource(); },
            idleDurationMsProvider: () => idleMs)
        {
            DispatchSynchronously = true,
            Effect = Effects.Find("spectrum")!,
            IdleTimeoutSeconds = 10
        };
        engine.AddSink(new FakeSink("kbd", LightingSinkKind.PerKeyKeyboard, 128, 60));

        engine.StepOnce(0.016);
        int audioBeforeDim = audioCalls;

        idleMs = 10_000;
        engine.StepOnce(0.016);
        Assert.IsTrue(engine.IsIdleDimmed);

        // WakeFromInput must not invoke lazy factories on the caller/hook thread.
        int callsBeforeWake = audioCalls + keyCalls;
        idleMs = 0;
        engine.WakeFromInput();
        Assert.AreEqual(callsBeforeWake, audioCalls + keyCalls,
            "WakeFromInput must defer lazy resource recreation off the hook caller thread.");
        Assert.IsFalse(engine.IsIdleDimmed);

        engine.StepOnce(0.016);
        Assert.IsGreaterThan(audioBeforeDim, audioCalls, "StepOnce/RunLoop should recreate lazy audio after waking.");
    }

    [TestMethod]
    public void MatchedRateClockJitterDoesNotCauseBeatFrequencyFrameDrops()
    {
        double now = 10.0;
        using var engine = new UnifiedLightingEngine(clockSeconds: () => now) { DispatchSynchronously = true };
        var sink = new FakeSink("zone", LightingSinkKind.ZoneKeyboard, 4, 15);
        engine.AddSink(sink);
        engine.Effect = Effects.Find("rainbow")!;

        double[] jitterOffsets = [0.0, -0.0012, 0.0008, -0.0015, 0.0005, -0.0009, 0.0011, -0.0014];
        for (int i = 0; i < 60; i++)
        {
            now = 10.0 + i / 15.0 + jitterOffsets[i % jitterOffsets.Length];
            engine.StepOnce(1.0 / 15.0);
        }

        Assert.AreEqual(60, sink.FrameCalls,
            "Equal-rate ticks with +/-1.5 ms timer jitter must not drop frames on SinkEntry rate checks.");
    }

    [TestMethod]
    public void DemandBasedRenderFps_CapsWhenHiddenAndPreservesPerKeyAndPreviewDemand()
    {
        using var engine = new UnifiedLightingEngine
        {
            TargetFps = 60,
            Effect = Effects.Find("nitro-aurora")!
        };

        // 15 FPS 4-zone sink without visible UI preview -> caps to 15 FPS.
        var zoneSink = new FakeSink("zone", LightingSinkKind.ZoneKeyboard, 4, 15);
        engine.AddSink(zoneSink, new LightingSinkConfig { SyncMode = LightingSinkSyncMode.SyncWithKeyboard });
        Assert.IsFalse(engine.HasLivePreviewDemand);
        Assert.AreEqual(15, engine.EffectiveRenderFps);

        // Adding a faster 30 FPS synced sink raises cap to the highest active streaming sink (30 FPS).
        var coverSink = new FakeSink("cover", LightingSinkKind.CoverLogo, 3, 30);
        engine.AddSink(coverSink, new LightingSinkConfig { SyncMode = LightingSinkSyncMode.SyncWithKeyboard });
        Assert.AreEqual(30, engine.EffectiveRenderFps);

        // Explicit preview demand restores full 60 FPS; clearing returns to 30 FPS.
        var owner = new object();
        engine.SetLivePreviewDemand(owner, true);
        Assert.IsTrue(engine.HasLivePreviewDemand);
        Assert.AreEqual(60, engine.EffectiveRenderFps);

        engine.SetLivePreviewDemand(owner, false);
        Assert.IsFalse(engine.HasLivePreviewDemand);
        Assert.AreEqual(30, engine.EffectiveRenderFps);

        // Adding a 60 FPS per-key USB keyboard retains full 60 FPS even without preview demand.
        var perKeySink = new FakeSink("perkey", LightingSinkKind.PerKeyKeyboard, 128, 60);
        engine.AddSink(perKeySink, new LightingSinkConfig { SyncMode = LightingSinkSyncMode.SyncWithKeyboard });
        Assert.AreEqual(60, engine.EffectiveRenderFps);
    }

    private sealed class NullKeyPressSource : PreySense.Lighting.Input.IKeyPressSource
    {
        public event Action<int>? CellPressed { add { } remove { } }
        public void Dispose() { }
    }
}
