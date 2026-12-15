using PreySense.Lighting;
using PreySense.Lighting.Engine;
using LightingRgb = PreySense.Lighting.Rgb;

namespace PreySense.Tests;

[TestClass]
public class LightingFailureTests
{
    private sealed class ThrowingSink : ILightingTransportSink
    {
        public int Calls { get; private set; }
        public string DeviceId => "throwing";
        public LightingSinkKind Kind => LightingSinkKind.ZoneKeyboard;
        public int LedCount => 4;
        public int MaxTargetFps => 60;
        public bool SupportsHardwareEffects => false;

        public bool ApplyFrame(ReadOnlySpan<LightingRgb> frameCells, int brightnessPercent)
        {
            Calls++;
            throw new InvalidOperationException("Simulated sink failure.");
        }

        public bool ApplyStatic(IReadOnlyList<LightingRgb> ledColors, int brightnessPercent) => false;
        public bool ApplyHardwareEffect(int modeId, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors) => false;
    }

    [TestMethod]
    public void FailingSinkRecordsErrorWithoutCrashingEngine()
    {
        using var engine = new UnifiedLightingEngine
        {
            DispatchSynchronously = true,
            Effect = Effects.Static,
        };
        var sink = new ThrowingSink();
        engine.AddSink(sink);

        engine.StepOnce(0.016);
        Assert.AreEqual(1, sink.Calls);
        Assert.AreEqual("Simulated sink failure.", engine.LastError);

        engine.Stop();
        Assert.IsFalse(engine.IsRunning);
    }
}
