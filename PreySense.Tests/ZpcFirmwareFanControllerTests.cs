using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class ZpcFirmwareFanControllerTests
{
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

    private sealed class Fixture
    {
        public Fixture()
        {
            var table = ZpcFanReference.GetFactoryTable(1, 0);
            Factory = ZpcFanTableCompiler.EncodeTable(table, padToSnapshot132: true);
            Live = Factory.ToArray();
            Controller = new(Read, Write, () => OemAuto);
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

        private ZpcFanProbeTransaction.Snapshot Read() => new(0x04, 1, Variant, 2, Live.ToArray());

        private bool Write(ushort address, byte value)
        {
            Live[address - ZpcFanProbeTransaction.TableBaseAddress] = value;
            Writes++;
            return !FailFirstWriteAfterCommit || Writes > 1;
        }
    }
}
