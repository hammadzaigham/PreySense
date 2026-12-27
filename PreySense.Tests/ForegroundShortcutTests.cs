using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
public class ForegroundShortcutTests
{
    private const int BuiltIn = 17;

    [TestMethod]
    [DataRow(1, 6)]
    [DataRow(2, 0)]
    [DataRow(3, 1)]
    [DataRow(4, 4)]
    [DataRow(5, 5)]
    public void DashboardRawInputAndBackgroundHookRouteTheSameModeOncePerPress(int digit, int mode)
    {
        var modes = new List<byte>();
        int other = 0;
        var router = new HotkeyRouter(() => other++, () => other++, () => other++, () => other++, modes.Add);
        using var hook = new KeyboardHook(() => router.Invoke(HotkeyAction.Dashboard), router.Invoke);
        uint key = (uint)('0' + digit), scan = (uint)(digit + 1);

        // Focused Dashboard on PHN16S-71: Windows delivered both keys only to Raw Input.
        Assert.IsTrue(hook.HandleBuiltInTransition(BuiltIn, 0xff, 0x75, true, true, 1));
        Assert.IsTrue(hook.HandleBuiltInTransition(BuiltIn, key, scan, false, true, 2));
        Assert.IsTrue(hook.HandleBuiltInTransition(BuiltIn, key, scan, false, true, 3));
        hook.HandleBuiltInTransition(BuiltIn, 0xff, 0x75, true, false, 4);
        Assert.IsTrue(hook.HandleBuiltInTransition(BuiltIn, key, scan, false, false, 5));
        CollectionAssert.AreEqual(new byte[] { (byte)mode }, modes);

        hook.ResetInput(focusChanged: true);
        Assert.IsTrue(hook.ProcessKeyEvent(0xff, 0x75, true, false, 6, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(key, scan, true, false, 7));
        Assert.IsTrue(hook.ProcessKeyEvent(key, scan, false, true, 8));
        Assert.IsTrue(hook.ProcessKeyEvent(0xff, 0x75, false, true, 9, flags: 1));
        CollectionAssert.AreEqual(new byte[] { (byte)mode, (byte)mode }, modes);
        Assert.AreEqual(0, other);
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public void DuplicateDeliveryUsesFirstModifierAndOneAction(bool hookFirst)
    {
        var actions = new List<HotkeyAction>();
        using var hook = new KeyboardHook(() => actions.Add(HotkeyAction.Dashboard), actions.Add);
        long tick = 0;
        void Both(uint vk, uint scan, bool down)
        {
            bool extended = scan == 0x75;
            void Hook() => hook.ProcessKeyEvent(vk, scan, down, !down, ++tick, extended ? 1u : 0);
            if (hookFirst) Hook();
            hook.HandleBuiltInTransition(BuiltIn, vk, scan, extended, down, ++tick);
            if (!hookFirst) Hook();
        }
        Both(0xff, 0x75, true);
        Both('2', 3, true);
        Both('2', 3, true);
        Both('2', 3, false);
        Both(0xff, 0x75, false);
        Both(0xff, 0x75, true);
        Both(0xff, 0x75, false);
        CollectionAssert.AreEqual(new[] { HotkeyAction.Quiet, HotkeyAction.Dashboard }, actions);
    }

    [TestMethod]
    public void PlainHeldOrUnqualifiedKeysCannotSwitchModes()
    {
        var actions = new List<HotkeyAction>();
        using var hook = new KeyboardHook(() => actions.Add(HotkeyAction.Dashboard), actions.Add);
        Assert.IsFalse(hook.HandleBuiltInTransition(0, 0xff, 0x75, true, true, 1));
        Assert.IsFalse(hook.HandleBuiltInTransition(BuiltIn, 0xff, 0x75, false, true, 2));
        Assert.IsFalse(hook.HandleBuiltInTransition(BuiltIn, '2', 3, false, true, 3));
        hook.HandleBuiltInTransition(BuiltIn, 0xff, 0x75, true, true, 4);
        Assert.IsFalse(hook.HandleBuiltInTransition(BuiltIn, '2', 3, false, true, 5));
        Assert.IsFalse(hook.HandleBuiltInTransition(BuiltIn + 1, '3', 4, false, true, 6));
        Assert.IsFalse(hook.HandleBuiltInTransition(BuiltIn, '4', 5, false, true, 6000));
        hook.HandleBuiltInTransition(BuiltIn, 0xff, 0x75, true, false, 6001);
        Assert.IsEmpty(actions);
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void FocusOrDeviceChangeClearsOrphanedModifier(bool focusChanged)
    {
        var actions = new List<HotkeyAction>();
        using var hook = new KeyboardHook(() => actions.Add(HotkeyAction.Dashboard), actions.Add);
        hook.HandleBuiltInTransition(BuiltIn, 0xff, 0x75, true, true, 1);
        hook.ResetInput(focusChanged);
        Assert.IsFalse(hook.HandleBuiltInTransition(BuiltIn, '2', 3, false, true, 2));
        hook.HandleBuiltInTransition(BuiltIn, 0xff, 0x75, true, false, 3);
        Assert.IsEmpty(actions);
    }

    [TestMethod]
    public void ForegroundUsesCurrentBindingsIncludingGamesOverlayAndNumpad()
    {
        var actions = new List<HotkeyAction>();
        using var hook = new KeyboardHook(() => actions.Add(HotkeyAction.Dashboard), actions.Add);
        hook.UpdatePredatorKeys(new PredatorShortcutKeys().Reassign(HotkeyAction.Games, 0x0D));
        hook.HandleBuiltInTransition(BuiltIn, 0, 0x75, true, true, 1);
        Assert.IsFalse(hook.HandleBuiltInTransition(BuiltIn, 'G', 0x22, false, true, 2));
        Assert.IsTrue(hook.HandleBuiltInTransition(BuiltIn, 0x0D, 0x1C, false, true, 3));
        Assert.IsTrue(hook.HandleBuiltInTransition(BuiltIn, 'R', 0x13, false, true, 4));
        Assert.IsTrue(hook.HandleBuiltInTransition(BuiltIn, 0x62, 0x50, false, true, 5));
        hook.HandleBuiltInTransition(BuiltIn, 0, 0x75, true, false, 6);
        CollectionAssert.AreEqual(new[] { HotkeyAction.Games, HotkeyAction.Overlay, HotkeyAction.Quiet }, actions);
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public void ChiconyChordBeforeKeyboardMakeCannotAlsoToggleDashboard(bool hidReleasesFirst)
    {
        var dedup = new HidModeKeyWatcher.DashboardActivationDeduplicator();
        var actions = new List<HotkeyAction>();
        using var hook = new KeyboardHook(() => actions.Add(HotkeyAction.Dashboard), actions.Add,
            dashboardDeduplicator: dedup);
        Assert.IsTrue(dedup.HidPressed(1));
        hook.HandleBuiltInTransition(BuiltIn, '2', 3, false, true, 2);
        hook.HandleBuiltInTransition(BuiltIn, 0xff, 0x75, true, true, 3);
        if (hidReleasesFirst) Assert.IsFalse(dedup.HidReleased(4));
        hook.HandleBuiltInTransition(BuiltIn, 0xff, 0x75, true, false, 5);
        if (!hidReleasesFirst) Assert.IsFalse(dedup.HidReleased(6));
        CollectionAssert.AreEqual(new[] { HotkeyAction.Quiet }, actions);
    }

    [TestMethod]
    public void ForegroundInputCannotInvokeActionsDuringCaptureOrAfterDisposal()
    {
        var actions = new List<HotkeyAction>();
        using var hook = new KeyboardHook(() => actions.Add(HotkeyAction.Dashboard), actions.Add);
        hook.SetShortcutCapture(true, _ => actions.Add(HotkeyAction.Games));
        hook.HandleBuiltInTransition(BuiltIn, 0xff, 0x75, true, true, 1);
        Assert.IsFalse(hook.HandleBuiltInTransition(BuiltIn, '2', 3, false, true, 2));
        hook.Dispose();
        Assert.IsFalse(hook.HandleBuiltInTransition(BuiltIn, '3', 4, false, true, 3));
        Assert.IsFalse(hook.ProcessKeyEvent('3', 4, true, false, 4));
        Assert.IsEmpty(actions);
    }

    [TestMethod]
    public void HookShortcutStillConsumesItsReleaseWhenOpeningGamesChangesFocus()
    {
        var actions = new List<HotkeyAction>();
        using var hook = new KeyboardHook(() => actions.Add(HotkeyAction.Dashboard), actions.Add);
        hook.ProcessKeyEvent(0xff, 0x75, true, false, 1, flags: 1);
        Assert.IsTrue(hook.ProcessKeyEvent('G', 0x22, true, false, 2));
        hook.ResetInput(focusChanged: true);
        Assert.IsTrue(hook.ProcessKeyEvent('G', 0x22, false, true, 3));
        hook.ProcessKeyEvent(0xff, 0x75, false, true, 4, flags: 1);
        Assert.IsFalse(hook.ProcessKeyEvent('G', 0x22, true, false, 5));
        CollectionAssert.AreEqual(new[] { HotkeyAction.Games }, actions);
    }

    [TestMethod]
    public void DeviceResetAlsoDisarmsTheChiconyModifier()
    {
        var dedup = new HidModeKeyWatcher.DashboardActivationDeduplicator();
        var actions = new List<HotkeyAction>();
        using var hook = new KeyboardHook(() => actions.Add(HotkeyAction.Dashboard), actions.Add,
            dashboardDeduplicator: dedup);
        Assert.IsTrue(dedup.HidPressed(1));
        hook.ResetInput();
        Assert.IsFalse(hook.HandleBuiltInTransition(BuiltIn, '2', 3, false, true, 2));
        Assert.IsFalse(dedup.HidReleased(3));
        Assert.IsEmpty(actions);
    }
}
