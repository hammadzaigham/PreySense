using System.Reflection;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Overlay;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class OverlayEfficiencyTests
{
    private const BindingFlags PrivateInstance = BindingFlags.Instance | BindingFlags.NonPublic;

    [TestMethod]
    public void FpsOnlyOverlayConsumesTheSharedFrameSampleWithoutCopyingOtherSensors()
    {
        TelemetryCoordinator.Reset();
        HardwareControl.ResetMetrics();
        using var overlay = new HardwareOverlay();
        try
        {
            Set(overlay, "_active", true);
            TelemetryCoordinator.SetDemand(TelemetryDemand.MainWindow, true);
            Assert.AreNotEqual(TelemetryMetrics.None, TelemetryCoordinator.RequestedMetrics);
            Deliver(overlay, TelemetrySnapshot.Empty with { IsValid = true, CpuTemp = 67, FramesPerSecond = 60 });
            Assert.IsNull(HardwareControl.cpuTemp, "An FPS-only overlay must ignore another consumer's sensor fields.");
            Assert.AreEqual(60, typeof(HardwareOverlay).GetField("_currentFps", PrivateInstance)!.GetValue(overlay));
        }
        finally { TelemetryCoordinator.Reset(); HardwareControl.ResetMetrics(); }
    }

    [TestMethod]
    public void SensorOverlayPaintsFromSnapshotInsteadOfDuplicateHeartbeatWork()
    {
        TelemetryCoordinator.Reset();
        HardwareControl.ResetMetrics();
        using var overlay = new HardwareOverlay();
        try
        {
            Set(overlay, "_active", true);
            Set(overlay, "_selectedMetrics", TelemetryMetrics.CpuTemperature);
            Deliver(overlay, TelemetrySnapshot.Empty with { IsValid = true, CpuTemp = 67 });
            Assert.AreEqual(67f, HardwareControl.cpuTemp);
        }
        finally { TelemetryCoordinator.Reset(); HardwareControl.ResetMetrics(); }
    }

    [TestMethod]
    public void EnabledGraphCollectsSamplesAfterLoadingSavedSlots()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        using var overlay = new HardwareOverlay();
        try
        {
            store.Update(config =>
            {
                config.Overlay.ShowCpuMetrics = true;
                config.Overlay.ShowGpuMetrics = false;
                config.Overlay.Slots =
                [
                    new() { CpuMetric = "Temperature", GpuMetric = "Temperature", ShowGraph = true }
                ];
            });
            typeof(HardwareOverlay).GetMethod("LoadDisplayConfiguration", PrivateInstance)!.Invoke(overlay, null);
            Set(overlay, "_active", true);
            Deliver(overlay, TelemetrySnapshot.Empty with { IsValid = true, CpuTemp = 67 });
            Deliver(overlay, TelemetrySnapshot.Empty with { IsValid = true, CpuTemp = 70 });

            var field = typeof(HardwareOverlay).GetField("_graphHistories", PrivateInstance)!;
            var histories = (Dictionary<(string, bool), Queue<float>>)field.GetValue(overlay)!;
            Assert.IsTrue(histories.TryGetValue(("Temperature", false), out var history));
            CollectionAssert.AreEqual(new[] { 67f, 70f }, history.ToArray());
        }
        finally
        {
            store.Save(original);
            TelemetryCoordinator.Reset();
            HardwareControl.ResetMetrics();
        }
    }

    [TestMethod]
    public void RestoringOverlayPlacementDoesNotWriteConfiguration()
    {
        var store = ConfigurationService.Instance;
        string path = store.ConfigPath;
        byte[]? before = File.Exists(path) ? File.ReadAllBytes(path) : null;
        DateTime beforeWrite = File.GetLastWriteTimeUtc(path);
        using var overlay = new HardwareOverlay();
        typeof(HardwareOverlay).GetMethod("RestorePosition", PrivateInstance)!.Invoke(overlay,
            new object[] { new OverlayConfig { PositionHorizontal = "Right", PositionVertical = "Bottom" } });
        Assert.AreEqual(before != null, File.Exists(path));
        if (before != null) CollectionAssert.AreEqual(before, File.ReadAllBytes(path));
        Assert.AreEqual(beforeWrite, File.GetLastWriteTimeUtc(path));
    }

    [TestMethod]
    public void PositionPreferenceWhileOverlayStoppedDoesNotConstructAnOverlay()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        var field = typeof(HardwareOverlayManager).GetField("_overlay", BindingFlags.NonPublic | BindingFlags.Static)!;
        Assert.IsNull(field.GetValue(null));
        try
        {
            HardwareOverlayManager.Reposition("Right", "Bottom");
            var overlay = store.GetCurrent().Overlay;
            Assert.AreEqual("Right", overlay.PositionHorizontal);
            Assert.AreEqual("Bottom", overlay.PositionVertical);
            Assert.IsNull(field.GetValue(null), "Changing a stopped overlay's preferences must not allocate a native overlay.");
        }
        finally { store.Save(original); }
    }

    [TestMethod]
    public void FrameCounterAcceptsLastAsyncBatchButExpiresAfterTwoSharedIntervals()
    {
        using var monitor = new EtwFpsMonitor();
        var fields = BindingFlags.Instance | BindingFlags.NonPublic;
        var frames = (long[])typeof(EtwFpsMonitor).GetField("_frameTimes", fields)!.GetValue(monitor)!;
        long frequency = System.Diagnostics.Stopwatch.Frequency;
        long now = System.Diagnostics.Stopwatch.GetTimestamp();
        long newest = now - (long)(frequency * 1.1);
        frames[0] = newest - frequency / 50;
        frames[1] = newest - frequency / 100;
        frames[2] = newest;
        typeof(EtwFpsMonitor).GetField("_framesFilled", fields)!.SetValue(monitor, 3);
        typeof(EtwFpsMonitor).GetField("_frameHead", fields)!.SetValue(monitor, 3);
        Assert.IsTrue(double.IsFinite(monitor.SampleFps()), "Last interval's asynchronous ETW batch is still usable.");
        for (int i = 0; i < 3; i++) frames[i] -= frequency * 2;
        Assert.IsTrue(double.IsNaN(monitor.SampleFps()), "An older batch must become unavailable, not remain frozen.");
    }

    [TestMethod]
    [DataRow(-1920, 0, 2500, -500, -1915)]
    [DataRow(0, 1280, 2000, 500, 5)]
    [DataRow(0, 1280, 300, 2000, 975)]
    [DataRow(-1920, 0, 300, -3000, -1915)]
    public void OverlayPlacement_HandlesOversizedWindowsAndNegativeMonitorCoordinates(
        int start, int end, int length, int requested, int expected)
    {
        var clamp = typeof(HardwareOverlay).GetMethod("ClampToDisplay", BindingFlags.Static | BindingFlags.NonPublic)!;
        Assert.AreEqual(expected, clamp.Invoke(null, [requested, start, end, length]));
    }

    [TestMethod]
    public void OversizedOverlay_RestorePositionDoesNotThrow()
    {
        using var overlay = new HardwareOverlay();
        var bounds = System.Windows.Forms.Screen.PrimaryScreen!.Bounds;
        overlay.Size = new System.Drawing.Size(bounds.Width + 100, bounds.Height + 100);
        typeof(HardwareOverlay).GetMethod("RestorePosition", PrivateInstance)!.Invoke(overlay,
            [new OverlayConfig { PositionHorizontal = "Right", PositionVertical = "Bottom" }]);
        Assert.AreEqual(bounds.Left + 5, overlay.X);
        Assert.AreEqual(bounds.Top + 5, overlay.Y);
    }

    [TestMethod]
    public void TickCore_WhenHidden_StillPollsForegroundWhenEventsUnavailable()
    {
        TelemetryCoordinator.Reset();
        using var overlay = new HardwareOverlay();
        try
        {
            Set(overlay, "_active", true);
            Set(overlay, "_hidden", true);
            Set(overlay, "_lastFgPid", -999);
            Set(overlay, "_ownForeground", false);
            Set(overlay, "_fps", new EtwFpsMonitor());

            typeof(HardwareOverlay).GetMethod("TickCore", PrivateInstance)!.Invoke(overlay, null);

            // Even while hidden, TickCore must poll foreground state when ForegroundWindowEvents is unavailable
            // so foreground transitions and visibility recovery are never gated off.
            int lastFgPid = (int)typeof(HardwareOverlay).GetField("_lastFgPid", PrivateInstance)!.GetValue(overlay)!;
            bool ownForeground = (bool)typeof(HardwareOverlay).GetField("_ownForeground", PrivateInstance)!.GetValue(overlay)!;
            Assert.IsTrue(ownForeground || lastFgPid != -999);
        }
        finally
        {
            TelemetryCoordinator.Reset();
        }
    }

    [TestMethod]
    public void FpsGlyphCache_InvalidatesOnFpsOrScaleChangeAndResetsOnStop()
    {
        using var overlay = new HardwareOverlay();
        var ensureFonts = typeof(HardwareOverlay).GetMethod("EnsureFonts", PrivateInstance)!;
        var ensureFpsGlyphs = typeof(HardwareOverlay).GetMethod("EnsureFpsGlyphs", PrivateInstance)!;
        var fpsBoldField = typeof(HardwareOverlay).GetField("_fpsBold", PrivateInstance)!;
        var cachedGlyphsField = typeof(HardwareOverlay).GetField("_cachedFpsGlyphs", PrivateInstance)!;
        var cachedFpsValueField = typeof(HardwareOverlay).GetField("_cachedFpsValue", PrivateInstance)!;
        var cachedFpsScaleField = typeof(HardwareOverlay).GetField("_cachedFpsScale", PrivateInstance)!;

        ensureFonts.Invoke(overlay, [2.0f]);
        Set(overlay, "_currentFps", 60);
        ensureFpsGlyphs.Invoke(overlay, [fpsBoldField.GetValue(overlay)!, 2.0f]);
        object firstGlyphs = cachedGlyphsField.GetValue(overlay)!;
        Assert.IsNotNull(firstGlyphs);

        // Same FPS and scale reuses cached GraphicsPath.
        ensureFpsGlyphs.Invoke(overlay, [fpsBoldField.GetValue(overlay)!, 2.0f]);
        Assert.AreSame(firstGlyphs, cachedGlyphsField.GetValue(overlay));

        // FPS change invalidates and rebuilds cache.
        Set(overlay, "_currentFps", 120);
        ensureFpsGlyphs.Invoke(overlay, [fpsBoldField.GetValue(overlay)!, 2.0f]);
        object secondGlyphs = cachedGlyphsField.GetValue(overlay)!;
        Assert.AreNotSame(firstGlyphs, secondGlyphs);
        Assert.AreEqual(120, (int)cachedFpsValueField.GetValue(overlay)!);

        // Scale change invalidates and rebuilds cache.
        ensureFonts.Invoke(overlay, [3.0f]);
        ensureFpsGlyphs.Invoke(overlay, [fpsBoldField.GetValue(overlay)!, 3.0f]);
        object thirdGlyphs = cachedGlyphsField.GetValue(overlay)!;
        Assert.AreNotSame(secondGlyphs, thirdGlyphs);
        Assert.AreEqual(3.0f, (float)cachedFpsScaleField.GetValue(overlay)!);

        // StopOverlay disposes and resets the cache.
        overlay.StopOverlay();
        Assert.IsNull(cachedGlyphsField.GetValue(overlay));
        Assert.AreEqual(int.MinValue, (int)cachedFpsValueField.GetValue(overlay)!);
    }

    [TestMethod]
    public void GraphResourceCache_UpdatesWhenThemeColorOrScaleChanges()
    {
        using var overlay = new HardwareOverlay();
        var applyColors = typeof(HardwareOverlay).GetMethod("ApplyColors", PrivateInstance)!;
        var ensureGraph = typeof(HardwareOverlay).GetMethod("EnsureGraphBrushesAndPens", PrivateInstance)!;
        var cpuPenField = typeof(HardwareOverlay).GetField("_cpuGraphPen", PrivateInstance)!;
        var gpuPenField = typeof(HardwareOverlay).GetField("_gpuGraphPen", PrivateInstance)!;

        applyColors.Invoke(overlay, [new OverlayConfig { Theme = OverlayTheme.Dark, TextAlphaPercent = 100 }]);
        ensureGraph.Invoke(overlay, [2.0f]);
        object firstCpuPen = cpuPenField.GetValue(overlay)!;
        object firstGpuPen = gpuPenField.GetValue(overlay)!;
        Assert.IsNotNull(firstCpuPen);
        Assert.IsNotNull(firstGpuPen);

        // Unchanged scale & colors reuse cached pens.
        ensureGraph.Invoke(overlay, [2.0f]);
        Assert.AreSame(firstCpuPen, cpuPenField.GetValue(overlay));
        Assert.AreSame(firstGpuPen, gpuPenField.GetValue(overlay));

        // Scale change rebuilds pens.
        ensureGraph.Invoke(overlay, [3.0f]);
        object scaledCpuPen = cpuPenField.GetValue(overlay)!;
        Assert.AreNotSame(firstCpuPen, scaledCpuPen);

        // Theme/alpha change rebuilds pens.
        applyColors.Invoke(overlay, [new OverlayConfig { Theme = OverlayTheme.Minimal, TextAlphaPercent = 75 }]);
        ensureGraph.Invoke(overlay, [3.0f]);
        Assert.AreNotSame(scaledCpuPen, cpuPenField.GetValue(overlay));
    }

    private static void Set(HardwareOverlay overlay, string field, object value) =>
        typeof(HardwareOverlay).GetField(field, PrivateInstance)!.SetValue(overlay, value);
    private static void Deliver(HardwareOverlay overlay, TelemetrySnapshot snapshot) =>
        typeof(HardwareOverlay).GetMethod("OnTelemetrySnapshot", PrivateInstance)!.Invoke(overlay, new object[] { snapshot });
}
