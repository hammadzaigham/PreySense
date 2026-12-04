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
    [DataRow("external-before")]
    [DataRow("incoherent")]
    [DataRow("external-beyond-prefix")]
    [DataRow("failed-after-own-write")]
    public void RpmTableOwnership_RestoresOnlyItsOwnAttemptedPrefix(string scenario)
    {
        var baseline = new ZpcFanProbeTransaction.Snapshot(0x05, 0, 0, 2, GetTurboBaseline132());
        byte[] candidate = (byte[])baseline.Snapshot132.Clone();
        candidate[18] = 0x98;
        candidate[31] += 10;
        Assert.IsTrue(ZpcFanProbeTransaction.TryPlanRpmTable(baseline, candidate, out var plan, out string? error), error);
        Assert.IsNotNull(plan);

        byte[] current = (byte[])(scenario == "external-before" ? candidate : baseline.Snapshot132).Clone();
        int reads = 0;
        int variant = 0;
        var restoredAddresses = new List<ushort>();
        var result = ZpcFanProbeTransaction.ValidateRpmTableOwnership(plan, Read, Apply, Restore);

        Assert.IsFalse(result.ApplyVerified);
        bool ownedWrite = scenario == "failed-after-own-write";
        Assert.AreEqual(ownedWrite, result.RestoreVerified);
        Assert.AreEqual((scenario is "external-beyond-prefix" or "failed-after-own-write") ? 1 : 0,
            result.WritesAttempted);
        if (ownedWrite)
        {
            CollectionAssert.AreEqual(new ushort[] { 0x081F }, restoredAddresses);
            CollectionAssert.AreEqual(baseline.Snapshot132, current);
        }
        else
        {
            Assert.IsEmpty(restoredAddresses);
        }
        if (scenario is "external-before" or "external-beyond-prefix")
            CollectionAssert.AreEqual(candidate, current);

        ZpcFanProbeTransaction.Snapshot Read()
        {
            if (++reads == 2 && scenario == "incoherent")
                variant = 1;
            return new(0x05, 0, variant, 2, current);
        }

        bool Apply(ZpcFanProbeTransaction.RpmTableByteStep step, ZpcFanProbeTransaction.Snapshot expected)
        {
            CollectionAssert.AreEqual(expected.Snapshot132, current);
            current[step.Address - ZpcFanProbeTransaction.TableBaseAddress] = step.After;
            if (scenario == "external-beyond-prefix")
                candidate.CopyTo(current, 0);
            return false;
        }

        bool Restore(ZpcFanProbeTransaction.RpmTableByteStep step, ZpcFanProbeTransaction.Snapshot expected)
        {
            CollectionAssert.AreEqual(expected.Snapshot132, current);
            restoredAddresses.Add(step.Address);
            current[step.Address - ZpcFanProbeTransaction.TableBaseAddress] = step.Before;
            return true;
        }
    }

    [TestMethod]
    [DataRow("success")]
    [DataRow("partial-write")]
    [DataRow("reload")]
    [DataRow("external-mutation")]
    [DataRow("mode-change")]
    [DataRow("variant-change")]
    public void RpmTablePlan_VerifiesWritesAndRestoresOnlyRecognizedStates(string scenario)
    {
        var baseline = new ZpcFanProbeTransaction.Snapshot(0x05, 0, 0, 2, GetTurboBaseline132());
        byte[] candidate = (byte[])baseline.Snapshot132.Clone();
        // Raise CPU from 2100 to 2200 in Stage 1 and GPU from its factory target by 10 in Stage 2.
        candidate[18] = 0x98;
        candidate[31] += 10;
        Assert.IsTrue(ZpcFanProbeTransaction.TryPlanRpmTable(baseline, candidate, out var plan, out string? error), error);
        Assert.IsNotNull(plan);
        Assert.AreEqual(2, plan.StepCount);

        var current = baseline with { Snapshot132 = (byte[])baseline.Snapshot132.Clone() };
        var reverseOrder = new List<ushort>();
        int writes = 0;
        bool success = ZpcFanProbeTransaction.ApplyRpmTable(plan, () => current, (step, expected) =>
        {
            Assert.AreSame(expected, current);
            current.Snapshot132[step.Address - ZpcFanProbeTransaction.TableBaseAddress] = step.After;
            if (++writes == 2)
            {
                if (scenario == "partial-write")
                    return false;
                if (scenario == "reload")
                    current = baseline with { Snapshot132 = (byte[])baseline.Snapshot132.Clone() };
                if (scenario == "external-mutation")
                    current.Snapshot132[131] ^= 1;
                if (scenario == "mode-change")
                    current = current with { WmiMode = 1, Fanm = 1 };
                if (scenario == "variant-change")
                    current = current with { VariantBit = 1 };
            }
            return true;
        });

        Assert.AreEqual(scenario == "success", success);
        bool restored = ZpcFanProbeTransaction.RestoreRpmTable(plan, () => current, (step, expected) =>
        {
            Assert.AreSame(expected, current);
            reverseOrder.Add(step.Address);
            current.Snapshot132[step.Address - ZpcFanProbeTransaction.TableBaseAddress] = step.Before;
            return true;
        });

        Assert.AreEqual(scenario is "success" or "partial-write" or "reload", restored);
        if (restored)
            CollectionAssert.AreEqual(baseline.Snapshot132, current.Snapshot132);
        if (scenario is "success" or "partial-write")
            CollectionAssert.AreEqual(new ushort[] { 0x0812, 0x081F }, reverseOrder);
        else
            Assert.IsEmpty(reverseOrder);
    }

    [TestMethod]
    [DataRow(32)]
    [DataRow(110)]
    [DataRow(121)]
    public void RpmTablePlan_RejectsChangesToProtectedBytes(int offset)
    {
        var baseline = new ZpcFanProbeTransaction.Snapshot(0x05, 0, 0, 2, GetTurboBaseline132());
        byte[] candidate = (byte[])baseline.Snapshot132.Clone();
        candidate[18] = 0x98;
        candidate[offset] ^= 1;
        Assert.IsFalse(ZpcFanProbeTransaction.TryPlanRpmTable(baseline, candidate, out _, out _));
    }

    [TestMethod]
    public void RpmTablePlan_PreservesIntermediateWordOnTwoByteChange()
    {
        var baseline = new ZpcFanProbeTransaction.Snapshot(0x05, 0, 0, 2, GetTurboBaseline132());
        byte[] candidate = (byte[])baseline.Snapshot132.Clone();
        // 2500 (0x09C4) to 2800 (0x0AF0) via 2544 (0x09F0).
        candidate[28] = 0x0A;
        candidate[29] = 0xF0;
        Assert.IsTrue(ZpcFanProbeTransaction.TryPlanRpmTable(baseline, candidate, out var plan, out string? error), error);
        Assert.IsNotNull(plan);
        Assert.AreEqual(2, plan.StepCount);
        Assert.AreEqual(new ZpcFanProbeTransaction.RpmTableByteStep(0x081D, 0xC4, 0xF0), plan.GetWrite(0));
        Assert.AreEqual(new ZpcFanProbeTransaction.RpmTableByteStep(0x081C, 0x09, 0x0A), plan.GetWrite(1));
    }

    [TestMethod]
    public void RpmTablePlan_RejectsUnsafeIntermediateRpmWord()
    {
        var baseline = new ZpcFanProbeTransaction.Snapshot(0x05, 0, 0, 2, GetTurboBaseline132());
        byte[] candidate = (byte[])baseline.Snapshot132.Clone();
        // 2500 (0x09C4) to 2600 (0x0A28): low-first falls below 2500 and high-first overshoots 2600.
        candidate[28] = 0x0A;
        candidate[29] = 0x28;
        Assert.IsFalse(ZpcFanProbeTransaction.TryPlanRpmTable(baseline, candidate, out _, out string? error));
        StringAssert.Contains(error, "intermediate target");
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

        bool WriteStep(ZpcFanProbeTransaction.ProbePlan plan, ZpcFanProbeTransaction.ByteWriteStep step, byte[] expectedBefore132, bool applying)
        {
            CollectionAssert.AreEqual(expectedBefore132, ecTable);
            byte value = applying ? step.ProposedByte : step.OriginalByte;
            writtenBytes.Add((step.Address, value));
            ecTable[step.TableOffset] = value;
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
            WriteStep,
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
            (_, step, _, applying) => { ecTable[step.TableOffset] = applying ? step.ProposedByte : step.OriginalByte; return true; },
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
            (_, step, _, applying) =>
            {
                ecTable[step.TableOffset] = applying ? step.ProposedByte : step.OriginalByte;
                if (applying) ecTable[125] = 0xAA; // drift in 11-byte trailing padding region
                return true;
            },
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
            (_, _, _, _) => { writeCount++; return true; },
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
            (_, step, _, applying) =>
            {
                if (!applying) restoreWrites++;
                ecTable[step.TableOffset] = applying ? step.ProposedByte : step.OriginalByte;
                return true;
            },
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
            (_, step, _, applying) =>
            {
                if (applying)
                {
                    ecTable[step.TableOffset] = step.ProposedByte;
                    return false; // simulated driver error after byte landed
                }

                restoreWrites++;
                ecTable[step.TableOffset] = step.OriginalByte;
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
            (_, step, _, applying) => { ecTable[step.TableOffset] = applying ? step.ProposedByte : step.OriginalByte; return true; },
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
                (_, step, _, applying) =>
                {
                    Assert.IsFalse(applying);
                    restoreWrites++;
                    interruptedTable[step.TableOffset] = step.OriginalByte;
                    return true;
                },
                parsedPlan);
            Assert.IsTrue(recovered);
            Assert.AreEqual(1, restoreWrites);
            CollectionAssert.AreEqual(baseline, interruptedTable);

            // 2. Already-restored state -> Restore succeeds with zero writes.
            int noopWrites = 0;
            bool alreadyClean = ZpcFanProbeTransaction.Restore(
                () => new(0x05, 0, 0, 2, baseline.ToArray()),
                (_, _, _, _) => { noopWrites++; return true; },
                parsedPlan);
            Assert.IsTrue(alreadyClean);
            Assert.AreEqual(0, noopWrites);

            // 3. Unrecognized table state -> Restore refuses to overwrite.
            byte[] unknownTable = baseline.ToArray();
            unknownTable[0] ^= 0xFF;
            int refusedWrites = 0;
            bool refused = ZpcFanProbeTransaction.Restore(
                () => new(0x05, 0, 0, 2, unknownTable.ToArray()),
                (_, _, _, _) => { refusedWrites++; return true; },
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

    [TestMethod]
    public void TryPlanTurboCpuResponseProbe_Plans500To1000RpmForStages2To6_Prefers1000OnStage4_AndRejectsStage1()
    {
        var expected = new (int Stage, ushort Address, int OrigRpm, int PropRpm, int DeltaRpm)[]
        {
            (2, 0x081C, 2500, 3100, 600),
            (3, 0x0827, 3100, 3850, 750),
            (4, 0x0832, 3850, 4850, 1000),
            (5, 0x083D, 4900, 5500, 600),
            (6, 0x0848, 5500, 6000, 500),
        };

        byte[] customPadding = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB];
        for (int variant = 0; variant <= 1; variant++)
        {
            byte[] baseline = GetTurboBaseline132(variant, customPadding);

            // Stage 1 has only +400 RPM headroom before Stage 2 (2500 RPM) -> below +500..+1,000 RPM threshold.
            Assert.IsFalse(ZpcFanProbeTransaction.TryPlanTurboCpuResponseProbe(
                baseline, 0x05, 0, variant, activeStage: 1, out _, out string stage1Err));
            StringAssert.Contains(stage1Err, "+400 RPM");

            foreach (var item in expected)
            {
                Assert.IsTrue(ZpcFanProbeTransaction.TryPlanTurboCpuResponseProbe(
                    baseline, 0x05, 0, variant, item.Stage, out var plan, out string err), err);
                Assert.IsNotNull(plan);
                Assert.AreEqual("phase2-rpm-response", plan.PhaseName);
                Assert.AreEqual(2, plan.ByteLength);
                Assert.AreEqual(item.Address, plan.Address);
                Assert.AreEqual(item.OrigRpm, plan.OriginalCpuRpm);
                Assert.AreEqual(item.PropRpm, plan.ProposedCpuRpm);
                Assert.AreEqual(item.DeltaRpm, plan.DeltaCpuRpm);
                Assert.IsLessThanOrEqualTo(plan.NextStageCpuRpm, plan.ProposedCpuRpm);
                Assert.HasCount(2, plan.Steps);

                // Every deterministic intermediate step must stay within [prevStage .. min(nextStage, ceiling)] and preserve Stage 10 + padding.
                var factory = ZpcFanReference.GetFactoryTable(0, variant);
                int minBound = factory.Stages[item.Stage - 1].CpuTargetRpm;
                int maxBound = Math.Min(factory.Stages[item.Stage + 1].CpuTargetRpm, factory.CpuCustomCeilingRpm);
                foreach (var step in plan.Steps)
                {
                    Assert.IsGreaterThanOrEqualTo(minBound, step.ResultingCpuRpm,
                        $"Stage {item.Stage} step {step.StepIndex} intermediate RPM {step.ResultingCpuRpm} fell below Stage {item.Stage - 1} ({minBound}).");
                    Assert.IsLessThanOrEqualTo(maxBound, step.ResultingCpuRpm,
                        $"Stage {item.Stage} step {step.StepIndex} intermediate RPM {step.ResultingCpuRpm} exceeded max bound ({maxBound}).");
                    CollectionAssert.AreEqual(baseline[110..121], step.ExpectedAfter132[110..121]);
                    CollectionAssert.AreEqual(customPadding, step.ExpectedAfter132[121..132]);
                }

                CollectionAssert.AreEqual(baseline[110..121], plan.Expected132[110..121]);
                CollectionAssert.AreEqual(customPadding, plan.Expected132[121..132]);
            }
        }
    }

    [TestMethod]
    public void RunTwoPhase_HappyPath_RunsPhase1ThenAutomaticallyRunsPhase2WithReverseOrderRestore()
    {
        byte[] ecTable = GetTurboBaseline132(variantBit: 0);
        byte[] baselineCopy = ecTable.ToArray();
        var writtenSteps = new List<(string Phase, ushort Address, byte Value, bool Applying)>();
        int postRestoreCallbacks = 0;

        ZpcFanProbeTransaction.Snapshot Read() =>
            new(0x05, 0, 0, ActiveStage: 4, ecTable.ToArray());

        bool WriteStep(ZpcFanProbeTransaction.ProbePlan plan, ZpcFanProbeTransaction.ByteWriteStep step, byte[] expectedBefore132, bool applying)
        {
            CollectionAssert.AreEqual(expectedBefore132, ecTable);
            byte value = applying ? step.ProposedByte : step.OriginalByte;
            writtenSteps.Add((plan.PhaseName, step.Address, value, applying));
            ecTable[step.TableOffset] = value;
            return true;
        }

        var twoPhase = ZpcFanProbeTransaction.RunTwoPhase(
            Read,
            WriteStep,
            sampleWhileSafe: _ => true,
            evaluateRpmResponse: (plan, completed) => plan.PhaseName == "phase2-rpm-response"
                ? ZpcFanProbeTransaction.EvaluateRpmResponse([3850, 3860], [4720, 4810, 4830], completed, [3870, 3855], ZpcFanProbeTransaction.ResponseProbeMeasurableRpmThreshold)
                : ZpcFanProbeTransaction.EvaluateRpmResponse([3850], [3860], completed, [3850], ZpcFanProbeTransaction.SmallProbeMeasurableRpmThreshold),
            sampleAfterRestore: _ => postRestoreCallbacks++,
            samplePrePhase2Baseline: () => true);

        Assert.IsTrue(twoPhase.Phase1WriteVerification.PhaseSucceeded, twoPhase.Detail);
        Assert.IsTrue(twoPhase.Phase2Attempted, twoPhase.Detail);
        Assert.IsNotNull(twoPhase.Phase2RpmResponse);
        Assert.IsTrue(twoPhase.Phase2RpmResponse.PhaseSucceeded, twoPhase.Detail);
        Assert.IsTrue(twoPhase.Phase2RpmResponse.MeasurableRpmResponse, twoPhase.Detail);
        Assert.AreEqual(1000, twoPhase.Phase2RpmResponse.Plan!.DeltaCpuRpm);
        Assert.IsTrue(twoPhase.AllRestored);
        Assert.AreEqual(2, postRestoreCallbacks);

        // Phase 1: 1 apply + 1 restore; Phase 2: 2 sequential single-byte applies + 2 reverse-order restores.
        Assert.HasCount(6, writtenSteps);
        Assert.AreEqual(("phase1-write-verification", (ushort)0x0833, (byte)0x3C, true), writtenSteps[0]);
        Assert.AreEqual(("phase1-write-verification", (ushort)0x0833, (byte)0x0A, false), writtenSteps[1]);
        // Stage 4 (3850=0x0F0A -> 4850=0x12F2): apply low (0x0833=0xF2) then high (0x0832=0x12),
        // restore in strict reverse order: high (0x0832=0x0F) then low (0x0833=0x0A)!
        Assert.AreEqual(("phase2-rpm-response", (ushort)0x0833, (byte)0xF2, true), writtenSteps[2]);
        Assert.AreEqual(("phase2-rpm-response", (ushort)0x0832, (byte)0x12, true), writtenSteps[3]);
        Assert.AreEqual(("phase2-rpm-response", (ushort)0x0832, (byte)0x0F, false), writtenSteps[4]);
        Assert.AreEqual(("phase2-rpm-response", (ushort)0x0833, (byte)0x0A, false), writtenSteps[5]);
        CollectionAssert.AreEqual(baselineCopy, ecTable);
    }

    [TestMethod]
    public void RunPhase2_FailureAfterFirstByte_RecoversIntermediateStateToExactBaseline()
    {
        byte[] ecTable = GetTurboBaseline132(variantBit: 0);
        byte[] baselineCopy = ecTable.ToArray();
        var log = new List<(int StepIndex, ushort Address, byte Value, bool Applying)>();

        // Stage 2 (2500=0x09C4 -> 3100=0x0C1C): Step 0 writes low byte 0x1C (intermediate 2332 RPM);
        // Step 1 (high byte 0x0C) fails before mutating EC!
        ZpcFanProbeTransaction.Result result = ZpcFanProbeTransaction.RunPlanned(
            () => new(0x05, 0, 0, ActiveStage: 2, ecTable.ToArray()),
            ZpcFanProbeTransaction.TryPlanTurboCpuResponseProbe,
            (plan, step, expectedBefore132, applying) =>
            {
                CollectionAssert.AreEqual(expectedBefore132, ecTable);
                byte value = applying ? step.ProposedByte : step.OriginalByte;
                log.Add((step.StepIndex, step.Address, value, applying));

                if (applying && step.StepIndex == 1)
                    return false; // simulated driver failure on 2nd byte!

                ecTable[step.TableOffset] = value;
                return true;
            },
            _ => true);

        Assert.IsTrue(result.WriteAttempted);
        Assert.IsFalse(result.WriteVerified);
        Assert.IsFalse(result.SamplingCompleted);
        Assert.IsTrue(result.Restored, result.Detail);
        Assert.HasCount(3, log);
        Assert.AreEqual((0, (ushort)0x081D, (byte)0x1C, true), log[0]);  // Step 0 applied
        Assert.AreEqual((1, (ushort)0x081C, (byte)0x0C, true), log[1]);  // Step 1 failed
        Assert.AreEqual((0, (ushort)0x081D, (byte)0xC4, false), log[2]); // Step 0 reverted from intermediate state!
        CollectionAssert.AreEqual(baselineCopy, ecTable);
    }

    [TestMethod]
    [DataRow(0x05, 0, 0, false, true, DisplayName = "Factory reloaded in original mode")]
    [DataRow(0x04, 1, 0, false, false, DisplayName = "Different active mode")]
    [DataRow(0x05, 0, 1, false, false, DisplayName = "Variant changed despite identical Turbo records")]
    [DataRow(0x05, 0, 0, true, false, DisplayName = "Unknown table mutation")]
    public void RecoveryDoesNotWriteOverReloadedOrUnrecognizedTable(
        int wmiMode, int fanm, int variant, bool unknownMutation, bool expectedRestored)
    {
        byte[] baseline = GetTurboBaseline132(0);
        Assert.IsTrue(ZpcFanProbeTransaction.TryPlanTurboCpuResponseProbe(
            baseline, 0x05, 0, 0, activeStage: 4, out var plan, out string error), error);
        Assert.IsNotNull(plan);

        byte[] live = baseline.ToArray();
        if (unknownMutation)
            live[^1] ^= 1;

        bool restored = ZpcFanProbeTransaction.Restore(
            () => new((byte)wmiMode, (byte)fanm, variant, 4, live),
            (_, _, _, _) => throw new AssertFailedException("Recovery must leave a reloaded or foreign table untouched."),
            plan);

        Assert.AreEqual(expectedRestored, restored);
    }

    [TestMethod]
    public void RunPhase2_ExceptionAfterSecondByteLands_RecoversInStrictReverseOrder()
    {
        byte[] ecTable = GetTurboBaseline132(variantBit: 1);
        byte[] baselineCopy = ecTable.ToArray();
        var restoreOrder = new List<(int StepIndex, ushort Address, byte Value)>();

        // Stage 6 (5500=0x157C -> 6000=0x1770): Step 0 writes low byte 0x70 (intermediate 5488 RPM),
        // Step 1 writes high byte 0x17 (final 6000 RPM) and then throws before returning!
        ZpcFanProbeTransaction.Result result = ZpcFanProbeTransaction.RunPlanned(
            () => new(0x05, 0, 1, ActiveStage: 6, ecTable.ToArray()),
            ZpcFanProbeTransaction.TryPlanTurboCpuResponseProbe,
            (plan, step, expectedBefore132, applying) =>
            {
                CollectionAssert.AreEqual(expectedBefore132, ecTable);
                if (applying)
                {
                    ecTable[step.TableOffset] = step.ProposedByte;
                    if (step.StepIndex == 1)
                        throw new IOException("Simulated interruption right after byte 2 landed");
                    return true;
                }

                restoreOrder.Add((step.StepIndex, step.Address, step.OriginalByte));
                ecTable[step.TableOffset] = step.OriginalByte;
                return true;
            },
            _ => true);

        Assert.IsTrue(result.WriteAttempted);
        Assert.IsFalse(result.WriteVerified);
        Assert.IsTrue(result.Restored, result.Detail);
        StringAssert.Contains(result.Detail, "Probe interrupted");
        // Reverse order: Step 1 (high byte 0x0848 -> 0x15, intermediate 5488 RPM) FIRST, then Step 0 (low byte 0x0849 -> 0x7C, 5500 RPM) SECOND!
        Assert.HasCount(2, restoreOrder);
        Assert.AreEqual((1, (ushort)0x0848, (byte)0x15), restoreOrder[0]);
        Assert.AreEqual((0, (ushort)0x0849, (byte)0x7C), restoreOrder[1]);
        CollectionAssert.AreEqual(baselineCopy, ecTable);
    }

    [TestMethod]
    public void RunTwoPhase_Phase1EcRevert_AbortsPhase2Immediately()
    {
        byte[] ecTable = GetTurboBaseline132(0);
        int phase2Writes = 0;

        var twoPhase = ZpcFanProbeTransaction.RunTwoPhase(
            () => new(0x05, 0, 0, ActiveStage: 4, ecTable.ToArray()),
            (plan, step, _, applying) =>
            {
                if (applying && plan.PhaseName == "phase2-rpm-response") phase2Writes++;
                ecTable[step.TableOffset] = applying ? step.ProposedByte : step.OriginalByte;
                return true;
            },
            plan =>
            {
                // EC reverts Phase 1 byte during sampling -> Phase 1 MutationPersisted = false -> Phase 2 must abort!
                plan.OriginalBytes.CopyTo(ecTable, plan.TableOffset);
                return true;
            });

        Assert.IsTrue(twoPhase.Phase1WriteVerification.WriteVerified);
        Assert.IsFalse(twoPhase.Phase1WriteVerification.MutationPersisted);
        Assert.IsFalse(twoPhase.Phase1WriteVerification.PhaseSucceeded);
        Assert.IsFalse(twoPhase.Phase2Attempted);
        Assert.IsNull(twoPhase.Phase2RpmResponse);
        Assert.AreEqual(0, phase2Writes);
        Assert.IsTrue(twoPhase.AllRestored);
    }

    [TestMethod]
    public void RunTwoPhase_Stage1Active_CompletesPhase1AndSkipsPhase2Cleanly()
    {
        byte[] ecTable = GetTurboBaseline132(0);

        var twoPhase = ZpcFanProbeTransaction.RunTwoPhase(
            () => new(0x05, 0, 0, ActiveStage: 1, ecTable.ToArray()),
            (_, step, _, applying) => { ecTable[step.TableOffset] = applying ? step.ProposedByte : step.OriginalByte; return true; },
            _ => true);

        Assert.IsTrue(twoPhase.Phase1WriteVerification.PhaseSucceeded);
        Assert.IsFalse(twoPhase.Phase2Attempted);
        Assert.IsNull(twoPhase.Phase2RpmResponse);
        Assert.IsNotNull(twoPhase.Phase2SkippedReason);
        StringAssert.Contains(twoPhase.Phase2SkippedReason, "+400 RPM");
        Assert.IsTrue(twoPhase.AllRestored);
    }

    [TestMethod]
    public void JournalRecovery_RecoversPhase2FromIntermediateAndCompleteStatesInReverseOrder()
    {
        byte[] baseline = GetTurboBaseline132(0);
        Assert.IsTrue(ZpcFanProbeTransaction.TryPlanTurboCpuResponseProbe(
            baseline, 0x05, 0, 0, activeStage: 4, out var plan, out string err), err);
        Assert.IsNotNull(plan);

        var journal = new ZpcFanValidation.RecoveryJournal(
            Signature: Ph1673Identity,
            WmiMode: plan.WmiMode,
            Fanm: plan.Fanm,
            VariantBit: plan.VariantBit,
            StageIndex: plan.StageIndex,
            ChipId: ZpcFanValidation.ExpectedChipId,
            Address: plan.Address,
            OriginalByte: plan.OriginalByte,
            ProposedByte: plan.ProposedByte,
            BaselineHex: Convert.ToHexStringLower(plan.Baseline132),
            CreatedUtc: DateTime.UtcNow.ToString("O"),
            PhaseName: plan.PhaseName,
            OriginalBytesHex: Convert.ToHexStringLower(plan.OriginalBytes),
            ProposedBytesHex: Convert.ToHexStringLower(plan.ProposedBytes));

        using var ms = new MemoryStream(Encoding.UTF8.GetBytes(JsonSerializer.Serialize(journal)));
        Assert.IsTrue(ZpcFanValidation.TryParseJournal(ms, Ph1673Identity, out var parsed, out string parseError), parseError);
        Assert.IsNotNull(parsed);
        Assert.AreEqual(2, parsed.ByteLength);
        Assert.HasCount(2, parsed.Steps);

        // 1. Intermediate state (only Step 0 written, interrupted before Step 1) -> restores with 1 write.
        byte[] intermediate = parsed.Steps[0].ExpectedAfter132.ToArray();
        var intermediateWrites = new List<ushort>();
        bool recoveredIntermediate = ZpcFanProbeTransaction.Restore(
            () => new(0x05, 0, 0, 4, intermediate.ToArray()),
            (_, step, expectedBefore, applying) =>
            {
                Assert.IsFalse(applying);
                CollectionAssert.AreEqual(expectedBefore, intermediate);
                intermediateWrites.Add(step.Address);
                intermediate[step.TableOffset] = step.OriginalByte;
                return true;
            },
            parsed);
        Assert.IsTrue(recoveredIntermediate);
        CollectionAssert.AreEqual(new ushort[] { parsed.Steps[0].Address }, intermediateWrites);
        CollectionAssert.AreEqual(baseline, intermediate);

        // 2. Complete 2-byte mutation -> restores in strict reverse order (Step 1, then Step 0).
        byte[] complete = parsed.Expected132.ToArray();
        var completeWrites = new List<ushort>();
        bool recoveredComplete = ZpcFanProbeTransaction.Restore(
            () => new(0x05, 0, 0, 4, complete.ToArray()),
            (_, step, expectedBefore, applying) =>
            {
                Assert.IsFalse(applying);
                CollectionAssert.AreEqual(expectedBefore, complete);
                completeWrites.Add(step.Address);
                complete[step.TableOffset] = step.OriginalByte;
                return true;
            },
            parsed);
        Assert.IsTrue(recoveredComplete);
        CollectionAssert.AreEqual(new ushort[] { parsed.Steps[1].Address, parsed.Steps[0].Address }, completeWrites);
        CollectionAssert.AreEqual(baseline, complete);
    }
}
