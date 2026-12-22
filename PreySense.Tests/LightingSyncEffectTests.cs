using System.Linq;
using PreySense.Frontend.ViewModels;
using PreySense.Lighting;
using PreySense.Rgb;

namespace PreySense.Tests;

[TestClass]
public class LightingSyncEffectTests
{
    [TestMethod]
    [DataRow("MODE", 1, -2)]
    [DataRow("HW:Mode", 1, -2)]
    [DataRow("HW:0", 1, 2)]
    [DataRow("RS:static", 1, 2)]
    [DataRow("RS:custom", 1, 2)]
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
    public void SyncedDeviceResolverMatchesSupportedHardwareEffectsAndFallsBackToNeon()
    {
        LightingModeInfo[] turboKeyModes =
        [
            new(ModeKeyLighting.FollowOperatingMode, "Mode"),
            new(2, "Static"),
            new(4, "Breathing", SupportsSpeed: true),
            new(5, "Neon", SupportsSpeed: true)
        ];
        LightingModeInfo[] coverLogoWithWaveModes =
        [
            new(ModeKeyLighting.FollowOperatingMode, "Mode"),
            new(2, "Static"),
            new(4, "Breathing", SupportsSpeed: true),
            new(5, "Neon", SupportsSpeed: true),
            new(7, "Wave", SupportsSpeed: true, DirectionFlags: 0x06u)
        ];
        LightingModeInfo[] lightBarModes =
        [
            new(ModeKeyLighting.FollowOperatingMode, "Mode"),
            new(-1, "Custom colors"),
            new(1, "Breathing", SupportsSpeed: true),
            new(2, "Neon", SupportsSpeed: true),
            new(3, "Rainbow", SupportsSpeed: true),
            new(4, "Wave", SupportsSpeed: true, DirectionFlags: 0x0eu),
            new(5, "Ripple", SupportsSpeed: true, DirectionFlags: 2u)
        ];
        LightingModeInfo[] perKeyUsbModes =
        [
            new(-1, "Static / individual keys"),
            new(2, "Breathing", SupportsSpeed: true),
            new(3, "Wave", SupportsSpeed: true, DirectionFlags: 0x0eu),
            new(8, "Neon", SupportsSpeed: true)
        ];

        // Static / custom keyboard targets Static on logos/keys and Custom colors (-1) on multi-LED lightbar
        Assert.AreEqual(2, MainViewModel.ResolveSyncedTargetMode(turboKeyModes, "HW:0")?.Value);
        Assert.AreEqual(2, MainViewModel.ResolveSyncedTargetMode(coverLogoWithWaveModes, "RS:custom")?.Value);
        Assert.AreEqual(-1, MainViewModel.ResolveSyncedTargetMode(lightBarModes, "RS:static")?.Value);

        // Wave (HW:3) matches Wave on devices that have it and falls back to Neon (5) where missing
        Assert.AreEqual(7, MainViewModel.ResolveSyncedTargetMode(coverLogoWithWaveModes, "HW:3")?.Value);
        Assert.AreEqual(4, MainViewModel.ResolveSyncedTargetMode(lightBarModes, "HW:3")?.Value);
        Assert.AreEqual(5, MainViewModel.ResolveSyncedTargetMode(turboKeyModes, "HW:3")?.Value);

        // Ripple (HW:4) matches Ripple on lightbar and falls back to Neon on logos/keys
        Assert.AreEqual(5, MainViewModel.ResolveSyncedTargetMode(lightBarModes, "HW:4")?.Value);
        Assert.AreEqual(5, MainViewModel.ResolveSyncedTargetMode(coverLogoWithWaveModes, "HW:4")?.Value);

        // Zoom (HW:5) has no hardware equivalent on either EC lightbar or Neon-only turbo key -> falls back to Neon
        Assert.AreEqual(2, MainViewModel.ResolveSyncedTargetMode(lightBarModes, "HW:5")?.Value);
        Assert.AreEqual(5, MainViewModel.ResolveSyncedTargetMode(turboKeyModes, "HW:5")?.Value);

        // Per-key USB keyboard HW:2 is Breathing (not Zone HW:2 Neon) -> all devices match Breathing
        Assert.AreEqual(4, MainViewModel.ResolveSyncedTargetMode(turboKeyModes, "HW:2", perKeyUsbModes)?.Value);
        Assert.AreEqual(1, MainViewModel.ResolveSyncedTargetMode(lightBarModes, "HW:2", perKeyUsbModes)?.Value);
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
