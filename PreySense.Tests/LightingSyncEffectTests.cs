using PreySense.Frontend.ViewModels;
using PreySense.Lighting;

namespace PreySense.Tests;

[TestClass]
public class LightingSyncEffectTests
{
    [TestMethod]
    [DataRow("MODE", 1, -2)]
    [DataRow("HW:Mode", 1, -2)]
    [DataRow("HW:0", 1, 2)]
    [DataRow("HW:1", 2, 4)]
    [DataRow("HW:2", 3, 5)]
    [DataRow("HW:3", 3, 5)]
    [DataRow("HW:4", 3, 5)]
    [DataRow("HW:5", 3, 5)]
    [DataRow("HW:6", 3, 5)]
    [DataRow("HW:7", 3, 5)]
    [DataRow("DYN:RainbowCycle", 3, 5)]
    [DataRow("DYN:FireEmber", 3, 5)]
    public void SyncedAccessoriesUseSupportedEquivalentEffects(string effect, int cover, int key)
    {
        Assert.AreEqual(cover, MainViewModel.SyncedCoverModeFromKeyboardEffect(effect));
        Assert.AreEqual(key, MainViewModel.SyncedModeKeyModeFromKeyboardEffect(effect));
    }

    [TestMethod]
    public void DissolveEffect_AdvancesSmoothlyThroughTurnarounds()
    {
        var effect = new DissolveEffect();
        var settings = new EffectSettings
        {
            Color = new PreySense.Lighting.Rgb(0, 174, 199),
            Color2 = new PreySense.Lighting.Rgb(255, 0, 128),
            Speed = 1.0,
            AutoColor = false,
            ZoneCount = 4
        };

        var frameA = new Frame();
        var frameB = new Frame();

        // Near start turnaround (t = 0.0 -> t = 0.35s) and midpoint turnaround (t = 5.0 -> t = 5.35s),
        // the frame must continue changing rather than stalling in a cosine dead zone.
        effect.Render(frameA, new EffectContext(0.0, 0.0, 0.016, settings, null, []));
        effect.Render(frameB, new EffectContext(0.35, 0.35, 0.016, settings, null, []));
        Assert.IsFalse(frameA.Cells.SequenceEqual(frameB.Cells), "Dissolve should start transitioning immediately without a dead-zone pause.");

        effect.Render(frameA, new EffectContext(5.0, 5.0, 0.016, settings, null, []));
        effect.Render(frameB, new EffectContext(5.35, 5.35, 0.016, settings, null, []));
        Assert.IsFalse(frameA.Cells.SequenceEqual(frameB.Cells), "Dissolve should reverse smoothly at peak without a dead-zone pause.");
    }
}
