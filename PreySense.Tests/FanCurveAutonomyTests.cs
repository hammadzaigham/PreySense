using PreySense.Frontend.Controls;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class FanCurveAutonomyTests
{
    [TestMethod]
    public void Phn16s71Ec108Authority_HasCompleteControl_AndDoesNotRestrictToFactoryEnvelope()
    {
        var authority = FanControlAuthority.FromCapabilities(FanHardwareCapabilities.Phn16s71Ec108);

        Assert.IsTrue(authority.HasCompleteControl);
        Assert.IsFalse(authority.RestrictToFactoryEnvelope);
        Assert.IsTrue(authority.ZeroRpmSupported);
        Assert.AreEqual(0, authority.SelectableMinCpuRpm);
        Assert.AreEqual(0, authority.SelectableMinGpuRpm);
        Assert.AreEqual(FanHardwareCapabilities.Phn16s71Ec108.MaxCpuRpm, authority.SelectableMaxCpuRpm);
        Assert.AreEqual(FanHardwareCapabilities.Phn16s71Ec108.MaxGpuRpm, authority.SelectableMaxGpuRpm);
    }

    [TestMethod]
    [TestCategory("UI")]
    public void WpfFanCurveControl_WithRestrictBelowFactoryFalse_AllowsBelowAndAboveFactoryWithoutMutatingNeighbors()
    {
        WpfTestApplication.Invoke(() =>
        {
            var control = new WpfFanCurveControl
            {
                UseRpmMode = true,
                RestrictBelowFactory = false,
                MinYValue = 0,
                MaximumRpm = 6800,
                Temperatures = [50, 60, 70, 80],
                Values = [2000, 3000, 4000, 5000],
                FactoryTemperatures = [50, 60, 70, 80],
                FactoryRpms = [2400, 3200, 4200, 5200],
                LeadInFactoryRpm = 2000
            };

            // Set point below factory reference (0 RPM and 1200 RPM) without clamping or mutating neighbors
            control.SetPointValue(1, 1200);
            Assert.AreEqual(1200, control.Values[1]);
            CollectionAssert.AreEqual(new[] { 2000, 1200, 4000, 5000 }, control.Values);

            control.SetPointValue(0, 0);
            Assert.AreEqual(0, control.Values[0]);
            CollectionAssert.AreEqual(new[] { 0, 1200, 4000, 5000 }, control.Values);

            // Set point above factory reference (6800 RPM) without clamping or mutating neighbors
            control.SetPointValue(2, 6800);
            Assert.AreEqual(6800, control.Values[2]);
            CollectionAssert.AreEqual(new[] { 0, 1200, 6800, 5000 }, control.Values);
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void NativeFanStageGraph_ScalesMaximumRpm_ToAccommodateCustomValuesAboveFactoryMax()
    {
        WpfTestApplication.Invoke(() =>
        {
            var graph = new NativeFanStageGraph();
            NativeFanPlotPoint[] factory =
            [
                new(-1, -1, 1800, 1600),
                new(1, 55, 2400, 2200),
                new(2, 75, 4800, 4600)
            ];
            NativeFanPlotPoint[] custom =
            [
                new(-1, -1, 0, 0),
                new(1, 55, 1200, 1000),
                new(2, 75, 7250, 6900)
            ];

            graph.Update(custom, factory, maximumRpm: 6800, selected: 1);

            Assert.AreEqual(7250, graph.MaximumRpm);
        });
    }
}
