using System.Drawing;
using System.Drawing.Imaging;
using System.Windows.Forms;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Overlay;

namespace PreySense.Tests;

[TestClass]
public class OverlayAppearanceTests
{
    [TestMethod]
    public void JsonAppearance_RoundTripsAndUiStyleUpdatesPreserveIt()
    {
        string path = Path.Combine(Path.GetTempPath(), "PreySenseAppearance-" + Guid.NewGuid() + ".json");
        try
        {
            var store = new ConfigurationService(path);
            store.Update(config =>
            {
                config.Overlay.BackgroundColorHex = "#102030";
                config.Overlay.CpuTextColorHex = "#aAbBcC";
                config.Overlay.GpuTextColorHex = "#FF8800";
                config.Overlay.CornerRadiusPixels = 10;
                config.Overlay.ShowBackgroundShading = true;
                config.Overlay.Orientation = OverlayOrientation.Vertical;
                config.Overlay.Slots =
                [
                    new() { Row = 0, Column = 0, CpuMetric = "Usage", GpuMetric = "Usage", ShowGraph = true },
                    new() { Row = 0, Column = 1, CpuMetric = "Temperature", GpuMetric = "Temperature" },
                ];
                config.Overlay.ShowHeaders = false;
            });
            store.Update(config => config.Overlay.ScalePercent = 125);
            var saved = store.Reload().Overlay;
            Assert.AreEqual("#102030", saved.BackgroundColorHex);
            Assert.AreEqual("#aAbBcC", saved.CpuTextColorHex);
            Assert.AreEqual("#FF8800", saved.GpuTextColorHex);
            Assert.AreEqual(10, saved.CornerRadiusPixels);
            Assert.IsTrue(saved.ShowBackgroundShading);
            Assert.AreEqual(OverlayOrientation.Vertical, saved.Orientation);
            Assert.AreEqual(2, saved.Columns);
            Assert.AreEqual(2, saved.Rows);
            Assert.IsTrue(saved.Slots[0].ShowGraph);
            Assert.IsFalse(saved.Slots[1].ShowGraph);
            Assert.IsFalse(saved.ShowHeaders);
            Assert.IsFalse(saved.Clone().ShowHeaders);
        }
        finally { if (File.Exists(path)) File.Delete(path); }
    }

    [TestMethod]
    public void CpuThrottleReasonText_FormatsLivePackageThrottleBits()
    {
        Assert.AreEqual("-", CpuThrottleReasonText.Format(null));
        Assert.AreEqual("None", CpuThrottleReasonText.Format(0));
        Assert.AreEqual("Pwr", CpuThrottleReasonText.Format(0x400));
        Assert.AreEqual("Thrm", CpuThrottleReasonText.Format(0x001));
        Assert.AreEqual("PROCHOT", CpuThrottleReasonText.Format(0x004));
        Assert.AreEqual("Pwr/Thrm/PROCHOT", CpuThrottleReasonText.Format(0x405));

        // Sticky log bits (e.g. 0x002, 0x008, 0x800) must be masked out by DecodePackageThrottleReasons.
        Assert.AreEqual(0x405UL, CpuTelemetryReader.DecodePackageThrottleReasons(0xC0FUL));
    }

    [TestMethod]
    [DataRow("#FFF")]
    [DataRow("#00000000")]
    [DataRow("#GG0000")]
    [DataRow("red")]
    [DataRow(null)]
    public void InvalidColors_AreRejected(string? color)
    {
        var config = new PreySenseConfig();
        config.Overlay.CpuTextColorHex = color!;
        Assert.Throws<ArgumentException>(() => ConfigurationService.Validate(config));
    }

    [TestMethod]
    [DataRow(-1)]
    [DataRow(17)]
    public void OutOfRangeGeometry_IsRejected(int radius)
    {
        var config = new PreySenseConfig();
        config.Overlay.CornerRadiusPixels = radius;
        Assert.Throws<ArgumentOutOfRangeException>(() => ConfigurationService.Validate(config));
    }

    [TestMethod]
    public void RoundedOverlayPaint_LeavesAllFourCornerPixelsTransparent()
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        typeof(HardwareOverlay).GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Usage" });
        typeof(HardwareOverlay).GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None" });
        using var bitmap = new Bitmap(350, 100, PixelFormat.Format32bppArgb);
        using var graphics = Graphics.FromImage(bitmap);
        overlay.Paint(graphics);
        Assert.AreEqual(0, bitmap.GetPixel(0, 0).A);
        Assert.AreEqual(0, bitmap.GetPixel(overlay.Width - 1, 0).A);
        Assert.AreEqual(0, bitmap.GetPixel(0, overlay.Height - 1).A);
        Assert.AreEqual(0, bitmap.GetPixel(overlay.Width - 1, overlay.Height - 1).A);
        Assert.IsGreaterThan(0, (int)bitmap.GetPixel(overlay.Width / 2, overlay.Height / 2).A);
    }

    [TestMethod]
    [DataRow(0, 50)]
    [DataRow(20, 50)]
    [DataRow(80, 100)]
    public void BackgroundOpacity_DoesNotFadeOpaqueText(int backgroundOpacity, int scale)
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        typeof(HardwareOverlay).GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Temperature" });
        typeof(HardwareOverlay).GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None" });
        typeof(HardwareOverlay).GetField("_scalePercent", flags)!.SetValue(overlay, scale);
        typeof(HardwareOverlay).GetMethod("ApplyColors", flags)!.Invoke(overlay,
            [new OverlayConfig { BackgroundAlphaPercent = backgroundOpacity, TextAlphaPercent = 100 }]);
        using var bitmap = new Bitmap(1200, 300, PixelFormat.Format32bppPArgb);
        using var graphics = Graphics.FromImage(bitmap);
        overlay.Paint(graphics);
        int opaqueGlyphPixels = 0;
        for (int y = 0; y < overlay.Height; y++)
            for (int x = 0; x < overlay.Width; x++)
                if (bitmap.GetPixel(x, y).A == 255) opaqueGlyphPixels++;
        Assert.IsGreaterThan(0, opaqueGlyphPixels, "Text must remain opaque even on a fully transparent background.");
        Assert.AreEqual(System.Drawing.Text.TextRenderingHint.AntiAliasGridFit, graphics.TextRenderingHint);
    }

    [TestMethod]
    public void VerticalOverlay_LayoutHeadersAndLabels()
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        typeof(HardwareOverlay).GetField("_orientation", flags)!.SetValue(overlay, OverlayOrientation.Vertical);
        typeof(HardwareOverlay).GetField("_columns", flags)!.SetValue(overlay, 2);
        typeof(HardwareOverlay).GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Temperature", "None", "Usage", "None" });
        typeof(HardwareOverlay).GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None", "Temperature", "None", "Usage" });
        typeof(HardwareOverlay).GetField("_slotRows", flags)!.SetValue(overlay, new int?[] { 0, 0, 1, 1 });
        typeof(HardwareOverlay).GetField("_slotCols", flags)!.SetValue(overlay, new int?[] { 0, 1, 0, 1 });
        var compute = typeof(HardwareOverlay).GetMethod("ComputeOverlayLayout", flags)!;

        typeof(HardwareOverlay).GetField("_showHeaders", flags)!.SetValue(overlay, true);
        object withHeaders = compute.Invoke(overlay, [2.0f])!;
        var layoutType = withHeaders.GetType();
        Assert.AreEqual(2, (int)layoutType.GetProperty("SlotsPerRow")!.GetValue(withHeaders)!);
        Assert.IsTrue((bool)layoutType.GetProperty("ShowHeaders")!.GetValue(withHeaders)!);
        Assert.IsTrue((bool)layoutType.GetProperty("ShowLabels")!.GetValue(withHeaders)!,
            "Vertical orientation shows metric labels by default.");
        Assert.IsGreaterThan(0, (int)layoutType.GetProperty("DeviceHeaderHeight")!.GetValue(withHeaders)!);
        var panels = (List<Rectangle>)layoutType.GetProperty("TextPanelRects")!.GetValue(withHeaders)!;
        // 2 header chips + 2 label chips + 4 metric chips
        Assert.HasCount(8, panels);
        Assert.IsGreaterThan(
            ((Rectangle)layoutType.GetProperty("TextPanelRect")!.GetValue(withHeaders)!).Left,
            panels[0].Left,
            "Header chips start at value columns, not over the label column.");
        // Metric chips on the same row are separate (not one shared row background).
        Assert.IsGreaterThan(panels[3].Right, panels[4].Left);

        typeof(HardwareOverlay).GetField("_showHeaders", flags)!.SetValue(overlay, false);
        object layout = compute.Invoke(overlay, [2.0f])!;
        Assert.IsFalse((bool)layoutType.GetProperty("ShowHeaders")!.GetValue(layout)!);
        Assert.IsTrue((bool)layoutType.GetProperty("ShowLabels")!.GetValue(layout)!,
            "Labels stay on in vertical even when headers are hidden.");
        Assert.AreEqual(0, (int)layoutType.GetProperty("DeviceHeaderHeight")!.GetValue(layout)!);
        Assert.HasCount(6, (List<Rectangle>)layoutType.GetProperty("TextPanelRects")!.GetValue(layout)!);

        typeof(HardwareOverlay).GetField("_showLabels", flags)!.SetValue(overlay, false);
        object withoutLabels = compute.Invoke(overlay, [2.0f])!;
        Assert.IsFalse((bool)layoutType.GetProperty("ShowLabels")!.GetValue(withoutLabels)!);
        Assert.HasCount(4, (List<Rectangle>)layoutType.GetProperty("TextPanelRects")!.GetValue(withoutLabels)!);

        var descLabel = typeof(HardwareOverlay).GetMethod("DescriptiveLabel", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static)!;
        Assert.AreEqual("Tmp", (string)descLabel.Invoke(null, ["Temperature", false])!);
        Assert.AreEqual("Tmp", (string)descLabel.Invoke(null, ["Temperature", true])!);
        Assert.AreEqual("Usg", (string)descLabel.Invoke(null, ["Usage", false])!);
        Assert.AreEqual("Clk", (string)descLabel.Invoke(null, ["Effective Clock", false])!);
        Assert.AreEqual("Clk", (string)descLabel.Invoke(null, ["Clock", true])!);
        Assert.AreEqual("Vlt", (string)descLabel.Invoke(null, ["Voltage", true])!);
        Assert.AreEqual("Lmt", (string)descLabel.Invoke(null, ["Power Limit", true])!);
        Assert.AreEqual("Cap", (string)descLabel.Invoke(null, ["PerfCap Reason", true])!);
    }

    [TestMethod]
    public void OverlayGridSlots_RoundTripAndComputeExplicitCellLayout()
    {
        string path = Path.Combine(Path.GetTempPath(), "PreySenseGrid-" + Guid.NewGuid() + ".json");
        try
        {
            var store = new ConfigurationService(path);
            store.Update(config =>
            {
                config.Overlay.Slots =
                [
                    new OverlaySlotConfig { CpuMetric = "Temperature", GpuMetric = "None", Row = 0, Column = 0 },
                    new OverlaySlotConfig { CpuMetric = "None", GpuMetric = "Usage", Row = 1, Column = 1 }
                ];
            });
            var saved = store.Reload().Overlay;
            Assert.AreEqual(2, saved.Rows);
            Assert.AreEqual(2, saved.Columns);
            Assert.HasCount(2, saved.Slots);
            Assert.AreEqual(0, saved.Slots[0].Row);
            Assert.AreEqual(0, saved.Slots[0].Column);
            Assert.AreEqual("Temperature", saved.Slots[0].CpuMetric);
            Assert.AreEqual("Temperature", saved.Slots[0].GpuMetric);
            Assert.AreEqual(0, saved.Slots[1].Row);
            Assert.AreEqual(1, saved.Slots[1].Column);
            Assert.AreEqual("Usage", saved.Slots[1].CpuMetric);
            Assert.AreEqual("Usage", saved.Slots[1].GpuMetric);
        }
        finally { if (File.Exists(path)) File.Delete(path); }

        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        typeof(HardwareOverlay).GetField("_orientation", flags)!.SetValue(overlay, OverlayOrientation.Horizontal);
        typeof(HardwareOverlay).GetField("_columns", flags)!.SetValue(overlay, 2);
        typeof(HardwareOverlay).GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Temperature", "None" });
        typeof(HardwareOverlay).GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None", "Usage" });
        typeof(HardwareOverlay).GetField("_slotRows", flags)!.SetValue(overlay, new int?[] { 0, 1 });
        typeof(HardwareOverlay).GetField("_slotCols", flags)!.SetValue(overlay, new int?[] { 0, 1 });

        object layout = typeof(HardwareOverlay).GetMethod("ComputeOverlayLayout", flags)!.Invoke(overlay, [2.0f])!;
        var layoutType = layout.GetType();
        Assert.AreEqual(2, (int)layoutType.GetProperty("RowCount")!.GetValue(layout)!);
        Assert.AreEqual(2, (int)layoutType.GetProperty("SlotsPerRow")!.GetValue(layout)!);
        int[] colWidths = (int[])layoutType.GetProperty("ColWidths")!.GetValue(layout)!;
        Assert.HasCount(2, colWidths);
        Assert.IsGreaterThan(0, colWidths[0]);
        Assert.IsGreaterThan(0, colWidths[1]);
    }

    [TestMethod]
    public void OverlayMetricCoupling_NormalizesSequentialCoupledSlots()
    {
        var slots = new List<OverlaySlotConfig>
        {
            new() { Row = 0, Column = 0, CpuMetric = "Usage", GpuMetric = "Usage" },
            new() { Row = 0, Column = 1, CpuMetric = "Temperature", GpuMetric = "None" },
            new() { Row = 0, Column = 2, CpuMetric = "None", GpuMetric = "Clock" },
        };

        var coupled = OverlayMetricCoupling.NormalizeToCoupled(slots);
        Assert.HasCount(3, coupled);
        Assert.AreEqual("Usage", coupled[0].CpuMetric);
        Assert.AreEqual("Usage", coupled[0].GpuMetric);
        Assert.AreEqual("Temperature", coupled[1].CpuMetric);
        Assert.AreEqual("Temperature", coupled[1].GpuMetric);
        Assert.AreEqual("Effective Clock", coupled[2].CpuMetric);
        Assert.AreEqual("Clock", coupled[2].GpuMetric);
        Assert.AreEqual(0, coupled[0].Row);
        Assert.AreEqual(0, coupled[0].Column);
        Assert.AreEqual(1, coupled[1].Column);
        Assert.AreEqual(2, coupled[2].Column);
    }

    [TestMethod]
    public void OverlayMetricCoupling_RemovesObsoleteBatteryTempAndHybridThrottleSlots()
    {
        Assert.IsFalse(OverlayMetricCoupling.All.Any(c => c.Id is "Battery Temp" or "Hybrid Throttle"));

        var slots = new List<OverlaySlotConfig>
        {
            new() { Row = 0, Column = 0, CpuMetric = "Battery Temp", GpuMetric = "None" },
            new() { Row = 0, Column = 1, CpuMetric = "Usage", GpuMetric = "Usage" },
            new() { Row = 0, Column = 2, CpuMetric = "Hybrid Throttle", GpuMetric = "None" },
            new() { Row = 0, Column = 3, CpuMetric = "Temperature", GpuMetric = "Temperature" },
        };

        var coupled = OverlayMetricCoupling.NormalizeToCoupled(slots);
        Assert.HasCount(2, coupled);
        Assert.AreEqual("Usage", coupled[0].CpuMetric);
        Assert.AreEqual(0, coupled[0].Column);
        Assert.AreEqual("Temperature", coupled[1].CpuMetric);
        Assert.AreEqual(1, coupled[1].Column);

        var onlyObsolete = OverlayMetricCoupling.NormalizeToCoupled([
            new() { Row = 0, Column = 0, CpuMetric = "Battery Temp", GpuMetric = "None" },
            new() { Row = 0, Column = 1, CpuMetric = "Hybrid Throttle", GpuMetric = "None" },
        ]);
        Assert.HasCount(OverlayConfig.CreateDefaultSlots().Count, onlyObsolete);
    }

    [TestMethod]
    public void OverlayMetricCoupling_ExpandForLayout_BuildsCpuGpuBands()
    {
        var coupled = new List<OverlaySlotConfig>
        {
            new() { Row = 0, Column = 0, CpuMetric = "Power", GpuMetric = "Power" },
            new() { Row = 0, Column = 1, CpuMetric = "Temperature", GpuMetric = "Temperature" },
        };

        var horizontal = OverlayMetricCoupling.ExpandForLayout(coupled, OverlayOrientation.Horizontal);
        Assert.HasCount(4, horizontal);
        Assert.AreEqual(0, horizontal[0].Row);
        Assert.AreEqual(0, horizontal[0].Column);
        Assert.AreEqual("Power", horizontal[0].CpuMetric);
        Assert.AreEqual(1, horizontal[1].Row);
        Assert.AreEqual("Power", horizontal[1].GpuMetric);

        var vertical = OverlayMetricCoupling.ExpandForLayout(coupled, OverlayOrientation.Vertical);
        Assert.HasCount(4, vertical);
        Assert.AreEqual(0, vertical[0].Column);
        Assert.AreEqual("Power", vertical[0].CpuMetric);
        Assert.AreEqual(1, vertical[1].Column);
        Assert.AreEqual("Power", vertical[1].GpuMetric);
        Assert.AreEqual(1, vertical[2].Row);
        Assert.AreEqual("Temperature", vertical[2].CpuMetric);
    }

    [TestMethod]
    public void OverlayMetricCoupling_ExpandForLayout_HidesSuppressedDeviceBands()
    {
        var coupled = new List<OverlaySlotConfig>
        {
            new() { Row = 0, Column = 0, CpuMetric = "Usage", GpuMetric = "Usage" },
        };

        var cpuOnly = OverlayMetricCoupling.ExpandForLayout(coupled, OverlayOrientation.Horizontal, showCpu: true, showGpu: false);
        Assert.HasCount(1, cpuOnly);
        Assert.AreEqual(0, cpuOnly[0].Row);
        Assert.AreEqual("Usage", cpuOnly[0].CpuMetric);

        var gpuOnly = OverlayMetricCoupling.ExpandForLayout(coupled, OverlayOrientation.Horizontal, showCpu: false, showGpu: true);
        Assert.HasCount(1, gpuOnly);
        Assert.AreEqual(0, gpuOnly[0].Row);
        Assert.AreEqual("Usage", gpuOnly[0].GpuMetric);

        var bothOff = OverlayMetricCoupling.ExpandForLayout(coupled, OverlayOrientation.Horizontal, showCpu: false, showGpu: false);
        Assert.HasCount(0, bothOff);
    }

    [TestMethod]
    public void MetricsWindow_ExposesCoupledColumnsWithoutAddRow()
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null && !File.Exists(Path.Combine(dir.FullName, "PreySense.slnx")))
            dir = dir.Parent;
        Assert.IsNotNull(dir);

        string xaml = File.ReadAllText(Path.Combine(dir.FullName, "PreySense.Frontend", "Views", "MetricsWindow.xaml"));
        string settingsXaml = File.ReadAllText(Path.Combine(dir.FullName, "PreySense.Frontend", "Views", "OverlaySettingsWindow.xaml"));
        string cs = File.ReadAllText(Path.Combine(dir.FullName, "PreySense.Frontend", "Views", "MetricsWindow.xaml.cs"));
        string settingsCs = File.ReadAllText(Path.Combine(dir.FullName, "PreySense.Frontend", "Views", "OverlaySettingsWindow.xaml.cs"));

        Assert.Contains("x:Name=\"OverlayTabs\"", xaml);
        Assert.Contains("x:Name=\"PanelAppearanceLayout\"", xaml);
        Assert.Contains("x:Name=\"ButtonAddColumn\"", xaml);
        Assert.DoesNotContain("ButtonAddRow", xaml);
        Assert.DoesNotContain("SlotsHorizontalScroll", xaml);
        Assert.DoesNotContain("ButtonAddSlot", xaml);
        Assert.DoesNotContain("DropdownGraphPlacement", xaml);
        Assert.DoesNotContain("GraphPlacement", cs);
        Assert.Contains("x:Name=\"SliderEntryGap\"", xaml);
        Assert.Contains("x:Name=\"SwitchShowCpuMetrics\"", xaml);
        Assert.Contains("x:Name=\"SwitchShowGpuMetrics\"", xaml);
        Assert.Contains("x:Name=\"SwitchShowHeaders\"", xaml);
        Assert.Contains("SwitchShowLabels", xaml);
        Assert.DoesNotContain("DropdownBackgroundMode", settingsXaml);
        Assert.DoesNotContain("BackgroundMode", settingsCs);
        Assert.Contains("OverlayMetricCoupling", cs);
        Assert.DoesNotContain("ButtonAddRow_Click", cs);
        Assert.DoesNotContain("SlotsHorizontalScroll", cs);
    }

    [TestMethod]
    public void SplitLayout_ProducesOneTextPanelRectPerRow()
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        typeof(HardwareOverlay).GetField("_orientation", flags)!.SetValue(overlay, OverlayOrientation.Horizontal);
        typeof(HardwareOverlay).GetField("_columns", flags)!.SetValue(overlay, 1);
        typeof(HardwareOverlay).GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Temperature", "None" });
        typeof(HardwareOverlay).GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None", "Temperature" });
        typeof(HardwareOverlay).GetField("_slotRows", flags)!.SetValue(overlay, new int?[] { 0, 1 });
        typeof(HardwareOverlay).GetField("_slotCols", flags)!.SetValue(overlay, new int?[] { 0, 0 });

        object layout = typeof(HardwareOverlay).GetMethod("ComputeOverlayLayout", flags)!.Invoke(overlay, [2.0f])!;
        var rects = (List<Rectangle>)layout.GetType().GetProperty("TextPanelRects")!.GetValue(layout)!;
        Assert.HasCount(2, rects);
        Assert.IsGreaterThan(rects[0].Bottom, rects[1].Top);
    }

    [TestMethod]
    public void VerticalOrientation_PlacesFpsOnItsOwnTopRow()
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        typeof(HardwareOverlay).GetField("_orientation", flags)!.SetValue(overlay, OverlayOrientation.Vertical);
        typeof(HardwareOverlay).GetField("_showFps", flags)!.SetValue(overlay, true);
        typeof(HardwareOverlay).GetField("_currentFps", flags)!.SetValue(overlay, 120);
        typeof(HardwareOverlay).GetField("_fpsPositiveSinceTick", flags)!.SetValue(overlay, Environment.TickCount64 - 5000);
        typeof(HardwareOverlay).GetField("_columns", flags)!.SetValue(overlay, 1);
        typeof(HardwareOverlay).GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Temperature", "None" });
        typeof(HardwareOverlay).GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None", "Temperature" });
        typeof(HardwareOverlay).GetField("_slotRows", flags)!.SetValue(overlay, new int?[] { 0, 0 });
        typeof(HardwareOverlay).GetField("_slotCols", flags)!.SetValue(overlay, new int?[] { 0, 1 });

        object layout = typeof(HardwareOverlay).GetMethod("ComputeOverlayLayout", flags)!.Invoke(overlay, [2.0f])!;
        var layoutType = layout.GetType();
        var fpsPanel = (Rectangle)layoutType.GetProperty("FpsPanelRect")!.GetValue(layout)!;
        var textRect = (Rectangle)layoutType.GetProperty("TextPanelRect")!.GetValue(layout)!;
        int metricsOriginY = (int)layoutType.GetProperty("MetricsOriginY")!.GetValue(layout)!;
        Assert.IsGreaterThan(0, fpsPanel.Width);
        Assert.IsGreaterThan(0, fpsPanel.Height);
        Assert.IsGreaterThan(0, metricsOriginY);
        Assert.IsLessThanOrEqualTo(metricsOriginY, fpsPanel.Bottom);
        Assert.IsGreaterThanOrEqualTo(textRect.Top, metricsOriginY);
        Assert.IsLessThan(textRect.Bottom, fpsPanel.Bottom); // FPS row above metrics content
        Assert.AreEqual(0, fpsPanel.Left);
        Assert.AreEqual((int)layoutType.GetProperty("Width")!.GetValue(layout)!, fpsPanel.Width);
    }

    [TestMethod]
    public void SplitLayout_GivesFpsItsOwnCenteredPanel()
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        typeof(HardwareOverlay).GetField("_orientation", flags)!.SetValue(overlay, OverlayOrientation.Horizontal);
        typeof(HardwareOverlay).GetField("_showFps", flags)!.SetValue(overlay, true);
        typeof(HardwareOverlay).GetField("_currentFps", flags)!.SetValue(overlay, 120);
        typeof(HardwareOverlay).GetField("_fpsPositiveSinceTick", flags)!.SetValue(overlay, Environment.TickCount64 - 5000);
        typeof(HardwareOverlay).GetField("_columns", flags)!.SetValue(overlay, 1);
        typeof(HardwareOverlay).GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Temperature", "None" });
        typeof(HardwareOverlay).GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None", "Temperature" });
        typeof(HardwareOverlay).GetField("_slotRows", flags)!.SetValue(overlay, new int?[] { 0, 1 });
        typeof(HardwareOverlay).GetField("_slotCols", flags)!.SetValue(overlay, new int?[] { 0, 0 });

        object layout = typeof(HardwareOverlay).GetMethod("ComputeOverlayLayout", flags)!.Invoke(overlay, [2.0f])!;
        var layoutType = layout.GetType();
        Assert.IsTrue((bool)layoutType.GetProperty("SeparateFpsPanel")!.GetValue(layout)!);
        var fpsPanel = (Rectangle)layoutType.GetProperty("FpsPanelRect")!.GetValue(layout)!;
        var textRect = (Rectangle)layoutType.GetProperty("TextPanelRect")!.GetValue(layout)!;
        var rects = (List<Rectangle>)layoutType.GetProperty("TextPanelRects")!.GetValue(layout)!;
        Assert.IsGreaterThan(0, fpsPanel.Width);
        Assert.IsGreaterThanOrEqualTo(textRect.Height, fpsPanel.Height);
        Assert.IsGreaterThan(fpsPanel.Right, textRect.Left); // metrics start after FPS column
        Assert.HasCount(2, rects);
        Assert.IsGreaterThan(0, (int)layoutType.GetProperty("LeftX")!.GetValue(layout)!);
    }

    [TestMethod]
    public void OverlayColumnsGrowAndShrinkWithLiveValues()
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        typeof(HardwareOverlay).GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Memory", "Usage" });
        typeof(HardwareOverlay).GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None", "None" });
        int? original = HardwareControl.ramUsedMb;
        try
        {
            HardwareControl.ramUsedMb = 1024;
            int narrow = overlay.CalculateOverlaySize(100).Width;
            HardwareControl.ramUsedMb = 128 * 1024;
            Assert.IsGreaterThan(narrow, overlay.CalculateOverlaySize(100).Width);
            HardwareControl.ramUsedMb = 1024;
            Assert.AreEqual(narrow, overlay.CalculateOverlaySize(100).Width);
        }
        finally
        {
            HardwareControl.ramUsedMb = original;
        }
    }

    [TestMethod]
    [DataRow(OverlayOrientation.Horizontal)]
    [DataRow(OverlayOrientation.Vertical)]
    public void OverlayCentersVisibleFpsGlyphs(OverlayOrientation orientation)
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        typeof(HardwareOverlay).GetField("_orientation", flags)!.SetValue(overlay, orientation);
        typeof(HardwareOverlay).GetField("_showFps", flags)!.SetValue(overlay, true);
        typeof(HardwareOverlay).GetField("_currentFps", flags)!.SetValue(overlay, 1200);
        typeof(HardwareOverlay).GetField("_fpsPositiveSinceTick", flags)!.SetValue(overlay, Environment.TickCount64 - 5000);
        typeof(HardwareOverlay).GetField("_columnCpu", flags)!.SetValue(overlay, Array.Empty<string>());
        typeof(HardwareOverlay).GetMethod("ApplyColors", flags)!
            .Invoke(overlay, [new OverlayConfig { BackgroundAlphaPercent = 0, TextAlphaPercent = 100 }]);

        typeof(HardwareOverlay).GetField("_scalePercent", flags)!.SetValue(overlay, 100);
        overlay.Size = overlay.CalculateOverlaySize(100);
        object layout = typeof(HardwareOverlay).GetMethod("ComputeOverlayLayout", flags)!
            .Invoke(overlay, [2.0f])!;
        var panel = (Rectangle)layout.GetType().GetProperty("FpsPanelRect")!.GetValue(layout)!;
        Assert.AreEqual(panel.Size, overlay.Size);
        using var bitmap = new Bitmap(overlay.Width, overlay.Height);
        using var graphics = Graphics.FromImage(bitmap);
        overlay.Paint(graphics);

        int first = bitmap.Height, last = -1;
        for (int y = 0; y < bitmap.Height; y++)
            for (int x = 0; x < bitmap.Width; x++)
                if (bitmap.GetPixel(x, y).A > 128)
                {
                    first = Math.Min(first, y);
                    last = Math.Max(last, y);
                }

        Assert.IsTrue(first > panel.Top && last < panel.Bottom - 1 && first <= last);
        Assert.AreEqual(panel.Top + panel.Height / 2.0, (first + last + 1) / 2.0, 1.0);
    }

    [TestMethod]
    public void GraphSettingSurvivesNormalizationAndDeviceExpansion()
    {
        var slots = OverlayMetricCoupling.NormalizeToCoupled([
            new() { CpuMetric = "Usage", ShowGraph = true },
            new() { CpuMetric = "Temperature" }
        ]);

        foreach (var orientation in new[] { OverlayOrientation.Horizontal, OverlayOrientation.Vertical })
        {
            var expanded = OverlayMetricCoupling.ExpandForLayout(slots, orientation);
            Assert.IsTrue(expanded[0].ShowGraph);
            Assert.IsTrue(expanded[1].ShowGraph);
            Assert.IsFalse(expanded[2].ShowGraph);
            Assert.IsFalse(expanded[3].ShowGraph);
        }
    }

    [TestMethod]
    [DataRow(OverlayOrientation.Horizontal)]
    [DataRow(OverlayOrientation.Vertical)]
    public void OverlayReservesSpaceForGraphInItsOrientation(OverlayOrientation orientation)
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        var type = typeof(HardwareOverlay);
        type.GetField("_orientation", flags)!.SetValue(overlay, orientation);
        type.GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Usage" });
        type.GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None" });
        var original = overlay.CalculateOverlaySize(100);
        type.GetMethod("ConfigureGraphHistories", flags)!.Invoke(overlay,
            [new[] { new OverlaySlotConfig { CpuMetric = "Usage", ShowGraph = true } }]);
        var withGraph = overlay.CalculateOverlaySize(100);
        type.GetField("_showHeaders", flags)!.SetValue(overlay, false);
        var gap = type.GetField("_entryGapPixels", flags)!;
        gap.SetValue(overlay, 0);
        var noGap = overlay.CalculateOverlaySize(100);
        gap.SetValue(overlay, 10);
        var largerGap = overlay.CalculateOverlaySize(100);
        Assert.AreEqual(orientation == OverlayOrientation.Horizontal ? new Size(20, 0) : new Size(0, 20),
            largerGap - noGap);

        if (orientation == OverlayOrientation.Horizontal)
        {
            Assert.AreEqual(original.Width + 140, withGraph.Width);
            Assert.AreEqual(original.Height, withGraph.Height);
        }
        else
        {
            Assert.AreEqual(original.Width, withGraph.Width);
            Assert.AreEqual(original.Height + 48, withGraph.Height);
        }
    }

    [TestMethod]
    public void VerticalGraphPaintsDistinctTracesAndFillAcrossLabelArea()
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        var type = typeof(HardwareOverlay);
        type.GetField("_orientation", flags)!.SetValue(overlay, OverlayOrientation.Vertical);
        type.GetField("_scalePercent", flags)!.SetValue(overlay, 100);
        type.GetField("_showFps", flags)!.SetValue(overlay, false);
        type.GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Usage", "None" });
        type.GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None", "Usage" });
        type.GetField("_slotRows", flags)!.SetValue(overlay, new int?[] { 0, 0 });
        type.GetField("_slotCols", flags)!.SetValue(overlay, new int?[] { 0, 1 });
        type.GetMethod("ApplyColors", flags)!.Invoke(overlay,
            [new OverlayConfig { Theme = OverlayTheme.Dark, BackgroundAlphaPercent = 0, TextAlphaPercent = 100 }]);
        type.GetMethod("ConfigureGraphHistories", flags)!.Invoke(overlay,
            [new[] { new OverlaySlotConfig { ShowGraph = true }, new OverlaySlotConfig { ShowGraph = true } }]);
        var histories = (Dictionary<(string, bool), Queue<float>>)type.GetField("_graphHistories", flags)!.GetValue(overlay)!;
        for (int i = 0; i < 60; i++)
        {
            histories[("Usage", false)].Enqueue(75);
            histories[("Usage", true)].Enqueue(35);
        }

        overlay.Size = overlay.CalculateOverlaySize(100);
        object layout = type.GetMethod("ComputeOverlayLayout", flags)!.Invoke(overlay, [2.0f])!;
        int valuesStart = (int)layout.GetType().GetProperty("ColumnsStartX")!.GetValue(layout)!;
        using var bitmap = new Bitmap(overlay.Width, overlay.Height);
        using var graphics = Graphics.FromImage(bitmap);
        overlay.Paint(graphics);

        foreach (int startX in new[] { valuesStart / 2, overlay.Width - 13 })
        {
            var pixels = from x in Enumerable.Range(startX, 12)
                         from y in Enumerable.Range(bitmap.Height - 36, 36)
                         select bitmap.GetPixel(x, y);
            Assert.IsTrue(pixels.Any(pixel => pixel.A >= 100 && pixel.G > pixel.R + 70), "CPU line");
            Assert.IsTrue(pixels.Any(pixel => pixel.A >= 100 && pixel.R > pixel.G + 18 && pixel.B > pixel.R + 45), "GPU line");
            Assert.IsTrue(pixels.Any(pixel => pixel.A is > 0 and < 110 && pixel.B > pixel.G + 45), "Dim GPU fill");
        }
    }

    [TestMethod]
    [DataRow(OverlayOrientation.Horizontal)]
    [DataRow(OverlayOrientation.Vertical)]
    public void NativeGraphsUseBothPaletteColorsForEveryPreset(OverlayOrientation orientation)
    {
        const int scale = 150;
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        var type = typeof(HardwareOverlay);
        using var overlay = new PaintableOverlay();
        var slots = OverlayConfig.CreateDefaultSlots();
        foreach (var slot in slots) slot.ShowGraph = true;
        var metrics = OverlayMetricCoupling.ExpandForLayout(slots, orientation);
        type.GetField("_orientation", flags)!.SetValue(overlay, orientation);
        type.GetField("_scalePercent", flags)!.SetValue(overlay, scale);
        type.GetField("_columns", flags)!.SetValue(overlay, orientation == OverlayOrientation.Horizontal ? slots.Count : 2);
        type.GetField("_showFps", flags)!.SetValue(overlay, false);
        type.GetField("_columnCpu", flags)!.SetValue(overlay, metrics.Select(s => s.CpuMetric).ToArray());
        type.GetField("_columnGpu", flags)!.SetValue(overlay, metrics.Select(s => s.GpuMetric).ToArray());
        type.GetField("_slotRows", flags)!.SetValue(overlay, metrics.Select(s => s.Row).ToArray());
        type.GetField("_slotCols", flags)!.SetValue(overlay, metrics.Select(s => s.Column).ToArray());
        type.GetMethod("ConfigureGraphHistories", flags)!.Invoke(overlay, [metrics]);
        var histories = (Dictionary<(string Metric, bool Gpu), Queue<float>>)type.GetField("_graphHistories", flags)!.GetValue(overlay)!;
        foreach (var (key, history) in histories)
        {
            float baseline = key.Metric switch
            {
                "Voltage" => 1.1f, "Effective Clock" or "Clock" => 3200f, "Fan Speed" => 2400f, _ => 65f
            };
            for (int i = 0; i < 60; i++)
            {
                // Usage starts with exactly coincident traces. Later samples split the series.
                float factor = key.Metric == "Usage" && i < 30 ? 1f
                    : (key.Gpu ? 0.72f : 1.1f) + 0.09f * MathF.Sin(i * 0.24f);
                history.Enqueue(baseline * factor);
            }
        }

        string? captureDirectory = Environment.GetEnvironmentVariable("PREYSENSE_OVERLAY_GRAPH_CAPTURES");
        GeneralConfig general = ConfigurationService.Instance.GetCurrent().General;
        foreach (OverlayTheme theme in Enum.GetValues<OverlayTheme>())
        {
            var config = new OverlayConfig { BackgroundAlphaPercent = 78 };
            config.ApplyTheme(theme);
            type.GetMethod("ApplyColors", flags)!.Invoke(overlay, [config]);
            overlay.Size = overlay.CalculateOverlaySize(scale);
            var (cpu, gpu) = ThemePalettes.OverlayGraphs(theme, ThemePalettes.Overlay(theme, general));
            Assert.AreNotEqual(cpu, gpu, theme.ToString());
            using var rendered = new Bitmap(overlay.Width, overlay.Height, PixelFormat.Format32bppPArgb);
            using (var graphics = Graphics.FromImage(rendered))
                overlay.Paint(graphics);

            Assert.IsTrue(ContainsTraceColor(rendered, ColorTranslator.FromHtml(cpu)), $"{theme} {orientation} CPU");
            Assert.IsTrue(ContainsTraceColor(rendered, ColorTranslator.FromHtml(gpu)), $"{theme} {orientation} GPU");
            if (orientation == OverlayOrientation.Vertical)
            {
                object layout = type.GetMethod("ComputeOverlayLayout", flags)!.Invoke(overlay, [3f])!;
                var layoutType = layout.GetType();
                var panel = (Rectangle)layoutType.GetProperty("TextPanelRect")!.GetValue(layout)!;
                var panelRows = (int[])layoutType.GetProperty("RowOffsets")!.GetValue(layout)!;
                // The right portion of this row diverges; the left portion must retain both colors.
                var gap = (int)layoutType.GetProperty("EntryGap")!.GetValue(layout)!;
                const int graphHeight = 18 * 3;
                var overlap = new Rectangle(panel.Left + 4, panel.Top + panelRows[1] - gap - graphHeight,
                    panel.Width / 2 - 8, graphHeight);
                Assert.IsTrue(ContainsTraceColor(rendered, ColorTranslator.FromHtml(cpu), overlap), $"{theme} coincident CPU");
                Assert.IsTrue(ContainsTraceColor(rendered, ColorTranslator.FromHtml(gpu), overlap), $"{theme} coincident GPU");
            }

            if (string.IsNullOrWhiteSpace(captureDirectory)) continue;
            Directory.CreateDirectory(captureDirectory);
            foreach (var (name, color) in new[] { ("bright", Color.FromArgb(230, 234, 240)), ("dark", Color.FromArgb(22, 27, 35)) })
            {
                using var composite = new Bitmap(rendered.Width + 24, rendered.Height + 24);
                using (var graphics = Graphics.FromImage(composite))
                {
                    graphics.Clear(color);
                    graphics.DrawImageUnscaled(rendered, 12, 12);
                }
                composite.Save(Path.Combine(captureDirectory, $"{theme}-{orientation}-{name}.png"), ImageFormat.Png);
            }
        }
    }

    private static bool ContainsTraceColor(Bitmap bitmap, Color expected, Rectangle? area = null)
    {
        var bounds = Rectangle.Intersect(new Rectangle(0, 0, bitmap.Width, bitmap.Height),
            area ?? new Rectangle(0, 0, bitmap.Width, bitmap.Height));
        for (int y = bounds.Top; y < bounds.Bottom; y++)
            for (int x = bounds.Left; x < bounds.Right; x++)
            {
                Color pixel = bitmap.GetPixel(x, y);
                if (pixel.A >= 125 && Math.Abs(pixel.R - expected.R) <= 22 &&
                    Math.Abs(pixel.G - expected.G) <= 22 && Math.Abs(pixel.B - expected.B) <= 22)
                    return true;
            }
        return false;
    }

    [TestMethod]
    public void GraphTraceStaysInsideRoundedBorderAtMaximumScale()
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        var type = typeof(HardwareOverlay);
        type.GetField("_orientation", flags)!.SetValue(overlay, OverlayOrientation.Vertical);
        type.GetField("_scalePercent", flags)!.SetValue(overlay, 200);
        type.GetField("_showFps", flags)!.SetValue(overlay, false);
        type.GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Usage" });
        type.GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None" });
        type.GetMethod("ApplyColors", flags)!.Invoke(overlay,
            [new OverlayConfig { BackgroundAlphaPercent = 0, TextAlphaPercent = 100 }]);
        type.GetMethod("ConfigureGraphHistories", flags)!.Invoke(overlay,
            [new[] { new OverlaySlotConfig { ShowGraph = true } }]);
        var histories = (Dictionary<(string, bool), Queue<float>>)type.GetField("_graphHistories", flags)!.GetValue(overlay)!;
        for (int i = 0; i < 60; i++) histories[("Usage", false)].Enqueue(0);

        overlay.Size = overlay.CalculateOverlaySize(200);
        int bottom = overlay.Height;
        using var bitmap = new Bitmap(overlay.Width + 4, bottom + 4);
        using var graphics = Graphics.FromImage(bitmap);
        overlay.Paint(graphics);

        Assert.IsGreaterThan(0, bitmap.GetPixel(overlay.Width / 2, bottom - 1).A);
        Assert.AreEqual(0, bitmap.GetPixel(overlay.Width / 2, bottom).A, "Trace must stay above the bottom edge.");
        Assert.AreEqual(0, bitmap.GetPixel(0, bottom - 2).A, "Trace must stay inside the rounded corner.");
    }

    [TestMethod]
    public void CommonMetricValuesAndFpsKeepStableWidth()
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        var type = typeof(HardwareOverlay);
        type.GetField("_orientation", flags)!.SetValue(overlay, OverlayOrientation.Horizontal);
        type.GetField("_columnCpu", flags)!.SetValue(overlay, new[] { "Temperature" });
        type.GetField("_columnGpu", flags)!.SetValue(overlay, new[] { "None" });
        type.GetField("_showFps", flags)!.SetValue(overlay, true);
        type.GetField("_fpsPositiveSinceTick", flags)!.SetValue(overlay, Environment.TickCount64 - 5000);
        var fps = type.GetField("_currentFps", flags)!;
        float? oldTemperature = HardwareControl.cpuTemp;
        try
        {
            HardwareControl.cpuTemp = 8;
            fps.SetValue(overlay, 8);
            int narrow = overlay.CalculateOverlaySize(100).Width;

            HardwareControl.cpuTemp = 108;
            fps.SetValue(overlay, 888);
            Assert.AreEqual(narrow, overlay.CalculateOverlaySize(100).Width);

            fps.SetValue(overlay, 1888);
            Assert.IsGreaterThan(narrow, overlay.CalculateOverlaySize(100).Width);
        }
        finally { HardwareControl.cpuTemp = oldTemperature; }
    }

    [TestMethod]
    public void FpsDigitFourKeepsOverlappingStrokesFilled()
    {
        using var overlay = new PaintableOverlay();
        var flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
        var type = typeof(HardwareOverlay);
        type.GetField("_currentFps", flags)!.SetValue(overlay, 4);
        using var font = new Font("Bahnschrift", 54, FontStyle.Bold, GraphicsUnit.Pixel);
        using var glyph = (System.Drawing.Drawing2D.GraphicsPath)type.GetMethod("CreateFpsGlyphs", flags)!
            .Invoke(overlay, [font])!;
        using var alternate = (System.Drawing.Drawing2D.GraphicsPath)glyph.Clone();
        alternate.FillMode = System.Drawing.Drawing2D.FillMode.Alternate;
        using var winding = (System.Drawing.Drawing2D.GraphicsPath)glyph.Clone();
        winding.FillMode = System.Drawing.Drawing2D.FillMode.Winding;
        Rectangle bounds = Rectangle.Ceiling(glyph.GetBounds());
        var overlapPixels = new List<Point>();
        for (int y = bounds.Top; y < bounds.Bottom; y++)
            for (int x = bounds.Left; x < bounds.Right; x++)
                if (winding.IsVisible(x, y) && !alternate.IsVisible(x, y))
                    overlapPixels.Add(new Point(x, y));

        Assert.IsNotEmpty(overlapPixels, "The digit 4 has overlapping outlines.");
        Assert.IsTrue(overlapPixels.All(point => glyph.IsVisible(point)));
    }

    [TestMethod]
    public void FpsOnlyConfigurationAllowsBothDeviceMetricsOff()
    {
        var config = new OverlayConfig { ShowFps = true, ShowCpuMetrics = false, ShowGpuMetrics = false };
        config.EnsureDeviceMetricsVisible();
        Assert.IsFalse(config.ShowCpuMetrics);
        Assert.IsFalse(config.ShowGpuMetrics);

        config.ShowFps = false;
        config.EnsureDeviceMetricsVisible();
        Assert.IsTrue(config.ShowCpuMetrics || config.ShowGpuMetrics);
    }

    private sealed class PaintableOverlay : HardwareOverlay
    {
        public void Paint(Graphics graphics) => PerformPaint(new PaintEventArgs(graphics, Bound));
    }
}
