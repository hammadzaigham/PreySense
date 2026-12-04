using System.Buffers.Binary;
using PreySense.Core.Diagnostics;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class CompassFanControllerTests
{
    [TestMethod]
    public void TryCompile_AllowsBroadDefensibleBoundsAndStage10EditingWithoutModeClamping()
    {
        var stages = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(0x01)].ToArray();
        // Balanced factory max is 3350/3400, but ZGRJ allows up to MaxDefensibleCpuRpm/GpuRpm including Stage 10.
        stages[0] = stages[0] with { CpuTargetRpm = 0, GpuTargetRpm = 0 };
        stages[10] = stages[10] with { CpuTargetRpm = 6436, GpuTargetRpm = 6100, CpuFall = 75, GpuFall = 74 };

        Assert.IsTrue(CompassFanTableCompiler.TryCompile(stages, out byte[] table110, out string? error), error);
        Assert.HasCount(110, table110);

        var decoded = CompassFanReference.DecodeTable(table110);
        Assert.AreEqual(0, decoded[0].CpuTargetRpm);
        Assert.AreEqual(0, decoded[0].GpuTargetRpm);
        Assert.AreEqual(6436, decoded[10].CpuTargetRpm);
        Assert.AreEqual(6100, decoded[10].GpuTargetRpm);
        Assert.AreEqual(75, decoded[10].CpuFall);
        Assert.AreEqual(74, decoded[10].GpuFall);
    }

    [TestMethod]
    public void TryCompile_RejectsOutOfBoundsRpmAndInvertedHysteresis()
    {
        var stages = CompassFanReference.Tables[0].ToArray();

        stages[5] = stages[5] with { CpuTargetRpm = CompassFanReference.MaxDefensibleCpuRpm + 1 };
        Assert.IsFalse(CompassFanTableCompiler.TryCompile(stages, out _, out _));

        stages[5] = CompassFanReference.Tables[0][5] with { GpuTargetRpm = CompassFanReference.MaxDefensibleGpuRpm + 1 };
        Assert.IsFalse(CompassFanTableCompiler.TryCompile(stages, out _, out _));

        stages[5] = CompassFanReference.Tables[0][5] with { CpuRise = 60, CpuFall = 61 };
        Assert.IsFalse(CompassFanTableCompiler.TryCompile(stages, out _, out _));
    }

    [TestMethod]
    public void TryCompileProfile_SupportsIndependentCpuAndGpuCurves()
    {
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            HysteresisCelsius = 4,
            DecreaseDelaySeconds = 5,
            LeadInCpuBoostPercent = 0,
            LeadInGpuBoostPercent = 30,
            CpuPoints =
            [
                new FanControlPoint { TempC = 50, TargetRpm = 2000 },
                new FanControlPoint { TempC = 70, TargetRpm = 3500 },
                new FanControlPoint { TempC = 85, TargetRpm = 5200 }
            ],
            GpuPoints =
            [
                new FanControlPoint { TempC = 55, TargetRpm = 2200 },
                new FanControlPoint { TempC = 78, TargetRpm = 4800 }
            ]
        };

        Assert.IsTrue(CompassFanTableCompiler.TryCompileProfile(profile, 0x04, out byte[] table110, out string? error), error);
        var decoded = CompassFanReference.DecodeTable(table110);
        Assert.AreEqual(50, decoded[0].CpuRise);
        Assert.AreEqual(55, decoded[0].GpuRise);
        Assert.AreEqual(2000, decoded[1].CpuTargetRpm);
        Assert.AreEqual(2200, decoded[1].GpuTargetRpm);
        Assert.AreEqual(5200, decoded[3].CpuTargetRpm);
        Assert.AreEqual(4800, decoded[2].GpuTargetRpm);
        Assert.AreEqual(5, decoded[1].TransitionCounter);
    }

    [TestMethod]
    public void BuildSafeWriteOrder_OrdersMultiByteRpmAndActiveStageSafely()
    {
        var baseline = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(0x04)].ToArray();
        byte[] current110 = CompassFanTableCompiler.Compile(baseline);

        // Increase stage 5 CPU RPM (0x0992 -> 0x10FE) and decrease stage 6 CPU RPM (0x0A8C -> 0x0800).
        var target = baseline.ToArray();
        target[5] = target[5] with { CpuTargetRpm = 4350 };
        target[6] = target[6] with { CpuTargetRpm = 2048 };
        byte[] target110 = CompassFanTableCompiler.Compile(target);

        var writes = CompassFanTableCompiler.BuildSafeWriteOrder(current110, target110, activeCpuStage: 5);

        // Stage 6 (inactive) should be written before Stage 5 (active).
        int stage6First = writes.ToList().FindIndex(w => w.Address is >= 0x083C and < 0x0846);
        int stage5First = writes.ToList().FindIndex(w => w.Address is >= 0x0832 and < 0x083C);
        Assert.IsGreaterThanOrEqualTo(0, stage6First);
        Assert.IsGreaterThanOrEqualTo(0, stage5First);
        Assert.IsLessThan(stage5First, stage6First);

        // Stage 6 decreasing (0x0A8C -> 0x0800): low byte (0x0843) before high byte (0x0842).
        int s6Hi = writes.ToList().FindIndex(w => w.Address == 0x0842);
        int s6Lo = writes.ToList().FindIndex(w => w.Address == 0x0843);
        Assert.IsLessThan(s6Hi, s6Lo);

        // Stage 5 increasing (0x0992 -> 0x10FE): high byte (0x0838) before low byte (0x0839).
        int s5Hi = writes.ToList().FindIndex(w => w.Address == 0x0838);
        int s5Lo = writes.ToList().FindIndex(w => w.Address == 0x0839);
        Assert.IsLessThan(s5Lo, s5Hi);
    }

    [TestMethod]
    public void ApplyTransaction_PreservesTrailingBytesAndRollsBackOnReadbackOrModeConflict()
    {
        var factory = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(0x04)].ToArray();
        byte[] baseline110 = CompassFanTableCompiler.Compile(factory);
        byte[] baseline132 = new byte[132];
        baseline110.CopyTo(baseline132, 0);
        // Non-zero trailing 22 bytes must be preserved verbatim.
        baseline132[110] = 0xAA;
        baseline132[131] = 0x55;

        var modified = factory.ToArray();
        modified[5] = modified[5] with { CpuTargetRpm = 4350 };
        byte[] target110 = CompassFanTableCompiler.Compile(modified);

        // 1. Success path preserves trailing 22 bytes.
        byte[] live = baseline132.ToArray();
        var ok = CompassFanController.ApplyTransaction(
            0x04,
            target110,
            () => new CompassFanSnapshot(0x04, 2, 5, live.ToArray()),
            (addr, val) => { live[addr - 0x0800] = val; return true; });
        Assert.IsTrue(ok.Success);
        Assert.IsTrue(ok.WriteAccepted);
        Assert.IsTrue(ok.ReadbackVerified);
        Assert.AreEqual((byte)0xAA, live[110]);
        Assert.AreEqual((byte)0x55, live[131]);
        Assert.AreEqual(4350, BinaryPrimitives.ReadUInt16BigEndian(live.AsSpan(56, 2)));

        // 2. Partial write failure triggers exact restoration.
        live = baseline132.ToArray();
        int writeCount = 0;
        var partialFail = CompassFanController.ApplyTransaction(
            0x04,
            target110,
            () => new CompassFanSnapshot(0x04, 2, 5, live.ToArray()),
            (addr, val) =>
            {
                writeCount++;
                if (writeCount == 2) return false;
                live[addr - 0x0800] = val;
                return true;
            });
        Assert.IsFalse(partialFail.Success);
        Assert.IsFalse(partialFail.WriteAccepted);
        Assert.IsTrue(partialFail.Restored);
        CollectionAssert.AreEqual(baseline132, live);

        // 3. Mode conflict during write triggers rollback if mode reverts or reports failure cleanly.
        live = baseline132.ToArray();
        int reads = 0;
        var modeConflict = CompassFanController.ApplyTransaction(
            0x04,
            target110,
            () =>
            {
                reads++;
                byte mode = reads == 2 ? (byte)0x05 : (byte)0x04;
                byte slot = reads == 2 ? (byte)3 : (byte)2;
                return new CompassFanSnapshot(mode, slot, 5, live.ToArray());
            },
            (addr, val) => { live[addr - 0x0800] = val; return true; });
        Assert.IsFalse(modeConflict.Success);
        Assert.IsTrue(modeConflict.Restored);
        CollectionAssert.AreEqual(baseline132, live);
    }

    [TestMethod]
    public void EvaluateVerdict_DoesNotInvalidateValidRpmResponseOnPostRestorationStageShift()
    {
        var verdict = CompassFanValidation.EvaluateVerdict(
            isRecovery: false,
            writeAttempted: true,
            writeAccepted: true,
            readbackVerified: true,
            mutationPersisted: true,
            baselineSamplingCompleted: true,
            modifiedSamplingCompleted: true,
            restoredSamplingCompleted: false,
            baselineStageConsistent: true,
            modifiedStageConsistent: true,
            restoredStageConsistent: false,
            postRestorationStageChanged: true,
            exactRestoration: true,
            baselineRpm: 3782,
            modifiedCpuRpms: [4312, 4321]);

        Assert.AreEqual("readback-verified", verdict.WriteOutcome);
        Assert.IsTrue(verdict.WriteAccepted);
        Assert.IsTrue(verdict.ReadbackVerified);
        Assert.IsTrue(verdict.MutationPersisted);
        Assert.AreEqual("rise-observed", verdict.RpmResponse);
        Assert.IsTrue(verdict.ExactRestoration);
        Assert.IsTrue(verdict.StageConsistency.PostRestorationStageChanged);
        Assert.IsFalse(verdict.SamplingCompleteness.RestoredSamplingCompleted);
    }
}
