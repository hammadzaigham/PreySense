using PreySense;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
public class HidModeKeyWatcherTests
{
    private const uint ScPredator = 0x75;
    private const uint VkG = 0x47;
    private const uint ScG = 0x22;

    [TestMethod]
    public void IsNitroSpecialKeyPath_FiltersChiconyModeKeyExclusiveAndCol08Paths()
    {
        // Candidate Acer/Nitro 0x0088 paths (non-Chicony-Mode, non-exclusive)
        Assert.IsTrue(HidModeKeyWatcher.IsNitroSpecialKeyPath(
            @"\\?\hid#acpi#1025174b&col03#4&123456&0&0002#{4d1e55b2-f16f-11cf-88cb-001111000030}"));
        Assert.IsTrue(HidModeKeyWatcher.IsNitroSpecialKeyPath(
            @"\\?\hid#vid_04f2&pid_0123&mi_02&col03#7&123456&0&0002#{4d1e55b2-f16f-11cf-88cb-001111000030}"));

        // Chicony PHN16-71 Mode-key PIDs must stay on ChiconyModeKey (not NitroSpecialKey)
        Assert.IsFalse(HidModeKeyWatcher.IsNitroSpecialKeyPath(
            @"\\?\hid#vid_04f2&pid_0117&mi_02&col03#7&123456&0&0002#{4d1e55b2-f16f-11cf-88cb-001111000030}"));
        Assert.IsFalse(HidModeKeyWatcher.IsNitroSpecialKeyPath(
            @"\\?\hid#vid_04f2&pid_011a&mi_02&col03#7&123456&0&0002#{4d1e55b2-f16f-11cf-88cb-001111000030}"));
        Assert.IsFalse(HidModeKeyWatcher.IsNitroSpecialKeyPath(
            @"\\?\hid#vid_04f2&pid_0119&mi_02&col03#7&123456&0&0002#{4d1e55b2-f16f-11cf-88cb-001111000030}"));

        // Windows-exclusive keyboard/mouse interfaces and wireless COL08 must be rejected
        Assert.IsFalse(HidModeKeyWatcher.IsNitroSpecialKeyPath(
            @"\\?\hid#vid_04f2&pid_0123&mi_00#7&123456&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}\kbd"));
        Assert.IsFalse(HidModeKeyWatcher.IsNitroSpecialKeyPath(
            @"\\?\hid#vid_04f2&pid_0123&mi_01#7&123456&0&0000#{378de44c-56ef-11d1-bc8c-00a0c91405dd}\mou"));
        Assert.IsFalse(HidModeKeyWatcher.IsNitroSpecialKeyPath(
            @"\\?\hid#acpi#1025174b&col08#4&123456&0&0007#{4d1e55b2-f16f-11cf-88cb-001111000030}"));
        Assert.IsFalse(HidModeKeyWatcher.IsNitroSpecialKeyPath(""));
    }

    [TestMethod]
    public void IsNitroSpecialKeyCaps_RequiresUsagePage0088Usage0001AndAtLeast3ByteInputReport()
    {
        Assert.IsTrue(HidModeKeyWatcher.IsNitroSpecialKeyCaps(0x0088, 0x0001, 3));
        Assert.IsTrue(HidModeKeyWatcher.IsNitroSpecialKeyCaps(0x0088, 0x0001, 8));

        Assert.IsFalse(HidModeKeyWatcher.IsNitroSpecialKeyCaps(0x0088, 0x0002, 8));
        Assert.IsFalse(HidModeKeyWatcher.IsNitroSpecialKeyCaps(0xFF05, 0x0001, 65));
        Assert.IsFalse(HidModeKeyWatcher.IsNitroSpecialKeyCaps(0x0001, 0x0006, 8));
        Assert.IsFalse(HidModeKeyWatcher.IsNitroSpecialKeyCaps(0x0088, 0x0001, 2));
    }

    [TestMethod]
    public void ClassifyReport_DistinguishesModeFromNitroDashboardBySourceAndPayload()
    {
        // Chicony PHN16-71 Mode key: 04 81 FF -> Mode
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.Mode,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey));

        // NitroSense HID collection: xx 81 FF -> Dashboard (press-only)
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.Dashboard,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.NitroSpecialKey));
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.Dashboard,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x01, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.NitroSpecialKey));

        // Chassis Mode / Turbo key on 1025174B / Nitro EC remains Mode
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.Mode,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x04, 0x85, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.NitroSpecialKey));
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.Mode,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x04, 0x05, 0x01 }, 3, HidModeKeyWatcher.HidReportSource.AcerEc));

        // Brightness and 0xA0 feature channel are never misclassified
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.BrightnessDown,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x04, 0x7D, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.NitroSpecialKey));
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.BrightnessUp,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x04, 0x7C, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.NitroSpecialKey));
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.None,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0xA0, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.NitroSpecialKey));
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.None,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x04, 0x81, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.NitroSpecialKey));
    }

    [TestMethod]
    public void ProcessReport_PressOnlyNitroReport_ActivatesDashboardDiscretelyWithoutRelease()
    {
        int modeCount = 0;
        int dashboardCount = 0;
        var dedup = new HidModeKeyWatcher.DashboardActivationDeduplicator();
        using var watcher = new HidModeKeyWatcher(
            onModeKeyPressed: () => modeCount++,
            onBrightnessDelta: null,
            onDashboardKeyPressed: () => dashboardCount++,
            dashboardDeduplicator: dedup,
            startWatchers: false);

        // Press-only 04 81 FF activates immediately without requiring a release report
        Assert.IsTrue(watcher.ProcessReport(
            new byte[] { 0x04, 0x81, 0xFF }, 3,
            HidModeKeyWatcher.HidReportSource.NitroSpecialKey, nowMs: 1000));
        Assert.AreEqual(1, dashboardCount);
        Assert.AreEqual(0, modeCount);

        // Bounce within 80ms is ignored
        Assert.IsFalse(watcher.ProcessReport(
            new byte[] { 0x04, 0x81, 0xFF }, 3,
            HidModeKeyWatcher.HidReportSource.NitroSpecialKey, nowMs: 1040));
        Assert.AreEqual(1, dashboardCount);

        // Second discrete press-only report after debounce activates again
        Assert.IsTrue(watcher.ProcessReport(
            new byte[] { 0x04, 0x81, 0xFF }, 3,
            HidModeKeyWatcher.HidReportSource.NitroSpecialKey, nowMs: 1200));
        Assert.AreEqual(2, dashboardCount);
    }

    [TestMethod]
    public void RapidPairedTapsAndHidDuringChordProduceOneActionPerPress()
    {
        int dashboard = 0;
        int quickGaming = 0;
        var dedup = new HidModeKeyWatcher.DashboardActivationDeduplicator();
        using var watcher = new HidModeKeyWatcher(() => { }, null, () => dashboard++, dedup, startWatchers: false);
        using var hook = new KeyboardHook(() => dashboard++, null, null, null, null, () => quickGaming++,
            startHook: false, dashboardDeduplicator: dedup);
        bool Hid(long time) => watcher.ProcessReport([0x04, 0x81, 0xFF], 3,
            HidModeKeyWatcher.HidReportSource.NitroSpecialKey, time);
        void Predator(bool down, long time) => hook.ProcessKeyEvent(0xFF, ScPredator, down, !down, time);

        Predator(true, 1000);
        Assert.IsFalse(Hid(1005));
        Predator(false, 1050);
        Assert.AreEqual(1, dashboard);

        // A quick second complete press remains distinct even if its HID report arrives first.
        Assert.IsTrue(Hid(1100));
        Predator(true, 1105);
        Predator(false, 1150);
        Assert.AreEqual(2, dashboard);

        Predator(true, 1300);
        Assert.IsFalse(Hid(1305));
        hook.ProcessKeyEvent(VkG, ScG, true, false, 1750);
        hook.ProcessKeyEvent(VkG, ScG, false, true, 1760);
        Predator(false, 1800);
        Assert.AreEqual(2, dashboard);
        Assert.AreEqual(1, quickGaming);

        Predator(true, 1900);
        hook.ProcessKeyEvent(VkG, ScG, true, false, 1910);
        hook.ProcessKeyEvent(VkG, ScG, false, true, 1920);
        Predator(false, 1950);
        Assert.IsFalse(Hid(1960));
        Assert.AreEqual(2, dashboard);
        Assert.AreEqual(2, quickGaming);
    }

    [TestMethod]
    public void KeyboardHookAndHid_DeduplicateWithinWindow_AndAllowSeparatePresses()
    {
        int dashboardCount = 0;
        int predatorGCount = 0;
        var dedup = new HidModeKeyWatcher.DashboardActivationDeduplicator(windowMs: 400);

        using var watcher = new HidModeKeyWatcher(
            onModeKeyPressed: () => { },
            onBrightnessDelta: null,
            onDashboardKeyPressed: () => dashboardCount++,
            dashboardDeduplicator: dedup,
            startWatchers: false);

        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => dashboardCount++,
            onPredatorNumberPressed: null,
            onPredatorRPressed: null,
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorGPressed: () => predatorGCount++,
            startHook: false,
            dashboardDeduplicator: dedup);

        // 1. HID fires on press at t=1000; KeyboardHook 0x75 release arrives at t=1080 -> deduplicated to 1
        Assert.IsTrue(watcher.ProcessReport(
            new byte[] { 0x04, 0x81, 0xFF }, 3,
            HidModeKeyWatcher.HidReportSource.NitroSpecialKey, nowMs: 1000));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1005));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 1080));
        Assert.AreEqual(1, dashboardCount);

        // 2. KeyboardHook 0x75 release fires at t=2000; late HID report at t=2050 -> deduplicated to +1 (total 2)
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1950));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 2000));
        Assert.IsFalse(watcher.ProcessReport(
            new byte[] { 0x04, 0x81, 0xFF }, 3,
            HidModeKeyWatcher.HidReportSource.NitroSpecialKey, nowMs: 2050));
        Assert.AreEqual(2, dashboardCount);

        // 3. Predator + G chord remains unaffected
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 3000));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 3010));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 3040));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 3060));
        Assert.AreEqual(1, predatorGCount);
        Assert.AreEqual(2, dashboardCount);
    }
}
