using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class CompassFanReferenceTests
{
    [TestMethod]
    [DataRow(0, 15, 20, 0, 0, 1)]
    [DataRow(0, 10, 58, 0, 0, 1)]
    [DataRow(1, 55, 30, 9, 0, 1)]
    [DataRow(1, 55, 30, 10, 0, 2)]
    [DataRow(1, 1, 53, 0, 9, 1)]
    [DataRow(1, 1, 53, 0, 10, 0)]
    [DataRow(1, 1, 54, 0, 10, 1)]
    [DataRow(10, 127, 20, 0, 0, 10)]
    public void NormalZgrjTransitionUsesInclusiveThresholdsAndEvaluationCounts(
        int stage, int cpu, int gpu, int riseCount, int fallCount, int expected)
    {
        Assert.AreEqual(expected, CompassFanTransition.EvaluateStage(
            CompassFanReference.Tables[0][stage], (byte)cpu, (byte)gpu,
            (byte)riseCount, (byte)fallCount));
    }

    [TestMethod]
    [DataRow(78, 10)]
    [DataRow(77, 9)]
    public void PerformanceTerminalStageCanBeReachedAndRetreatedFrom(int gpuFallTemperature, int expectedStage)
    {
        var performance = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(0x04)];
        Assert.AreEqual(10, CompassFanTransition.EvaluateStage(performance[9], 65, 82, 0, 0));
        Assert.AreEqual(expectedStage, CompassFanTransition.EvaluateStage(
            performance[10], 65, (byte)gpuFallTemperature, 0, 0));
    }

    [TestMethod]
    [DataRow("Predator PHN16-71", "V1.20", "1.05", true)]
    [DataRow("PHN16-71", "1.20", "1.5", true)]
    [DataRow("Predator PHN16S-71", "V1.20", "1.05", false)]
    [DataRow("Predator PHN16-71", "V1.18", "1.05", false)]
    [DataRow("Predator PHN16-71", "V1.20", null, false)]
    [DataRow("Predator PHN16-71S", "V1.20", "1.05", false)]
    public void PreviewMatchesExactIdentityWithoutEnablingControl(string model, string bios, string? ec, bool expected)
    {
        var identity = new FanReferenceIdentity(model, bios, ec);
        Assert.AreEqual(expected, CompassFanReference.Matches(identity));
        Assert.IsFalse(FanReferenceResolver.Resolve(identity).HasVerifiedReference);
        Assert.IsNull(FanHardwareCapabilities.TryGetVerified(identity));
    }

    [TestMethod]
    public void DecodeTableRejectsIncompleteOrMalformedRecords()
    {
        Assert.Throws<ArgumentException>(() => CompassFanReference.DecodeTable(new byte[109]));
        Assert.Throws<ArgumentException>(() => CompassFanReference.DecodeTable(new byte[110]));
    }

    [TestMethod]
    public void FactoryPreviewUsesVerifiedBigEndianTargetsAndReachableThresholds()
    {
        Assert.HasCount(5, CompassFanReference.Tables);
        foreach (var table in CompassFanReference.Tables)
            Assert.HasCount(11, table);
        CollectionAssert.AreEqual(CompassFanReference.Tables[1].ToArray(), CompassFanReference.Tables[4].ToArray());

        var table0 = CompassFanReference.Tables[0];
        Assert.AreEqual(new CompassFanStage(0, 255, 15, 0, 58, 0, 0, 1750), table0[0]);
        var cpu = CompassFanReference.GetRisingCurve(0, gpu: false);
        CollectionAssert.AreEqual(new[] { 15, 55, 60, 64, 68, 72 }, cpu.Temperatures);
        CollectionAssert.AreEqual(new[] { 1750, 1900, 2000, 2250, 2550, 2700 }, cpu.Targets);
        Assert.AreEqual(0, cpu.LeadIn);

        var gpu = CompassFanReference.GetRisingCurve(2, gpu: true);
        Assert.AreEqual(1750, gpu.LeadIn);
        Assert.AreEqual(82, gpu.Temperatures[^1]);
        Assert.AreEqual(4500, gpu.Targets[^1]);
    }
}
