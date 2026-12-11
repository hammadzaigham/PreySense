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
    [DataRow(0xFFu)]
    [DataRow(0x00u)]
    [DataRow(0x08u)]
    public void UnextendedScan75IsNotThePredatorKey(uint virtualKey)
    {
        int taps = 0;
        using var hook = new KeyboardHook(() => taps++);

        Assert.IsFalse(hook.ProcessKeyEvent(virtualKey, ScPredator, true, false, 1000));
        Assert.IsFalse(hook.ProcessKeyEvent(virtualKey, ScPredator, false, true, 1050));
        Assert.AreEqual(0, taps);
    }

    [TestMethod]
    public void InjectedOrMappedScan75DoesNotActivatePredator()
    {
        int taps = 0;
        using var hook = new KeyboardHook(() => taps++);
        Assert.IsFalse(hook.ProcessKeyEvent(0xFF, ScPredator, true, false, 10, flags: 0x11));
        Assert.IsFalse(hook.ProcessKeyEvent(0xFF, ScPredator, false, true, 20, flags: 0x11));
        Assert.IsFalse(hook.ProcessKeyEvent(0x7C, ScPredator, true, false, 30, flags: 1));
        Assert.IsFalse(hook.ProcessKeyEvent(0x7C, ScPredator, false, true, 40, flags: 1));
        Assert.AreEqual(0, taps);
    }

    [TestMethod]
    public void ReassignedChordsTrackOverlappingPressesAndReleaseAfterPredator()
    {
        int taps = 0;
        var actions = new List<HotkeyAction>();
        var keys = new PredatorShortcutKeys().Reassign(HotkeyAction.Games, 0x7B)
            .Reassign(HotkeyAction.Overlay, 0xBA);
        using var hook = new KeyboardHook(() => taps++, actions.Add, keys, startHook: false);
        long now = 0;
        bool Predator(bool down) => hook.ProcessKeyEvent(0xFF, ScPredator, down, !down, ++now, flags: 1);
        bool F12(bool down) => hook.ProcessKeyEvent(0x7B, 0x58, down, !down, ++now);
        bool Semicolon(bool down) => hook.ProcessKeyEvent(0xBA, 0x27, down, !down, ++now);

        Assert.IsTrue(Predator(true));
        Assert.IsTrue(F12(true));
        Assert.IsTrue(Semicolon(true));
        Assert.IsTrue(F12(true));
        Assert.IsTrue(Semicolon(false));
        Assert.IsTrue(Semicolon(true));
        Assert.IsTrue(Predator(false));
        Assert.IsTrue(F12(false));
        Assert.IsTrue(Semicolon(false));
        Assert.IsFalse(F12(true));
        Assert.IsFalse(F12(false));
        CollectionAssert.AreEqual(new[] { HotkeyAction.Games, HotkeyAction.Overlay, HotkeyAction.Overlay }, actions);
        Assert.AreEqual(0, taps);
    }

    [TestMethod]
    public void CaptureUsesOneFreshSupportedKeyAndConsumesItsRelease()
    {
        var captured = new List<KeyboardShortcut>();
        using var hook = new KeyboardHook(() => { });
        Assert.IsFalse(hook.ProcessKeyEvent(VkG, ScG, true, false, 10));
        hook.SetShortcutCapture(predator: true, captured.Add);
        Assert.IsFalse(hook.ProcessKeyEvent(VkG, ScG, true, false, 20));
        Assert.IsFalse(hook.ProcessKeyEvent(0xFF, ScPredator, true, false, 30));
        Assert.IsTrue(hook.ProcessKeyEvent(0x25, 0x4B, true, false, 40, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0x25, 0x4B, true, false, 50, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0x25, 0x4B, false, true, 60, flags: 1));
        Assert.IsFalse(hook.ProcessKeyEvent(VkG, ScG, false, true, 70));
        CollectionAssert.AreEqual(new[] { new KeyboardShortcut(0, 0x25) }, captured);
    }

    [TestMethod]
    public void MissingBothReleaseEventsDoesNotLeavePredatorArmed()
    {
        var actions = new List<HotkeyAction>();
        using var hook = new KeyboardHook(() => Assert.Fail("Unexpected Dashboard activation."), actions.Add);
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, true, false, 1000, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, true, false, 1010));

        // Both releases occur on another desktop. The next ordinary key presses must pass through.
        Assert.IsFalse(hook.ProcessKeyEvent(0x52, 0x13, true, false, 7000));
        Assert.IsFalse(hook.ProcessKeyEvent(0x52, 0x13, false, true, 7010));
        Assert.IsFalse(hook.ProcessKeyEvent(VkG, ScG, true, false, 7020));
        Assert.IsFalse(hook.ProcessKeyEvent(VkG, ScG, false, true, 7030));
        CollectionAssert.AreEqual(new[] { HotkeyAction.Games }, actions);
    }

    [TestMethod]
    public void MainAndNumpadEnterTrackPressesIndependently()
    {
        var actions = new List<HotkeyAction>();
        var keys = new PredatorShortcutKeys().Reassign(HotkeyAction.Games, 0x0D);
        using var hook = new KeyboardHook(() => { }, actions.Add, keys, startHook: false);

        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, true, false, 1000, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0x0D, 0x1C, true, false, 1010));
        Assert.IsTrue(hook.ProcessKeyEvent(0x0D, 0x1C, true, false, 1020, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0x0D, 0x1C, false, true, 1030));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, false, true, 1040, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0x0D, 0x1C, true, false, 1050, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0x0D, 0x1C, false, true, 1060, flags: 1));
        CollectionAssert.AreEqual(new[] { HotkeyAction.Games, HotkeyAction.Games }, actions);
    }

    [TestMethod]
    public void PredatorKeyAlone_TriggersDashboardOnRelease()
    {
        int predatorCount = 0;
        int predatorGCount = 0;
        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => predatorCount++,
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorChord: action => { if (action == HotkeyAction.Games) predatorGCount++; },
            startHook: false);

        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1000, flags: 1));
        Assert.AreEqual(0, predatorCount);
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 1050, flags: 1));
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
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorChord: action => { if (action == HotkeyAction.Games) predatorGCount++; },
            startHook: false);

        // Press Predator + G (and hold G with auto-repeat KeyDown)
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 2000, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 2010));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 2040));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 2070));
        Assert.AreEqual(1, predatorGCount);

        // Release G and Predator -> Dashboard must NOT trigger
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 2100));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 2120, flags: 1));
        Assert.AreEqual(0, predatorCount);
        Assert.AreEqual(1, predatorGCount);

        // Second Predator + G press toggles/dismisses
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 2300, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 2310));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 2350));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 2370, flags: 1));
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
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorChord: action => { if (action == HotkeyAction.Games) predatorGCount++; },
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
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorChord: action => { if (action == HotkeyAction.Games) predatorGCount++; },
            startHook: false);

        Assert.IsTrue(hook.ProcessKeyEvent(0x00, ScPredator, isKeyDown: true, isKeyUp: false, now: 1000, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 1020));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 1050)); // repeat suppressed
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 1080));
        Assert.IsTrue(hook.ProcessKeyEvent(0x00, ScPredator, isKeyDown: false, isKeyUp: true, now: 1100, flags: 1));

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
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorChord: action => { if (action == HotkeyAction.Games) predatorGCount++; },
            startHook: false);

        // Press Predator + G, release G, then drop Predator key-up event.
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1000, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 1010));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 1050));
        Assert.AreEqual(1, predatorGCount);

        // After the 5s stuck-key timeout expires, pressing & releasing Predator alone must trigger dashboard.
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 7000, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 7050, flags: 1));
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
            onPredatorChord: action =>
            {
                if (action == HotkeyAction.Turbo) lastNumber = 5;
                if (action == HotkeyAction.Overlay) rCount++;
            },
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            startHook: false);

        // Windows WH_KEYBOARD_LL delivers E0 75 (AHK 0x175) as scanCode = 0x75 with vkCode = 0xFF.
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1000, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0x35, 0x06, isKeyDown: true, isKeyUp: false, now: 1010)); // '5'
        Assert.IsTrue(hook.ProcessKeyEvent(0x35, 0x06, isKeyDown: false, isKeyUp: true, now: 1040));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 1060, flags: 1));
        Assert.AreEqual(5, lastNumber);
        Assert.AreEqual(0, predatorCount);

        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 2000, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0x52, 0x13, isKeyDown: true, isKeyUp: false, now: 2010)); // 'R'
        Assert.IsTrue(hook.ProcessKeyEvent(0x52, 0x13, isKeyDown: false, isKeyUp: true, now: 2040));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 2060, flags: 1));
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
            onModeKeyPressed: () => modeCount++,
            onBrightnessDelta: null,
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
        using var hook = new KeyboardHook(() => taps++);
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, false, true, 1000, flags: 1));
        Assert.AreEqual(0, taps);
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, true, false, 1100, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, false, true, 1200, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, false, true, 1210, flags: 1));
        Assert.AreEqual(1, taps);
    }

    [TestMethod]
    public void PredatorKey_AutoRepeatKeyDown_TriggersDashboardOnceOnRelease()
    {
        int predatorCount = 0;
        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => predatorCount++,
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            startHook: false);

        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1000, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1250, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1300, flags: 1));
        Assert.AreEqual(0, predatorCount);

        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 1350, flags: 1));
        Assert.AreEqual(1, predatorCount);
    }
}
