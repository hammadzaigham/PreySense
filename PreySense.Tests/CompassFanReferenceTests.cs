using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class CompassFanReferenceTests
{
    [TestMethod]
    [DataRow(0, 0, 43, 61)]
    [DataRow(17, 43, 43, 61)]
    [DataRow(24, 61, 60, 61)]
    [DataRow(50, 127, 127, 127)]
    [DataRow(100, 255, 254, 254)]
    public void OemCustomEntryAndUpdatesUseDifferentOutputArithmetic(int percent, int entry, int cpu, int gpu)
    {
        Assert.AreEqual(entry, (int)CompassFanOemOutput.EnterCustom(percent));
        Assert.AreEqual(cpu, (int)CompassFanOemOutput.UpdateCustom(percent, gpu: false));
        Assert.AreEqual(gpu, (int)CompassFanOemOutput.UpdateCustom(percent, gpu: true));
    }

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
    public void NormalCoolingCanAdvanceCpuWhileRetreatingGpuUsingIndependentCounters()
    {
        var performance = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(0x04)];
        var cpu = new CompassFanTransition.FanState(1, 10, 0);
        var gpu = new CompassFanTransition.FanState(7, 0, 5);

        Assert.AreEqual(new CompassFanTransition.CoolingTargets(2, 6, 1900, 2700),
            CompassFanTransition.Evaluate(performance, cpu, gpu, 55, 64));
        Assert.AreEqual(new CompassFanTransition.CoolingTargets(1, 6, 1750, 2700),
            CompassFanTransition.Evaluate(performance, cpu with { RiseCount = 9 }, gpu, 55, 64));
        Assert.AreEqual(new CompassFanTransition.CoolingTargets(2, 7, 1900, 3050),
            CompassFanTransition.Evaluate(performance, cpu, gpu with { FallCount = 4 }, 55, 64));
    }

    [TestMethod]
    public void TickReplaySeparatesCountersAndResetsOnInterruptionAndStageChange()
    {
        var table = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(4)];
        var state = new CompassFanTransition.CoolingState(new(1, 8, 0), new(7, 0, 4));
        var first = CompassFanTransition.AdvanceTick(table, state, 55, 64);
        Assert.AreEqual(new CompassFanTransition.CoolingState(new(1, 9, 0), new(6, 0, 0)), first.State);
        Assert.AreEqual(new CompassFanTransition.CoolingTargets(1, 6, 1750, 2700), first.Targets);

        var second = CompassFanTransition.AdvanceTick(table, first.State, 55, 64);
        Assert.AreEqual(new CompassFanTransition.FanState(2, 0, 0), second.State.Cpu);

        var interrupted = CompassFanTransition.AdvanceTick(table, first.State, 30, 55);
        Assert.AreEqual(new CompassFanTransition.FanState(1, 0, 0), interrupted.State.Cpu);
        var resumed = CompassFanTransition.AdvanceTick(table, interrupted.State, 55, 64);
        Assert.AreEqual(new CompassFanTransition.FanState(1, 1, 0), resumed.State.Cpu);
    }

    [TestMethod]
    public void TickReplayClampsStageAndSaturatesCounter()
    {
        var table = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(4)];
        var state = new CompassFanTransition.CoolingState(new(10, 254, 0), new(0, 0, 0));
        var first = CompassFanTransition.AdvanceTick(table, state, 127, 78);
        Assert.AreEqual(new CompassFanTransition.FanState(10, 255, 0), first.State.Cpu);
        Assert.AreEqual(new CompassFanTransition.FanState(1, 0, 0), first.State.Gpu);
        Assert.AreEqual(first.State.Cpu,
            CompassFanTransition.AdvanceTick(table, first.State, 127, 78).State.Cpu);
    }

    [TestMethod]
    public void OfflineCompilerPreservesBothFanTargetsWithoutTreatingFactoryCeilingAsEncodingLimit()
    {
        var table = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(0x04)].ToArray();
        table[5] = table[5] with { CpuTargetRpm = 5000, GpuTargetRpm = 4800 };
        byte[] encoded = CompassFanTableCompiler.Compile(table);

        CollectionAssert.AreEqual(new byte[] { 0x13, 0x88, 0x12, 0xC0 }, encoded[56..60]);
        CollectionAssert.AreEqual(table, CompassFanReference.DecodeTable(encoded).ToArray());
    }

    [TestMethod]
    public void OfflineCompilerRejectsValuesThatCannotBeRepresented()
    {
        var table = CompassFanReference.Tables[0].ToArray();
        var baseline = table[5];
        Assert.Throws<ArgumentException>(() => CompassFanTableCompiler.Compile(table[..^1]));
        foreach (var invalid in new[]
        {
            baseline with { Index = 4 },
            baseline with { TransitionCounter = 256 },
            baseline with { CpuRise = 128 },
            baseline with { GpuFall = -1 },
            baseline with { CpuTargetRpm = -1 },
            baseline with { GpuTargetRpm = 65536 },
        })
        {
            table[5] = invalid;
            Assert.Throws<ArgumentException>(() => CompassFanTableCompiler.Compile(table));
        }
    }

    [TestMethod]
    [DataRow("Predator PHN16-71", "V1.20", "1.05", true)]
    [DataRow("PHN16-71", "1.20", "1.5", true)]
    [DataRow("Predator PHN16-71", "V1.18", "1.05", true)]
    [DataRow("Predator PHN16-71", null, "1.05", true)]
    [DataRow("Predator PHN16S-71", "V1.20", "1.05", false)]
    [DataRow("Predator PHN16-71", "V1.20", "1.08", false)]
    [DataRow("Predator PHN16-71", "V1.20", null, false)]
    [DataRow("Predator PHN16-71S", "V1.20", "1.05", false)]
    public void FirmwareFamilyQualificationMatchesPhn1671ZgrjEcWithoutExactBiosGate(
        string model, string? bios, string? ec, bool expected)
    {
        var identity = new FanReferenceIdentity(model, bios, ec);
        Assert.AreEqual(expected, CompassFanReference.Matches(identity));
        Assert.AreEqual(expected, FanReferenceResolver.Resolve(identity).HasVerifiedReference);
        if (expected)
        {
            var caps = FanHardwareCapabilities.TryGetVerified(identity);
            Assert.IsNotNull(caps);
            Assert.IsTrue(caps.FirmwareTableSupported);
            Assert.IsTrue(caps.AbsoluteRpmSupported);
            Assert.IsTrue(caps.BelowFactorySupported);
            var auth = FanControlAuthority.Resolve(identity);
            Assert.IsTrue(auth.HasCompleteControl);
        }
        else
        {
            Assert.IsNull(FanHardwareCapabilities.TryGetVerified(identity));
            Assert.AreEqual(FanControlAuthority.None, FanControlAuthority.Resolve(identity));
        }
    }

    [TestMethod]
    public void CompassLayoutSupportsElevenEditableStagesWithoutFilterOrTerminalCeiling()
    {
        var layout = NativeFanTableLayout.Compass;
        Assert.AreEqual(110, layout.RecordCount * layout.RecordSize);
        Assert.AreEqual(11, layout.RecordCount);
        Assert.AreEqual(10, layout.RecordSize);
        Assert.IsTrue(layout.IndependentStages);
        Assert.IsFalse(layout.HasStageFilter);
        Assert.IsFalse(layout.HasTerminalCustomCeiling);
        Assert.AreEqual(11, layout.WritableRecordCount);
        Assert.IsTrue(layout.LeadInTargetEditable);
        Assert.AreEqual(10, layout.EditableGraphBoundaries);
        Assert.AreEqual(10, NativeFanTableLayout.Neo16S.EditableGraphBoundaries);
        Assert.AreEqual(9, NativeFanTableLayout.Emira.EditableGraphBoundaries);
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
