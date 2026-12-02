using PreySense.Frontend.Views;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class FirmwareStageEditorTests
{
    [TestMethod]
    public void ResetTable_EncodesOriginalFactoryBytesExactly()
    {
        foreach (var factory in FactoryFanReference.AllTables)
        {
            var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
            Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] encoded));
            CollectionAssert.AreEqual(NativeEcFanTableController.EncodeFactoryTable(factory), encoded);
        }
    }

    [TestMethod]
    public void InsertStage_InterpolatesOneEntryAndPreservesExistingStages()
    {
        var factory = FactoryFanReference.GetTable(1);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        stages[0].CpuRiseC = 60;
        stages[0].GpuRiseC = 54;
        stages[1].CpuRiseC = 70;
        stages[1].GpuRiseC = 62;
        stages[1].CpuTargetRpm = 1800;
        stages[1].GpuTargetRpm = 1850;
        stages[2].CpuTargetRpm = 2350;
        stages[2].GpuTargetRpm = 2350;
        var later = stages[2];

        Assert.AreEqual(2, FanCurveWindow.InsertNativeStage(stages, factory, false, 65, 3, 4));
        Assert.AreEqual(11, stages.Count);
        Assert.AreEqual((65, 58), (stages[1].CpuRiseC, stages[1].GpuRiseC));
        Assert.AreEqual((70, 62), (stages[2].CpuRiseC, stages[2].GpuRiseC));
        Assert.AreEqual((2075, 2100), (stages[2].CpuTargetRpm, stages[2].GpuTargetRpm));
        Assert.AreEqual((62, 55, 4), (stages[2].CpuFallC, stages[2].GpuFallC, stages[2].TransitionCounter));
        Assert.AreSame(later, stages[3]);

        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] encoded));
        CollectionAssert.AreEqual(NativeEcFanTableController.EncodeFactoryTable(factory)[^11..], encoded[^11..]);
    }

    [TestMethod]
    public void InsertStage_AtCapacityLeavesAllRowsIntact()
    {
        var factory = FactoryFanReference.GetTable(1);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        for (int index = 0; index < 10; index++)
            stages[index].CpuRiseC = stages[index].GpuRiseC = 40 + index * 5;
        var original = stages.ToArray();

        Assert.AreEqual(-1, FanCurveWindow.InsertNativeStage(stages, factory, true, 43, 3, 255));
        CollectionAssert.AreEqual(original, stages.ToArray());
    }

    [TestMethod]
    public void LinkedTargets_StopTogetherAndKeepTheFactoryDifference()
    {
        Assert.AreEqual((6350, 6400), FanCurveWindow.NativeTargetsAfterDelta(1800, 1850, false, true, 5000, 6800, 6400));
        Assert.AreEqual((0, 50), FanCurveWindow.NativeTargetsAfterDelta(1800, 1850, true, true, -2000, 6800, 6400));
        Assert.AreEqual((1800, 2200), FanCurveWindow.NativeTargetsAfterDelta(1800, 1850, true, false, 350, 6800, 6400));
    }
}
