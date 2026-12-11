using PreySense.Core.Configuration;
using PreySense;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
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
    public void ClassifyReport_DistinguishesModeFromDashboardBySourceAndPayload()
    {
        // Chicony PH16-71 Predator key: 04 81 FF -> Dashboard press, 04 00 00 -> DashboardRelease
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.Dashboard,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey));
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.DashboardRelease,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey));

        // NitroSense HID collection: xx 81 FF -> Dashboard (press-only); 04 00 00 -> None
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.Dashboard,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.NitroSpecialKey));
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.Dashboard,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x01, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.NitroSpecialKey));
        Assert.AreEqual(HidModeKeyWatcher.HotkeyKind.None,
            HidModeKeyWatcher.ClassifyReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.NitroSpecialKey));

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
        using var hook = new KeyboardHook(() => dashboard++, action => { if (action == HotkeyAction.Games) quickGaming++; },
            startHook: false, dashboardDeduplicator: dedup);
        bool Hid(long time) => watcher.ProcessReport([0x04, 0x81, 0xFF], 3,
            HidModeKeyWatcher.HidReportSource.NitroSpecialKey, time);
        void Predator(bool down, long time) => hook.ProcessKeyEvent(0xFF, ScPredator, down, !down, time, flags: 1);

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
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            onPredatorChord: action => { if (action == HotkeyAction.Games) predatorGCount++; },
            startHook: false,
            dashboardDeduplicator: dedup);

        // 1. HID fires on press at t=1000; KeyboardHook 0x75 release arrives at t=1080 -> deduplicated to 1
        Assert.IsTrue(watcher.ProcessReport(
            new byte[] { 0x04, 0x81, 0xFF }, 3,
            HidModeKeyWatcher.HidReportSource.NitroSpecialKey, nowMs: 1000));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1005, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 1080, flags: 1));
        Assert.AreEqual(1, dashboardCount);

        // 2. KeyboardHook 0x75 release fires at t=2000; late HID report at t=2050 -> deduplicated to +1 (total 2)
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1950, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 2000, flags: 1));
        Assert.IsFalse(watcher.ProcessReport(
            new byte[] { 0x04, 0x81, 0xFF }, 3,
            HidModeKeyWatcher.HidReportSource.NitroSpecialKey, nowMs: 2050));
        Assert.AreEqual(2, dashboardCount);

        // 3. Predator + G chord remains unaffected
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 3000, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 3010));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 3040));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 3060, flags: 1));
        Assert.AreEqual(1, predatorGCount);
        Assert.AreEqual(2, dashboardCount);
    }

    [TestMethod]
    public void ChiconyPredatorKey_TapActivatesDashboardOnRelease_AndIgnoresStandaloneRelease()
    {
        int modeCount = 0;
        int dashboardCount = 0;
        int brightnessSum = 0;
        var dedup = new HidModeKeyWatcher.DashboardActivationDeduplicator();
        using var watcher = new HidModeKeyWatcher(
            onModeKeyPressed: () => modeCount++,
            onBrightnessDelta: d => brightnessSum += d,
            onDashboardKeyPressed: () => dashboardCount++,
            dashboardDeduplicator: dedup,
            startWatchers: false);

        // Fn+F11 followed by shared 04 00 00 release must NOT activate Dashboard
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x7D, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 500));
        Assert.IsFalse(watcher.ProcessReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 550));
        Assert.AreEqual(-1, brightnessSum);
        Assert.AreEqual(0, dashboardCount);
        Assert.AreEqual(0, modeCount);

        // Press 04 81 FF records hold without firing Dashboard yet; repeated press while held is ignored
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 1000));
        Assert.IsFalse(watcher.ProcessReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 1020));
        Assert.AreEqual(0, dashboardCount);

        // Fast 35ms tap release 04 00 00 activates Dashboard
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 1035));
        Assert.AreEqual(1, dashboardCount);
        Assert.AreEqual(0, modeCount);

        // Contact bounce release within 80ms of previous activation is suppressed
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 1050));
        Assert.IsFalse(watcher.ProcessReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 1070));
        Assert.AreEqual(1, dashboardCount);

        // Distinct tap after 80ms activates again
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 1200));
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 1240));
        Assert.AreEqual(2, dashboardCount);
    }

    [TestMethod]
    public void ChiconyPredatorKey_ChordsWithNumbersRAndG_InvokeShortcutAndSuppressDashboard()
    {
        int dashboardCount = 0;
        int modeCount = 0;
        var numbers = new List<int>();
        var hookDefaults = new PredatorShortcutKeys();
        int overlayCount = 0;
        int quickGamingCount = 0;
        var dedup = new HidModeKeyWatcher.DashboardActivationDeduplicator();

        using var watcher = new HidModeKeyWatcher(
            onModeKeyPressed: () => modeCount++,
            onBrightnessDelta: null,
            onDashboardKeyPressed: () => dashboardCount++,
            dashboardDeduplicator: dedup,
            startWatchers: false);

        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => dashboardCount++,
            onPredatorChord: action =>
            {
                if (action == HotkeyAction.Overlay) overlayCount++;
                else if (action == HotkeyAction.Games) quickGamingCount++;
                else numbers.Add((int)(hookDefaults.Get(action) - '0'));
            },
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            startHook: false,
            dashboardDeduplicator: dedup);

        // Normal 1, R, G when Predator is NOT held are never intercepted
        Assert.IsFalse(hook.ProcessKeyEvent(0x31, 0x02, isKeyDown: true, isKeyUp: false, now: 500));
        Assert.IsFalse(hook.ProcessKeyEvent(0x31, 0x02, isKeyDown: false, isKeyUp: true, now: 520));
        Assert.IsFalse(hook.ProcessKeyEvent(0x52, 0x13, isKeyDown: true, isKeyUp: false, now: 540));
        Assert.IsFalse(hook.ProcessKeyEvent(0x52, 0x13, isKeyDown: false, isKeyUp: true, now: 550));
        Assert.IsFalse(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 560));
        Assert.IsFalse(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 580));

        // Hold Predator (04 81 FF) + top-row 1..5 -> switches modes, consumes keys, suppresses Dashboard on 04 00 00
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 1000));
        for (int n = 1; n <= 5; n++)
        {
            uint vk = (uint)(0x30 + n);
            uint sc = (uint)(0x01 + n);
            Assert.IsTrue(hook.ProcessKeyEvent(vk, sc, isKeyDown: true, isKeyUp: false, now: 1000 + n * 20));
            Assert.IsTrue(hook.ProcessKeyEvent(vk, sc, isKeyDown: true, isKeyUp: false, now: 1005 + n * 20)); // auto-repeat suppressed
            Assert.IsTrue(hook.ProcessKeyEvent(vk, sc, isKeyDown: false, isKeyUp: true, now: 1010 + n * 20));
        }
        Assert.IsFalse(watcher.ProcessReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 1200));
        CollectionAssert.AreEqual(new[] { 1, 2, 3, 4, 5 }, numbers);
        Assert.AreEqual(0, dashboardCount);
        Assert.AreEqual(0, modeCount);

        // Hold Predator (04 81 FF) + R -> overlay shortcut, release suppressed
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 2000));
        Assert.IsTrue(hook.ProcessKeyEvent(0x52, 0x13, isKeyDown: true, isKeyUp: false, now: 2020));
        Assert.IsTrue(hook.ProcessKeyEvent(0x52, 0x13, isKeyDown: false, isKeyUp: true, now: 2040));
        Assert.IsFalse(watcher.ProcessReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 2080));
        Assert.AreEqual(1, overlayCount);
        Assert.AreEqual(0, dashboardCount);

        // Hold Predator (04 81 FF) + G -> Quick Gaming shortcut, release suppressed even if Predator releases before G
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 3000));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 3020));
        Assert.IsFalse(watcher.ProcessReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 3040));
        Assert.IsTrue(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: false, isKeyUp: true, now: 3060));
        Assert.IsFalse(hook.ProcessKeyEvent(VkG, ScG, isKeyDown: true, isKeyUp: false, now: 3080));
        Assert.AreEqual(1, quickGamingCount);
        Assert.AreEqual(0, dashboardCount);

        // Hold timeout (> 5000ms) releases number-key interception and prevents stale tap on late release
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 4000));
        Assert.IsFalse(hook.ProcessKeyEvent(0x31, 0x02, isKeyDown: true, isKeyUp: false, now: 9500));
        Assert.IsFalse(hook.ProcessKeyEvent(0x31, 0x02, isKeyDown: false, isKeyUp: true, now: 9550));
        Assert.IsFalse(watcher.ProcessReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 9600));
        Assert.AreEqual(0, dashboardCount);

        // Disposing watcher clears active HID hold so normal number keys stay unintercepted
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 10000));
        watcher.Dispose();
        Assert.IsFalse(hook.ProcessKeyEvent(0x31, 0x02, isKeyDown: true, isKeyUp: false, now: 10020));
    }

    [TestMethod]
    public void ChiconyPredatorKey_DeduplicatesWithSimultaneousKeyboardHook0x75()
    {
        int dashboardCount = 0;
        var dedup = new HidModeKeyWatcher.DashboardActivationDeduplicator(windowMs: 400);

        using var watcher = new HidModeKeyWatcher(
            onModeKeyPressed: () => { },
            onBrightnessDelta: null,
            onDashboardKeyPressed: () => dashboardCount++,
            dashboardDeduplicator: dedup,
            startWatchers: false);

        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => dashboardCount++,
            onModeKeyPressed: null,
            onBrightnessDelta: null,
            startHook: false,
            dashboardDeduplicator: dedup);

        // Ordering A: KeyboardHook down -> HID down -> KeyboardHook up -> HID up => 1 activation
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 1000, flags: 1));
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 1005));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 1050, flags: 1));
        Assert.IsFalse(watcher.ProcessReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 1055));
        Assert.AreEqual(1, dashboardCount);

        // Ordering B: HID down -> KeyboardHook down -> KeyboardHook up -> HID up => 1 more activation (total 2)
        Assert.IsTrue(watcher.ProcessReport(new byte[] { 0x04, 0x81, 0xFF }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 2000));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: true, isKeyUp: false, now: 2005, flags: 1));
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, ScPredator, isKeyDown: false, isKeyUp: true, now: 2050, flags: 1));
        Assert.IsFalse(watcher.ProcessReport(new byte[] { 0x04, 0x00, 0x00 }, 3, HidModeKeyWatcher.HidReportSource.ChiconyModeKey, nowMs: 2055));
        Assert.AreEqual(2, dashboardCount);
    }

    [TestMethod]
    public async Task StartWatchersAndImmediateDispose_DoesNotThrowUnobservedException()
    {
        Exception? unobserved = null;
        void Handler(object? sender, UnobservedTaskExceptionEventArgs e)
        {
            unobserved = e.Exception;
            e.SetObserved();
        }

        TaskScheduler.UnobservedTaskException += Handler;
        try
        {
            for (int i = 0; i < 10; i++)
            {
                using var watcher = new HidModeKeyWatcher(() => { });
            }

            await Task.Delay(100);
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
            Assert.IsNull(unobserved, unobserved?.ToString());
        }
        finally
        {
            TaskScheduler.UnobservedTaskException -= Handler;
        }
    }
}
