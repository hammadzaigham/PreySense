using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class KeyboardHookTests
{
    private const uint ScPredator = 0x75;
    private const uint VkG = 0x47;
    private const uint ScG = 0x22;

    [TestMethod]
    public void PredatorKeyAlone_TriggersDashboardOnRelease()
    {
        int predatorCount = 0;
        int predatorGCount = 0;
        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => predatorCount++,
            onPredatorNumberPressed: null,
            onPredatorRPressed: null,
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorGPressed: () => predatorGCount++,
            startHook: false);

        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1000));
        Assert.AreEqual(0, predatorCount);
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 1050));
        Assert.AreEqual(1, predatorCount);
        Assert.AreEqual(0, predatorGCount);
    }

    [TestMethod]
    public void PredatorKeyPlusG_TriggersOncePerPress_NoRepeatToggle_SuppressesDashboard()
    {
        int predatorCount = 0;
        int predatorGCount = 0;
        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => predatorCount++,
            onPredatorNumberPressed: null,
            onPredatorRPressed: null,
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorGPressed: () => predatorGCount++,
            startHook: false);

        // Press Predator + G (and hold G with auto-repeat KeyDown)
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 2000));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 2010));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 2040));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 2070));
        Assert.AreEqual(1, predatorGCount);

        // Release G and Predator -> Dashboard must NOT trigger
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 2100));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 2120));
        Assert.AreEqual(0, predatorCount);
        Assert.AreEqual(1, predatorGCount);

        // Second Predator + G press toggles/dismisses
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 2300));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 2310));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 2350));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 2370));
        Assert.AreEqual(2, predatorGCount);
        Assert.AreEqual(0, predatorCount);
    }

    [TestMethod]
    public void PlainG_WithoutPredatorKey_PassesThrough()
    {
        int predatorCount = 0;
        int predatorGCount = 0;
        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => predatorCount++,
            onPredatorNumberPressed: null,
            onPredatorRPressed: null,
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorGPressed: () => predatorGCount++,
            startHook: false);

        Assert.IsFalse(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 3000));
        Assert.IsFalse(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 3050));
        Assert.AreEqual(0, predatorCount);
        Assert.AreEqual(0, predatorGCount);
    }

    [TestMethod]
    public void GameSessionCoordinator_SessionActiveChanged_FiresOnBeginAndEnd()
    {
        var coordinator = new GameSessionCoordinator();
        var events = new List<bool>();
        coordinator.SessionActiveChanged += (_, active) => events.Add(active);

        var profile = new GameProfile { Id = "g1", DisplayName = "Test Game", ExecutablePath = @"C:\Games\game.exe" };
        Assert.IsTrue(coordinator.TryBegin(profile, 1234, DateTime.UtcNow, @"C:\Games\game.exe", new GlobalTuningSnapshot()));
        coordinator.CompleteActivation();
        _ = coordinator.End();

        CollectionAssert.AreEqual(new[] { true, false }, events);
    }

    [TestMethod]
    public void PredatorG_SuppressesKeyRepeatsAndWorksIndependentlyOfDashboard()
    {
        int predatorCount = 0;
        int predatorGCount = 0;
        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => predatorCount++,
            onPredatorNumberPressed: null,
            onPredatorRPressed: null,
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorGPressed: () => predatorGCount++,
            startHook: false);

        Assert.IsTrue(hook.ProcessKeyEvent(0x00, ScPredator, isKeyDown: true, isKeyUp: false, now: 1000));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 1020));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 1050)); // repeat suppressed
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 1080));
        Assert.IsTrue(hook.ProcessKeyEvent(0x00, ScPredator, isKeyDown: false, isKeyUp: true, now: 1100));

        Assert.AreEqual(0, predatorCount);
        Assert.AreEqual(1, predatorGCount);
    }

    [TestMethod]
    public void PredatorG_ResetsStateAfterTimeout_AndOnFreshPredatorKeyDown()
    {
        int predatorCount = 0;
        int predatorGCount = 0;
        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => predatorCount++,
            onPredatorNumberPressed: null,
            onPredatorRPressed: null,
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorGPressed: () => predatorGCount++,
            startHook: false);

        // Press Predator + G, release G, then drop Predator key-up event.
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1000));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 1010));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 1050));
        Assert.AreEqual(1, predatorGCount);

        // After the 5s stuck-key timeout expires, pressing & releasing Predator alone must trigger dashboard.
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 7000));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 7050));
        Assert.AreEqual(1, predatorCount);
        Assert.AreEqual(1, predatorGCount);
    }

    [TestMethod]
    public void NitroKey_VkFF_WithScanCode75_SupportsTapAndChords()
    {
        int predatorCount = 0;
        int? lastNumber = null;
        int rCount = 0;
        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => predatorCount++,
            onPredatorNumberPressed: n => lastNumber = n,
            onPredatorRPressed: () => rCount++,
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorGPressed: null,
            startHook: false);

        // Windows WH_KEYBOARD_LL delivers E0 75 (AHK 0x175) as scanCode = 0x75 with vkCode = 0xFF.
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1000));
        Assert.IsTrue(hook.ProcessKeyEvent(0x35, 0x06, isKeyDown: true, isKeyUp: false, now: 1010)); // '5'
        Assert.IsTrue(hook.ProcessKeyEvent(0x35, 0x06, isKeyDown: false, isKeyUp: true, now: 1040));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 1060));
        Assert.AreEqual(5, lastNumber);
        Assert.AreEqual(0, predatorCount);

        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 2000));
        Assert.IsTrue(hook.ProcessKeyEvent(0x52, 0x13, isKeyDown: true, isKeyUp: false, now: 2010)); // 'R'
        Assert.IsTrue(hook.ProcessKeyEvent(0x52, 0x13, isKeyDown: false, isKeyUp: true, now: 2040));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 2060));
        Assert.AreEqual(1, rCount);
        Assert.AreEqual(0, predatorCount);
    }

    [TestMethod]
    public void OtherKeysWithVkFF_PassThroughWithoutMatchingPredatorOrMode()
    {
        int predatorCount = 0;
        int modeCount = 0;
        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => predatorCount++,
            onPredatorNumberPressed: null,
            onPredatorRPressed: null,
            onModeKeyPressed: () => modeCount++,
            onBrightnessDelta: null,
            onPredatorGPressed: null,
            startHook: false);

        // Win Lock on (0x59), Win Lock off (0x62), and Copilot (0x6E) share VK 0xFF on Acer keyboards.
        foreach (uint sc in new uint[] { 0x59, 0x62, 0x6E })
        {
            Assert.IsFalse(hook.ProcessKeyEvent(0xFF, sc, isKeyDown: true, isKeyUp: false, now: 1000));
            Assert.IsFalse(hook.ProcessKeyEvent(0xFF, sc, isKeyDown: false, isKeyUp: true, now: 1050));
        }

        Assert.AreEqual(0, predatorCount);
        Assert.AreEqual(0, modeCount);
    }

    [TestMethod]
    public void PredatorKey_DuplicateAndUnmatchedReleasesDoNotActivateDashboard()
    {
        int taps = 0;
        using var hook = new KeyboardHook(() => taps++, null, null, null, null, null, startHook: false);
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, false, true, 1000));
        Assert.AreEqual(0, taps);
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, true, false, 1100));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, false, true, 1200));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, false, true, 1210));
        Assert.AreEqual(1, taps);
    }

    [TestMethod]
    public void PredatorKey_AutoRepeatKeyDown_TriggersDashboardOnceOnRelease()
    {
        int predatorCount = 0;
        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => predatorCount++,
            onPredatorNumberPressed: null,
            onPredatorRPressed: null,
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorGPressed: null,
            startHook: false);

        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1000));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1250));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1300));
        Assert.AreEqual(0, predatorCount);

        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 1350));
        Assert.AreEqual(1, predatorCount);
    }
}
