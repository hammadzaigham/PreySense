using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Text.Json;
using PreySense.Core.Diagnostics;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class ZpcFanValidationTests
{
    private static readonly FanReferenceIdentity Ph1673Identity =
        new("Predator PH16-73", "V1.53", "1.05");

    private static byte[] GetTurboBaseline132(int variantBit = 0, byte[]? padding11 = null)
    {
        byte[] snap = ZpcFanTableCompiler.EncodeTable(
            ZpcFanReference.GetFactoryTable(ZpcFanProbeTransaction.TurboFanmSlot, variantBit),
            padToSnapshot132: true);
        if (padding11 is not null)
            padding11.CopyTo(snap, ZpcFanProbeTransaction.TableSizeBytes);
        return snap;
    }

    [TestMethod]
    public void TryPlanTurboCpuProbe_PlansSafeSingleByteLowByteProbesForStages1To6_BothVariants()
    {
        var expectedTargets = new (int Stage, ushort Address, byte OriginalByte, byte ProposedByte, int OrigRpm, int PropRpm, int NextRpm)[]
        {
            (1, 0x0812, 0x34, 0x66, 2100, 2150, 2500),
            (2, 0x081D, 0xC4, 0xF6, 2500, 2550, 3100),
            (3, 0x0828, 0x1C, 0x4E, 3100, 3150, 3850),
            (4, 0x0833, 0x0A, 0x3C, 3850, 3900, 4900),
            (5, 0x083E, 0x24, 0x56, 4900, 4950, 5500),
            (6, 0x0849, 0x7C, 0xAE, 5500, 5550, 6000),
        };

        byte[] customPadding = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B];

        for (int variant = 0; variant <= 1; variant++)
        {
            byte[] baseline = GetTurboBaseline132(variant, customPadding);
            foreach (var item in expectedTargets)
            {
                bool ok = ZpcFanProbeTransaction.TryPlanTurboCpuProbe(
                    baseline,
                    ZpcFanProbeTransaction.TurboWmiMode,
                    ZpcFanProbeTransaction.TurboFanmSlot,
                    variant,
                    item.Stage,
                    out ZpcFanProbeTransaction.ProbePlan? plan,
                    out string error);

                Assert.IsTrue(ok, $"Variant {variant} stage {item.Stage} failed: {error}");
                Assert.IsNotNull(plan);
                Assert.AreEqual(item.Address, plan.Address);
                Assert.AreEqual(item.OriginalByte, plan.OriginalByte);
                Assert.AreEqual(item.ProposedByte, plan.ProposedByte);
                Assert.AreEqual(item.OrigRpm, plan.OriginalCpuRpm);
                Assert.AreEqual(item.PropRpm, plan.ProposedCpuRpm);
                Assert.AreEqual(item.NextRpm, plan.NextStageCpuRpm);
                Assert.IsLessThan(plan.NextStageCpuRpm, plan.ProposedCpuRpm);
                Assert.HasCount(ZpcFanProbeTransaction.SnapshotSizeBytes, plan.Baseline132);
                Assert.HasCount(ZpcFanProbeTransaction.SnapshotSizeBytes, plan.Expected132);

                // Verify single-byte diff only, Stage 10 terminal ceiling untouched, and 11 padding bytes preserved verbatim.
                int diffCount = 0;
                for (int i = 0; i < ZpcFanProbeTransaction.SnapshotSizeBytes; i++)
                {
                    if (plan.Baseline132[i] != plan.Expected132[i])
                        diffCount++;
                }
                Assert.AreEqual(1, diffCount);
                CollectionAssert.AreEqual(plan.Baseline132[110..121], plan.Expected132[110..121]);
                CollectionAssert.AreEqual(customPadding, plan.Expected132[121..132]);
            }
        }
    }

    [TestMethod]
    public void TryPlanTurboCpuProbe_RequiresComplete132ByteSnapshot_Rejects121ByteTruncatedSnapshot()
    {
        byte[] truncated121 = ZpcFanTableCompiler.EncodeTable(
            ZpcFanReference.GetFactoryTable(ZpcFanProbeTransaction.TurboFanmSlot, variantBit: 0),
            padToSnapshot132: false);

        Assert.IsFalse(ZpcFanProbeTransaction.TryPlanTurboCpuProbe(
            truncated121,
            ZpcFanProbeTransaction.TurboWmiMode,
            ZpcFanProbeTransaction.TurboFanmSlot,
            variantBit: 0,
            activeStage: 2,
            out _,
            out string error));
        StringAssert.Contains(error, "132-byte");
    }

    [TestMethod]
    public void TryPlanTurboCpuProbe_RejectsStage0_Stages7To9_Stage10_WrongMode_AndModifiedBaseline()
    {
        byte[] baseline = GetTurboBaseline132(0);

        // Stage 0 (lead-in), Stages 7..9 (at 6000 RPM ceiling), and Stage 10 (terminal ceiling) must be rejected.
        foreach (int disallowedStage in new[] { -1, 0, 7, 8, 9, 10, 11 })
        {
            Assert.IsFalse(
                ZpcFanProbeTransaction.TryPlanTurboCpuProbe(
                    baseline, ZpcFanProbeTransaction.TurboWmiMode, ZpcFanProbeTransaction.TurboFanmSlot, 0, disallowedStage,
                    out _, out _),
                $"Stage {disallowedStage} must be rejected.");
        }

        // Wrong WMI mode rejected.
        Assert.IsFalse(ZpcFanProbeTransaction.TryPlanTurboCpuProbe(
            baseline, wmiMode: 0x04, fanm: 0, variantBit: 0, activeStage: 2, out _, out _));

        // Wrong FANM slot rejected.
        Assert.IsFalse(ZpcFanProbeTransaction.TryPlanTurboCpuProbe(
            baseline, wmiMode: 0x05, fanm: 1, variantBit: 0, activeStage: 2, out _, out _));

        // Invalid variant bit rejected.
        Assert.IsFalse(ZpcFanProbeTransaction.TryPlanTurboCpuProbe(
            baseline, wmiMode: 0x05, fanm: 0, variantBit: 2, activeStage: 2, out _, out _));

        // Modified baseline rejected (including Stage 10 modification).
        byte[] modified = baseline.ToArray();
        modified[18] ^= 0x01;
        Assert.IsFalse(ZpcFanProbeTransaction.TryPlanTurboCpuProbe(
            modified, wmiMode: 0x05, fanm: 0, variantBit: 0, activeStage: 2, out _, out _));

        byte[] tamperedStage10 = baseline.ToArray();
        tamperedStage10[117] ^= 0x01;
        Assert.IsFalse(ZpcFanProbeTransaction.TryPlanTurboCpuProbe(
            tamperedStage10, wmiMode: 0x05, fanm: 0, variantBit: 0, activeStage: 2, out _, out _));
    }

    [TestMethod]
    public void Run_HappyPath_WritesSingleByte_VerifiesReadback_Persistence_RpmResponse_AndRestoresExact132Bytes()
    {
        byte[] ecTable = GetTurboBaseline132(variantBit: 1);
        byte[] originalStage10AndPadding = ecTable[110..132].ToArray();
        var writtenBytes = new List<(ushort Address, byte Value)>();

        ZpcFanProbeTransaction.Snapshot Read() =>
            new(ZpcFanProbeTransaction.TurboWmiMode, ZpcFanProbeTransaction.TurboFanmSlot, 1, ActiveStage: 2, ecTable.ToArray());

        bool WriteProposed(ZpcFanProbeTransaction.ProbePlan plan)
        {
            writtenBytes.Add((plan.Address, plan.ProposedByte));
            ecTable[plan.TableOffset] = plan.ProposedByte;
            return true;
        }

        bool WriteRestore(ZpcFanProbeTransaction.ProbePlan plan)
        {
            writtenBytes.Add((plan.Address, plan.OriginalByte));
            ecTable[plan.TableOffset] = plan.OriginalByte;
            return true;
        }

        bool Sample(ZpcFanProbeTransaction.ProbePlan plan)
        {
            Assert.AreEqual(plan.ProposedByte, ecTable[plan.TableOffset]);
            CollectionAssert.AreEqual(originalStage10AndPadding, ecTable[110..132]);
            return true;
        }

        ZpcFanProbeTransaction.Result result = ZpcFanProbeTransaction.Run(
            Read,
            WriteProposed,
            WriteRestore,
            Sample,
            completed => ZpcFanProbeTransaction.EvaluateRpmResponse([2500, 2505], [2545, 2555, 2550], completed));

        Assert.IsTrue(result.WriteAttempted, result.Detail);
        Assert.IsTrue(result.WriteVerified, result.Detail);
        Assert.IsTrue(result.MutationPersisted, result.Detail);
        Assert.IsTrue(result.SamplingCompleted, result.Detail);
        Assert.IsTrue(result.MeasurableRpmResponse, result.Detail);
        Assert.IsTrue(result.Restored, result.Detail);
        Assert.IsNotNull(result.Plan);
        Assert.IsNotNull(result.RpmResponse);
        Assert.AreEqual(48, result.RpmResponse.DeltaMedianCpuRpm);
        Assert.HasCount(2, writtenBytes);
        Assert.AreEqual(((ushort)0x081D, (byte)0xF6), writtenBytes[0]);
        Assert.AreEqual(((ushort)0x081D, (byte)0xC4), writtenBytes[1]);
        CollectionAssert.AreEqual(GetTurboBaseline132(1), ecTable);
        CollectionAssert.AreEqual(originalStage10AndPadding, ecTable[110..132]);
    }

    [TestMethod]
    public void Run_EcRevertsDuringSampling_DistinguishesVerifiedReadbackFromMutationPersistence()
    {
        byte[] ecTable = GetTurboBaseline132(0);

        ZpcFanProbeTransaction.Result result = ZpcFanProbeTransaction.Run(
            () => new(0x05, 0, 0, 2, ecTable.ToArray()),
            plan => { ecTable[plan.TableOffset] = plan.ProposedByte; return true; },
            plan => { ecTable[plan.TableOffset] = plan.OriginalByte; return true; },
            plan =>
            {
                // Simulate EC firmware silently reverting the byte during the 4s sampling window.
                ecTable[plan.TableOffset] = plan.OriginalByte;
                return true;
            },
            completed => ZpcFanProbeTransaction.EvaluateRpmResponse([2500], [2500, 2505], completed));

        Assert.IsTrue(result.WriteAttempted);
        Assert.IsTrue(result.WriteVerified);
        Assert.IsTrue(result.SamplingCompleted);
        Assert.IsFalse(result.MutationPersisted);
        Assert.IsFalse(result.MeasurableRpmResponse);
        Assert.IsTrue(result.Restored);
    }

    [TestMethod]
    public void Run_PaddingByteDriftAfterWrite_FailsWriteVerification()
    {
        byte[] ecTable = GetTurboBaseline132(0);

        ZpcFanProbeTransaction.Result result = ZpcFanProbeTransaction.Run(
            () => new(0x05, 0, 0, 2, ecTable.ToArray()),
            plan =>
            {
                ecTable[plan.TableOffset] = plan.ProposedByte;
                ecTable[125] = 0xAA; // drift in 11-byte trailing padding region
                return true;
            },
            plan => { ecTable[plan.TableOffset] = plan.OriginalByte; return true; },
            _ => true);

        Assert.IsTrue(result.WriteAttempted);
        Assert.IsFalse(result.WriteVerified);
        Assert.IsFalse(result.MutationPersisted);
        Assert.IsFalse(result.SamplingCompleted);
        Assert.IsFalse(result.Restored);
    }

    [TestMethod]
    public void Run_WrongBaseline_RejectsWithoutWriting()
    {
        byte[] modified = GetTurboBaseline132(0);
        modified[5] ^= 0x01;
        int writeCount = 0;

        ZpcFanProbeTransaction.Result result = ZpcFanProbeTransaction.Run(
            () => new(0x05, 0, 0, 2, modified.ToArray()),
            _ => { writeCount++; return true; },
            _ => { writeCount++; return true; },
            _ => true);

        Assert.IsFalse(result.WriteAttempted);
        Assert.IsFalse(result.WriteVerified);
        Assert.IsFalse(result.MutationPersisted);
        Assert.IsFalse(result.SamplingCompleted);
        Assert.IsFalse(result.Restored);
        Assert.AreEqual(0, writeCount);
    }

    [TestMethod]
    public void Run_ThermalAbortDuringSampling_RollsBackAndRestoresExactBaseline()
    {
        byte[] ecTable = GetTurboBaseline132(0);
        int restoreWrites = 0;

        Assert.IsTrue(ZpcFanProbeTransaction.IsThermalSafe(cpuTempC: 72, gpuTempC: 65, dgpuActive: true));
        Assert.IsTrue(ZpcFanProbeTransaction.IsThermalSafe(cpuTempC: 72, gpuTempC: null, dgpuActive: false)); // dGPU confirmed asleep
        Assert.IsFalse(ZpcFanProbeTransaction.IsThermalSafe(cpuTempC: 72, gpuTempC: null, dgpuActive: true)); // dGPU awake -> missing temp forbidden
        Assert.IsFalse(ZpcFanProbeTransaction.IsThermalSafe(cpuTempC: 72, gpuTempC: null, dgpuActive: null)); // dGPU state unknown -> missing temp forbidden
        Assert.IsFalse(ZpcFanProbeTransaction.IsThermalSafe(cpuTempC: 90, gpuTempC: 65, dgpuActive: true));
        Assert.IsFalse(ZpcFanProbeTransaction.IsThermalSafe(cpuTempC: 72, gpuTempC: 90, dgpuActive: true));
        Assert.IsFalse(ZpcFanProbeTransaction.IsThermalSafe(cpuTempC: null, gpuTempC: 50, dgpuActive: true));

        ZpcFanProbeTransaction.Result result = ZpcFanProbeTransaction.Run(
            () => new(0x05, 0, 0, 3, ecTable.ToArray()),
            plan => { ecTable[plan.TableOffset] = plan.ProposedByte; return true; },
            plan => { restoreWrites++; ecTable[plan.TableOffset] = plan.OriginalByte; return true; },
            _ => ZpcFanProbeTransaction.IsThermalSafe(cpuTempC: 91, gpuTempC: 70, dgpuActive: true)); // thermal abort!

        Assert.IsTrue(result.WriteAttempted);
        Assert.IsTrue(result.WriteVerified);
        Assert.IsFalse(result.MutationPersisted);
        Assert.IsFalse(result.SamplingCompleted);
        Assert.IsNull(result.MeasurableRpmResponse);
        Assert.IsTrue(result.Restored);
        Assert.AreEqual(1, restoreWrites);
        CollectionAssert.AreEqual(GetTurboBaseline132(0), ecTable);
    }

    [TestMethod]
    public void Run_WriteMismatch_TriggersRollbackVerificationAndProtectsBaseline()
    {
        byte[] ecTable = GetTurboBaseline132(0);
        int restoreWrites = 0;

        ZpcFanProbeTransaction.Result result = ZpcFanProbeTransaction.Run(
            () => new(0x05, 0, 0, 2, ecTable.ToArray()),
            plan =>
            {
                ecTable[plan.TableOffset] = plan.ProposedByte;
                return false; // simulated driver error after byte landed
            },
            plan =>
            {
                restoreWrites++;
                ecTable[plan.TableOffset] = plan.OriginalByte;
                return true;
            },
            _ => true);

        Assert.IsTrue(result.WriteAttempted);
        Assert.IsFalse(result.WriteVerified);
        Assert.IsFalse(result.MutationPersisted);
        Assert.IsFalse(result.SamplingCompleted);
        Assert.IsTrue(result.Restored);
        Assert.AreEqual(1, restoreWrites);
        CollectionAssert.AreEqual(GetTurboBaseline132(0), ecTable);
    }

    [TestMethod]
    public void Run_ExceptionDuringSampling_StillRestoresExactBaseline()
    {
        byte[] ecTable = GetTurboBaseline132(0);

        ZpcFanProbeTransaction.Result result = ZpcFanProbeTransaction.Run(
            () => new(0x05, 0, 0, 4, ecTable.ToArray()),
            plan => { ecTable[plan.TableOffset] = plan.ProposedByte; return true; },
            plan => { ecTable[plan.TableOffset] = plan.OriginalByte; return true; },
            _ => throw new IOException("Simulated telemetry glitch"));

        Assert.IsTrue(result.WriteAttempted);
        Assert.IsTrue(result.WriteVerified);
        Assert.IsFalse(result.MutationPersisted);
        Assert.IsFalse(result.SamplingCompleted);
        Assert.IsTrue(result.Restored);
        StringAssert.Contains(result.Detail, "Probe interrupted");
        CollectionAssert.AreEqual(GetTurboBaseline132(0), ecTable);
    }

    [TestMethod]
    public void JournalRecovery_ParsesValidJournal_RestoresInterruptedMutation_AndRejectsTamperedJournals()
    {
        byte[] baseline = GetTurboBaseline132(0);
        Assert.IsTrue(ZpcFanProbeTransaction.TryPlanTurboCpuProbe(
            baseline, 0x05, 0, 0, activeStage: 2, out ZpcFanProbeTransaction.ProbePlan? expectedPlan, out string error), error);
        Assert.IsNotNull(expectedPlan);

        var validJournal = new ZpcFanValidation.RecoveryJournal(
            Signature: Ph1673Identity,
            WmiMode: expectedPlan.WmiMode,
            Fanm: expectedPlan.Fanm,
            VariantBit: expectedPlan.VariantBit,
            StageIndex: expectedPlan.StageIndex,
            ChipId: ZpcFanValidation.ExpectedChipId,
            Address: expectedPlan.Address,
            OriginalByte: expectedPlan.OriginalByte,
            ProposedByte: expectedPlan.ProposedByte,
            BaselineHex: Convert.ToHexStringLower(expectedPlan.Baseline132),
            CreatedUtc: DateTime.UtcNow.ToString("O"));

        using (var ms = new MemoryStream(Encoding.UTF8.GetBytes(JsonSerializer.Serialize(validJournal))))
        {
            Assert.IsTrue(ZpcFanValidation.TryParseJournal(ms, Ph1673Identity, out var parsedPlan, out string parseError), parseError);
            Assert.IsNotNull(parsedPlan);

            // 1. Interrupted state (exact single-byte mutation present) -> Restore reverts it.
            byte[] interruptedTable = parsedPlan.Expected132.ToArray();
            int restoreWrites = 0;
            bool recovered = ZpcFanProbeTransaction.Restore(
                () => new(0x05, 0, 0, 2, interruptedTable.ToArray()),
                p => { restoreWrites++; interruptedTable[p.TableOffset] = p.OriginalByte; return true; },
                parsedPlan);
            Assert.IsTrue(recovered);
            Assert.AreEqual(1, restoreWrites);
            CollectionAssert.AreEqual(baseline, interruptedTable);

            // 2. Already-restored state -> Restore succeeds with zero writes.
            int noopWrites = 0;
            bool alreadyClean = ZpcFanProbeTransaction.Restore(
                () => new(0x05, 0, 0, 2, baseline.ToArray()),
                _ => { noopWrites++; return true; },
                parsedPlan);
            Assert.IsTrue(alreadyClean);
            Assert.AreEqual(0, noopWrites);

            // 3. Unrecognized table state -> Restore refuses to overwrite.
            byte[] unknownTable = baseline.ToArray();
            unknownTable[0] ^= 0xFF;
            int refusedWrites = 0;
            bool refused = ZpcFanProbeTransaction.Restore(
                () => new(0x05, 0, 0, 2, unknownTable.ToArray()),
                _ => { refusedWrites++; return true; },
                parsedPlan);
            Assert.IsFalse(refused);
            Assert.AreEqual(0, refusedWrites);
        }

        // Wrong hardware identity rejected.
        var wrongModel = new FanReferenceIdentity("Predator PHN16-71", "V1.20", "1.05");
        using (var ms = new MemoryStream(Encoding.UTF8.GetBytes(JsonSerializer.Serialize(validJournal))))
        {
            Assert.IsFalse(ZpcFanValidation.TryParseJournal(ms, wrongModel, out _, out _));
        }

        // Tampered address (pointing at Stage 10) rejected.
        var tamperedStage10Journal = validJournal with { Address = 0x0875 };
        using (var ms = new MemoryStream(Encoding.UTF8.GetBytes(JsonSerializer.Serialize(tamperedStage10Journal))))
        {
            Assert.IsFalse(ZpcFanValidation.TryParseJournal(ms, Ph1673Identity, out _, out _));
        }

        // Oversized journal rejected.
        using (var huge = new MemoryStream(new byte[5000]))
        {
            Assert.IsFalse(ZpcFanValidation.TryParseJournal(huge, Ph1673Identity, out _, out _));
        }
    }

    [TestMethod]
    public void TryHandleCliArgs_IgnoresUnrelatedArgs_AndRequiresConfirmFlag()
    {
        Assert.IsFalse(ZpcFanValidation.TryHandleCliArgs([], out int exitCode));
        Assert.AreEqual(0, exitCode);

        Assert.IsFalse(ZpcFanValidation.TryHandleCliArgs(["--validate-compass-ec", "--consent"], out exitCode));
        Assert.AreEqual(0, exitCode);

        Assert.IsTrue(ZpcFanValidation.TryHandleCliArgs([ZpcFanValidation.ValidateFlag], out exitCode));
        Assert.AreEqual(2, exitCode);

        Assert.IsTrue(ZpcFanValidation.TryHandleCliArgs([ZpcFanValidation.RecoverFlag], out exitCode));
        Assert.AreEqual(2, exitCode);

        Assert.IsTrue(ZpcFanValidation.TryHandleCliArgs([ZpcFanValidation.DiagnoseActpFlag, "extra-arg"], out exitCode));
        Assert.AreEqual(2, exitCode);
    }
}
