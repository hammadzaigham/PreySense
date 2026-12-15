using PreySense.Lighting;
using PreySense.Lighting.Engine;
using LightingRgb = PreySense.Lighting.Rgb;

namespace PreySense.Tests;

[TestClass]
public class LightingIdleEventTests
{
    private sealed class RecordingSink(string id, LightingSinkKind kind) : ILightingTransportSink
    {
        public string DeviceId => id;
        public LightingSinkKind Kind => kind;
        public int LedCount => 1;
        public int MaxTargetFps => 60;
        public bool SupportsHardwareEffects => false;
        public List<int> BrightnessHistory { get; } = [];

        public bool ApplyFrame(ReadOnlySpan<LightingRgb> frameCells, int brightnessPercent)
        {
            BrightnessHistory.Add(brightnessPercent);
            return true;
        }

        public bool ApplyStatic(IReadOnlyList<LightingRgb> ledColors, int brightnessPercent) => true;
        public bool ApplyHardwareEffect(int modeId, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors) => true;
    }

    [TestMethod]
    public void IdleTimeoutDimsSyncedSinksOnceAndWakesOnInput()
    {
        long idleMs = 0;
        double now = 1.0;
        using var engine = new UnifiedLightingEngine(
            clockSeconds: () => now,
            idleDurationMsProvider: () => idleMs)
        {
            DispatchSynchronously = true,
            Effect = Effects.Find("rainbow")!,
            BrightnessPercent = 80,
            IdleTimeoutSeconds = 10,
        };

        var sink = new RecordingSink("cover", LightingSinkKind.CoverLogo);
        engine.AddSink(sink, new LightingSinkConfig { SyncMode = LightingSinkSyncMode.SyncWithKeyboard });

        var transitions = new List<bool>();
        engine.IdleDimmedChanged += transitions.Add;

        engine.StepOnce(0.016);
        now += 0.1;
        engine.StepOnce(0.016);
        Assert.IsFalse(engine.IsIdleDimmed);
        Assert.IsTrue(sink.BrightnessHistory.All(b => b == 80));

        // Cross idle threshold -> sends 0-brightness dim frame once and suppresses repeats.
        idleMs = 10_000;
        now += 0.1;
        engine.StepOnce(0.016);
        now += 0.1;
        engine.StepOnce(0.016);
        Assert.IsTrue(engine.IsIdleDimmed);
        CollectionAssert.AreEqual(new[] { true }, transitions);
        Assert.AreEqual(0, sink.BrightnessHistory[^1]);
        int countWhileDimmed = sink.BrightnessHistory.Count;
        now += 0.1;
        engine.StepOnce(0.016);
        Assert.HasCount(countWhileDimmed, sink.BrightnessHistory);

        // User keystroke wakes immediately.
        idleMs = 0;
        engine.WakeFromInput();
        now += 0.1;
        engine.StepOnce(0.016);
        Assert.IsFalse(engine.IsIdleDimmed);
        CollectionAssert.AreEqual(new[] { true, false }, transitions);
        Assert.AreEqual(80, sink.BrightnessHistory[^1]);
    }
}
