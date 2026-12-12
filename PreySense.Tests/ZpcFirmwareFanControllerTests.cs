using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class ZpcFirmwareFanControllerTests
{
    [TestMethod]
    public void ZpdRequiresItsOwnFactoryTableAndCanReleaseOwnershipAfterModeReload()
    {
        var factory = ZpdFanReference.GetFactoryTable(0, 0).ToFactoryFanTable("Turbo", 0x05, 0, 0);
        byte[] baseline = ZpcFanTableCompiler.EncodeTable(new ZpcFanTable(factory.Stages), padToSnapshot132: true);
        byte[] live = baseline.ToArray();
        bool ac = false;
        byte mode = 0x05;
        byte fanm = 0;
        int writes = 0;
        var controller = new ZpcFirmwareFanController(
            () => new ZpcFanProbeTransaction.Snapshot(mode, fanm, 0, 0, live.ToArray()) { IsZpd = true },
            (address, value) =>
            {
                writes++;
                live[address - ZpcFanProbeTransaction.TableBaseAddress] = value;
                return true;
            },
            () => true, isAcPowered: () => ac);
        var candidate = ZpcFanTableCompiler.BuildSoftwareTargets(factory, 5050, 2950);
        Assert.AreEqual(5000, ZpcFanReference.DecodeTable(candidate).Stages[1].CpuTargetRpm);
        Assert.IsFalse(controller.TryApply(mode, candidate, out _));
        Assert.AreEqual(0, writes);

        ac = true;
        live = ZpcFanTableCompiler.EncodeTable(ZpcFanReference.GetFactoryTable(0, 0), padToSnapshot132: true);
        Assert.IsFalse(controller.TryApply(mode, candidate, out _));
        Assert.AreEqual(0, writes);

        live = baseline.ToArray();
        Assert.IsTrue(controller.TryApply(mode, candidate, out var detail), detail);
        CollectionAssert.AreEqual(candidate, live);
        CollectionAssert.AreEqual(baseline[110..], live[110..], "The terminal record and trailing bytes are protected.");
        Assert.IsTrue(controller.TryRestore(out detail), detail);
        CollectionAssert.AreEqual(baseline, live);

        Assert.IsTrue(controller.TryApply(mode, candidate, out detail), detail);
        mode = 0x04;
        fanm = 1;
        live = ZpcFanTableCompiler.EncodeTable(ZpdFanReference.GetFactoryTable(1, 0), padToSnapshot132: true);
        int beforeRestore = writes;
        Assert.IsTrue(controller.TryRestore(out detail), detail);
        Assert.IsFalse(controller.HasOwnedTable);
        Assert.AreEqual(beforeRestore, writes, "The exact factory reload releases ownership without rewriting the new mode.");
        Assert.IsNotNull(controller.ReadLiveFactory(mode, forEditing: true));
        fanm = 2;
        live = ZpcFanTableCompiler.EncodeTable(ZpdFanReference.GetFactoryTable(fanm, 0), padToSnapshot132: true);
        Assert.IsNull(controller.ReadLiveFactory(mode, forEditing: true), "A stable table for the wrong mode is insufficient.");
    }

    [TestMethod]
    public void ApplyAndRestore_UsesObservedModeAndLeavesExactFactoryBytes()
    {
        var fixture = new Fixture();
        Assert.IsTrue(fixture.Controller.TryApply(0x04, fixture.Candidate, out string detail), detail);
        Assert.IsTrue(fixture.Controller.HasOwnedTable);
        CollectionAssert.AreEqual(fixture.Candidate, fixture.Live);

        Assert.IsTrue(fixture.Controller.TryRestore(out detail), detail);
        Assert.IsFalse(fixture.Controller.HasOwnedTable);
        CollectionAssert.AreEqual(fixture.Factory, fixture.Live);
    }

    [TestMethod]
    public void Apply_FailedPhysicalWriteCanStillRestoreItsCommittedByte()
    {
        var fixture = new Fixture { FailFirstWriteAfterCommit = true };
        Assert.IsFalse(fixture.Controller.TryApply(0x04, fixture.Candidate, out _));
        Assert.IsFalse(fixture.Controller.HasOwnedTable);
        CollectionAssert.AreEqual(fixture.Factory, fixture.Live);
    }

    [TestMethod]
    public void Restore_ForeignTableAndChangedAutoOwnershipBlockWrites()
    {
        var fixture = new Fixture();
        Assert.IsTrue(fixture.Controller.TryApply(0x04, fixture.Candidate, out string detail), detail);

        fixture.OemAuto = false;
        int writes = fixture.Writes;
        Assert.IsFalse(fixture.Controller.TryRestore(out _));
        Assert.IsTrue(fixture.Controller.HasOwnedTable);
        Assert.AreEqual(writes, fixture.Writes);

        fixture.OemAuto = true;
        fixture.Live[^1] ^= 1;
        Assert.IsFalse(fixture.Controller.TryRestore(out _));
        Assert.IsTrue(fixture.Controller.HasOwnedTable);
        Assert.AreEqual(writes, fixture.Writes);

        fixture.Live[^1] ^= 1;
        Assert.IsTrue(fixture.Controller.TryRestore(out detail), detail);
    }

    [TestMethod]
    public void Restore_StopsOnSelectorChangeAndResumesOnlyForTheOriginalMode()
    {
        var fixture = new Fixture();
        Assert.IsTrue(fixture.Controller.TryApply(0x04, fixture.Candidate, out string detail), detail);
        fixture.Variant = 1;
        int writes = fixture.Writes;

        Assert.IsFalse(fixture.Controller.TryRestore(out _));
        Assert.IsTrue(fixture.Controller.HasOwnedTable);
        Assert.AreEqual(writes, fixture.Writes);

        fixture.Variant = 0;
        Assert.IsTrue(fixture.Controller.TryRestore(out detail), detail);
        CollectionAssert.AreEqual(fixture.Factory, fixture.Live);
    }

    [TestMethod]
    public void ApplyAndRestore_EncodesDescendingRpmWithinObservedFactoryRange()
    {
        var fixture = new Fixture();
        var baseline = new ZpcFanProbeTransaction.Snapshot(0x04, 1, 0, 2, fixture.Factory);
        Assert.IsTrue(ZpcFanTableCompiler.TryCompileExperimentalRpmCandidate(
            baseline, new Dictionary<int, (int, int)> { [2] = (1950, 1950) },
            out var candidate, out string? reason), reason);
        Assert.IsTrue(fixture.Controller.TryApply(0x04, candidate, out string detail), detail);
        CollectionAssert.AreEqual(candidate, fixture.Live);
        Assert.IsTrue(fixture.Controller.TryRestore(out detail), detail);
        CollectionAssert.AreEqual(fixture.Factory, fixture.Live);
    }

    [TestMethod]
    public void ApplyAndRestore_IndependentThresholdsCounterFilterAndLowerRpm()
    {
        var fixture = new Fixture();
        var candidate = fixture.Factory.ToArray();
        const int stage = 2 * ZpcFanReference.RecordSize;
        candidate[stage + 1] = 8;
        candidate[stage + 2] += 1;
        candidate[stage + 5] -= 1;
        candidate[stage + 6] = 0;
        candidate[stage + 7] = 0;
        candidate[stage + 10] = 0;
        Assert.IsTrue(fixture.Controller.TryApply(0x04, candidate, out string detail), detail);
        CollectionAssert.AreEqual(candidate, fixture.Live);
        Assert.IsTrue(fixture.Controller.TryRestore(out detail), detail);
        CollectionAssert.AreEqual(fixture.Factory, fixture.Live);
    }

    [TestMethod]
    public void Apply_RejectsChangesToLeadInRpmAndProtectedTerminalBeforeWriting()
    {
        var fixture = new Fixture();
        foreach (int offset in new[] { 7, 9 * ZpcFanReference.RecordSize + 2, 10 * ZpcFanReference.RecordSize + 7, 131 })
        {
            var candidate = fixture.Factory.ToArray();
            candidate[offset] ^= 1;
            Assert.IsFalse(fixture.Controller.TryApply(0x04, candidate, out _));
        }
        Assert.AreEqual(0, fixture.Writes);
    }

    [TestMethod]
    public void SoftwareReplacement_UpdatesOwnedTargetsAndRestoresAfterFactoryReload()
    {
        var fixture = new Fixture();
        byte[] first = ZpcFanTableCompiler.BuildSoftwareTargets(1, 0, 1450, 1650);
        byte[] next = ZpcFanTableCompiler.BuildSoftwareTargets(1, 0, 1500, 1650);
        Assert.IsTrue(fixture.Controller.TryApply(0x04, first, out string detail), detail);
        Assert.AreEqual((byte)0, fixture.Live[2]);
        Assert.AreEqual((byte)0, fixture.Live[4]);
        int initialWrites = fixture.Writes;
        Assert.IsTrue(fixture.Controller.TryApply(0x04, next, out detail), detail);
        Assert.AreEqual(9, fixture.Writes - initialWrites);
        CollectionAssert.AreEqual(next, fixture.Live);
        Assert.IsTrue(fixture.Controller.TryRestore(out detail), detail);
        CollectionAssert.AreEqual(fixture.Factory, fixture.Live);

        Assert.IsTrue(fixture.Controller.TryApply(0x04, next, out detail), detail);
        fixture.Factory.CopyTo(fixture.Live, 0);
        int writesBeforeRestore = fixture.Writes;
        Assert.IsTrue(fixture.Controller.TryRestore(out detail), detail);
        Assert.AreEqual(writesBeforeRestore, fixture.Writes);
    }

    [TestMethod]
    public void FirmwareLeadIn_UsesNormalFeedbackWithoutChangingOtherFanOrCeiling()
    {
        var fixture = new Fixture();
        var reference = ZpcFanReference.GetFactoryTable(1, 0);
        var factory = reference.ToFactoryFanTable("Performance", 4, 0, 1);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory).Take(10).ToArray();
        stages[0].CpuTargetRpm = 1400;

        Assert.IsTrue(ZpcFanTableCompiler.TryCompileStages(stages, reference, out var candidate,
            out string? reason, padToSnapshot132: true), reason);
        var live = ZpcFanReference.DecodeTable(candidate);
        Assert.AreEqual(0, live.Stages[0].CpuTargetRpm);
        Assert.AreEqual(0, live.Stages[0].CpuRiseC);
        Assert.AreEqual(1400, live.Stages[1].CpuTargetRpm);
        Assert.AreEqual(reference.Stages[0].CpuRiseC, live.Stages[1].CpuRiseC);
        Assert.AreEqual(reference.Stages[1].GpuTargetRpm, live.Stages[1].GpuTargetRpm);
        CollectionAssert.AreEqual(fixture.Factory[110..], candidate[110..]);
        Assert.IsTrue(fixture.Controller.TryApply(0x04, candidate, out string detail), detail);
        Assert.IsTrue(fixture.Controller.TryRestore(out detail), detail);
        CollectionAssert.AreEqual(fixture.Factory, fixture.Live);
    }

    [TestMethod]
    public void FirmwareLeadIn_AsymmetricCpuKeepsSharedCounterAndFilterOnOriginalRows()
    {
        var reference = ZpcFanReference.GetFactoryTable(1, 0);
        var factory = reference.ToFactoryFanTable("Performance", 4, 0, 1);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory).Take(10).ToArray();
        stages[0].CpuTargetRpm = 1400;
        stages[0].TransitionCounter = 11;
        stages[0].FilterEnabled = false;
        stages[1].TransitionCounter = 22;
        stages[1].FilterEnabled = true;

        Assert.IsTrue(ZpcFanTableCompiler.TryCompileStages(stages, reference, out var candidate,
            out string? reason, padToSnapshot132: true), reason);
        var live = ZpcFanReference.DecodeTable(candidate);
        Assert.AreEqual(0, live.Stages[0].CpuTargetRpm);
        Assert.AreEqual(1400, live.Stages[1].CpuTargetRpm);
        Assert.AreEqual(reference.Stages[1].GpuTargetRpm, live.Stages[1].GpuTargetRpm);
        Assert.AreEqual(11, live.Stages[0].TransitionCounterRaw, "CPU-only lead-in must not shift shared counters.");
        Assert.AreEqual(0, live.Stages[0].FilterFlagRaw);
        Assert.AreEqual(22, live.Stages[1].TransitionCounterRaw);
        Assert.AreEqual(1, live.Stages[1].FilterFlagRaw);
    }

    [TestMethod]
    public void FirmwareLeadIn_SimultaneousCpuGpuShiftsSharedCounterAndFilter()
    {
        var reference = ZpcFanReference.GetFactoryTable(1, 0);
        var factory = reference.ToFactoryFanTable("Performance", 4, 0, 1);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory).Take(10).ToArray();
        stages[0].CpuTargetRpm = 1400;
        stages[0].GpuTargetRpm = 1500;
        stages[0].TransitionCounter = 17;
        stages[0].FilterEnabled = false;
        stages[1].TransitionCounter = 33;
        stages[1].FilterEnabled = true;

        Assert.IsTrue(ZpcFanTableCompiler.TryCompileStages(stages, reference, out var candidate,
            out string? reason, padToSnapshot132: true), reason);
        var live = ZpcFanReference.DecodeTable(candidate);
        Assert.AreEqual(0, live.Stages[0].CpuTargetRpm);
        Assert.AreEqual(0, live.Stages[0].GpuTargetRpm);
        Assert.AreEqual(1400, live.Stages[1].CpuTargetRpm);
        Assert.AreEqual(1500, live.Stages[1].GpuTargetRpm);
        Assert.AreEqual(17, live.Stages[1].TransitionCounterRaw, "Simultaneous lead-in shifts shared counters with both fans.");
        Assert.AreEqual(0, live.Stages[1].FilterFlagRaw);
    }

    [TestMethod]
    public void FirmwareLeadIn_RejectsWhenFinalNormalTransitionIsOccupied()
    {
        var reference = ZpcFanReference.GetFactoryTable(1, 0);
        var factory = reference.ToFactoryFanTable("Performance", 4, 0, 1);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory).Take(10).ToArray();
        stages[0].CpuTargetRpm = 1400;
        stages[8].CpuRiseC = 90; // occupies the spare stage required for a CPU lead-in shift

        Assert.IsFalse(ZpcFanTableCompiler.TryCompileStages(stages, reference, out _,
            out string? reason, padToSnapshot132: true));
        StringAssert.Contains(reason, "CPU lead-in needs one feedback stage");
    }

    [TestMethod]
    public void FirmwareLeadIn_ExactFactoryRestorationAfterAsymmetricApply()
    {
        var fixture = new Fixture();
        var reference = ZpcFanReference.GetFactoryTable(1, 0);
        var factory = reference.ToFactoryFanTable("Performance", 4, 0, 1);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory).Take(10).ToArray();
        stages[0].GpuTargetRpm = 1600;
        stages[0].TransitionCounter = 19;
        stages[0].FilterEnabled = false;

        Assert.IsTrue(ZpcFanTableCompiler.TryCompileStages(stages, reference, out var candidate,
            out string? reason, padToSnapshot132: true), reason);
        Assert.IsTrue(fixture.Controller.TryApply(0x04, candidate, out string detail), detail);
        Assert.IsTrue(fixture.Controller.TryRestore(out detail), detail);
        CollectionAssert.AreEqual(fixture.Factory, fixture.Live);
    }

    [TestMethod]
    public void SoftwareReplacement_BoundsFullSnapshotsAndWmiChecks()
    {
        var fixture = new Fixture(useFastReplacement: true);
        Assert.IsTrue(fixture.Controller.TryApply(0x04,
            ZpcFanTableCompiler.BuildSoftwareTargets(1, 0, 1450, 1650), out string detail), detail);
        int snapshots = fixture.Snapshots;
        int autoChecks = fixture.AutoChecks;
        byte[] next = ZpcFanTableCompiler.BuildSoftwareTargets(1, 0, 1500, 1650);
        Assert.IsTrue(fixture.Controller.TryApply(0x04, next, out detail), detail);
        Assert.AreEqual(9, fixture.FastWrites);
        Assert.AreEqual(3, fixture.Snapshots - snapshots);
        Assert.AreEqual(2, fixture.AutoChecks - autoChecks);
        CollectionAssert.AreEqual(next, fixture.Live);
    }

    [TestMethod]
    public void Replacement_ReloadDuringWriteStopsAndAcceptsExactFactory()
    {
        var fixture = new Fixture();
        Assert.IsTrue(fixture.Controller.TryApply(0x04, fixture.Candidate, out string detail), detail);
        fixture.ReloadOnWrite = fixture.Writes + 1;
        byte[] target = ZpcFanTableCompiler.BuildSoftwareTargets(1, 0, 1200, 1800);
        Assert.IsFalse(fixture.Controller.TryApply(0x04, target, out _));
        Assert.AreEqual(fixture.ReloadOnWrite, fixture.Writes);
        Assert.IsFalse(fixture.Controller.HasOwnedTable);
        CollectionAssert.AreEqual(fixture.Factory, fixture.Live);
    }

    [TestMethod]
    public void SoftwarePlans_AllRomSlotsPreserveTheTerminalAndAcceptIndependentTargets()
    {
        for (byte fanm = 0; fanm <= 4; fanm++)
        for (int variant = 0; variant <= 1; variant++)
        {
            var reference = ZpcFanReference.GetFactoryTable(fanm, variant);
            byte[] original = ZpcFanTableCompiler.EncodeTable(reference, padToSnapshot132: true);
            var baseline = new ZpcFanProbeTransaction.Snapshot(fanm == 0 ? (byte)5 : (byte)4, fanm, variant, 0, original);
            byte[] target = ZpcFanTableCompiler.BuildSoftwareTargets(fanm, variant, 1250, 1850);
            Assert.IsTrue(ZpcFanProbeTransaction.TryPlanFirmwareTable(baseline, target, out _, out string? detail), detail);
            CollectionAssert.AreEqual(original[110..], target[110..]);
        }
    }

    private sealed class Fixture
    {
        public Fixture(bool useFastReplacement = false)
        {
            var table = ZpcFanReference.GetFactoryTable(1, 0);
            Factory = ZpcFanTableCompiler.EncodeTable(table, padToSnapshot132: true);
            Live = Factory.ToArray();
            Controller = new(Read, Write, () =>
            {
                AutoChecks++;
                return OemAuto;
            }, writeSoftwareTarget: useFastReplacement ? CompareWrite : null);
            var stage = table.Stages[2];
            Assert.IsTrue(ZpcFanTableCompiler.TryCompileExperimentalRpmCandidate(
                Read(), new Dictionary<int, (int, int)> { [2] = (stage.CpuTargetRpm + 50, stage.GpuTargetRpm) },
                out var candidate, out string? detail), detail);
            Candidate = candidate;
        }

        public byte[] Factory { get; }
        public byte[] Live { get; }
        public byte[] Candidate { get; }
        public ZpcFirmwareFanController Controller { get; }
        public bool OemAuto { get; set; } = true;
        public bool FailFirstWriteAfterCommit { get; set; }
        public int Writes { get; private set; }
        public int Variant { get; set; }
        public int ReloadOnWrite { get; set; }

        public int Snapshots { get; private set; }
        public int AutoChecks { get; private set; }
        public int FastWrites { get; private set; }

        private ZpcFanProbeTransaction.Snapshot Read()
        {
            Snapshots++;
            return new(0x04, 1, Variant, 2, Live.ToArray());
        }

        private bool CompareWrite(ZpcFanProbeTransaction.RpmTableByteStep step, ZpcFanProbeTransaction.Snapshot expected)
        {
            if (!OemAuto || Variant != expected.VariantBit || Live[2] != 0 ||
                Live[step.Address - ZpcFanProbeTransaction.TableBaseAddress] != step.Before)
                return false;
            FastWrites++;
            return Write(step.Address, step.After);
        }

        private bool Write(ushort address, byte value)
        {
            Live[address - ZpcFanProbeTransaction.TableBaseAddress] = value;
            Writes++;
            if (Writes == ReloadOnWrite)
                Factory.CopyTo(Live, 0);
            return !FailFirstWriteAfterCommit || Writes > 1;
        }
    }
}
