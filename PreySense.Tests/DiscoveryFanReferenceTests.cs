using System.Buffers.Binary;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class DiscoveryFanReferenceTests
{
    private static FanReferenceIdentity Identity => new("Predator PH16-71", "V1.16", "1.06")
        { BoardProduct = "Discovery_RTX" };

    [TestMethod]
    public void Ph1871ProbeMatchesDiscoveryFirmwareAndLiveFactorySlot()
    {
        var identity = new FanReferenceIdentity("Predator PH18-71", "V1.18", "1.06")
            { BoardProduct = "EQS_RTX" };
        Assert.IsTrue(DiscoveryFanReference.Matches(identity));
        Assert.IsTrue(DiscoveryFanReference.IsModel("PH18-71"));
        Assert.IsFalse(DiscoveryFanReference.Matches(identity with { BoardProduct = "Discovery_RTX" }));
        Assert.IsFalse(DiscoveryFanReference.Matches(identity with { EcVersion = "1.07" }));
        Assert.IsFalse(DiscoveryFanReference.Matches(Identity with { BoardProduct = "EQS_RTX" }));
        Assert.IsFalse(DiscoveryFanReference.Matches(identity with { BoardProduct = null }));

        // Actual Probe v1.3.3 #134: Performance, selector 0x32, FANM 2, slot 12.
        byte[] live = Convert.FromHexString("00ff2b002c000000000001052f26302706d606d60205332a342b079e076c0305372e382f0802083404053b323c3308ca08ca05ff3f36403709f609f606ff433a443b0a8c0a8c07ff473e483f0bb80bb808ff4b424c430d160ce409ff7f4650470e740e740aff7f7f534b109a109a0bff7f7f7f4e12c012c0000000000000000000000000");
        Assert.HasCount(132, live);
        Assert.IsTrue(DiscoveryFanReference.MatchesFactory(4, 2, 12, 0x32, live));
        CollectionAssert.AreEqual(DiscoveryFanReference.GetRawSlot(12), live[..120]);
        Assert.IsFalse(DiscoveryFanReference.MatchesFactory(4, 2, 12, 0x31, live));
        var resolution = FanReferenceResolver.Resolve(identity, directEcVariantBit: 2);
        Assert.IsTrue(resolution.HasVerifiedReference);
        Assert.AreSame(NativeFanTableLayout.Discovery, resolution.Layout);
        StringAssert.Contains(resolution.ReferenceSource, "PH18-71");
    }

    [TestMethod]
    public void AllTwentyFactoryTablesRoundTripAndAcceptZero()
    {
        Assert.IsTrue(DiscoveryFanReference.Matches(Identity));
        Assert.IsFalse(DiscoveryFanReference.Matches(Identity with { EcVersion = "1.07" }));
        Assert.IsFalse(DiscoveryFanReference.Matches(Identity with { BoardProduct = "Other" }));
        byte[] modes = [1, 0, 4, 5, 6];
        for (int group = 0; group < 4; group++)
        foreach (byte mode in modes)
        {
            var factory = DiscoveryFanReference.GetFactoryTable(mode, group)!;
            Assert.HasCount(12, factory.Stages);
            Assert.AreEqual(0, factory.Stages[0].CpuTargetRpm);
            Assert.AreEqual(0, factory.Stages[0].GpuTargetRpm);
            Assert.IsTrue(DiscoveryFanReference.TryCompile(FanCurveProfile.CreateDefaultNativeStages(factory),
                out byte[] compiled, out string? error), error);
            CollectionAssert.AreEqual(DiscoveryFanReference.GetRawSlot(group * 5 + factory.EcModeCode), compiled);
            byte[] software = DiscoveryFanReference.BuildSoftwareTargets(factory, 0, 2000);
            Assert.IsTrue(DiscoveryFanReference.IsValidCandidate(software));
            for (int index = 0; index < 12; index++)
            {
                Assert.AreEqual((ushort)0, BinaryPrimitives.ReadUInt16BigEndian(software.AsSpan(index * 10 + 6, 2)));
                Assert.AreEqual((ushort)2000, BinaryPrimitives.ReadUInt16BigEndian(software.AsSpan(index * 10 + 8, 2)));
            }
        }
    }

    [TestMethod]
    public void NativeWriteAndRestorePreserveTrailingBytes()
    {
        byte[] live = new byte[132];
        DiscoveryFanReference.GetRawSlot(3).CopyTo(live, 0);
        live.AsSpan(120).Fill(0xA5);
        byte[] original = live.ToArray();
        var controller = new DiscoveryFirmwareFanController(
            () => new DiscoveryFirmwareFanController.Snapshot(5, 3, 3, 0, live.ToArray()),
            (address, value, _) =>
            {
                Assert.IsTrue(address >= 0x0800 && address <= 0x0877);
                live[address - 0x0800] = value;
                return true;
            }, () => true);
        Assert.IsTrue(controller.TryGetFactory(5, out var factory));
        byte[] target = DiscoveryFanReference.BuildSoftwareTargets(factory!, 0, 2000);
        Assert.IsTrue(controller.TryApply(5, target, out string detail), detail);
        Assert.IsTrue(controller.HasOwnedTable);
        Assert.IsTrue(controller.CheckOwnership());
        CollectionAssert.AreEqual(target, live[..120]);
        CollectionAssert.AreEqual(original[120..], live[120..]);
        Assert.IsTrue(controller.TryRestore(out detail), detail);
        CollectionAssert.AreEqual(original, live);
        Assert.IsFalse(controller.HasOwnedTable);
    }

    [TestMethod]
    public void UnknownFactoryAndWrongModeNeverWrite()
    {
        byte[] live = new byte[132];
        DiscoveryFanReference.GetRawSlot(3).CopyTo(live, 0);
        live[6] ^= 1;
        int writes = 0;
        var controller = new DiscoveryFirmwareFanController(
            () => new DiscoveryFirmwareFanController.Snapshot(5, 3, 3, 0, live.ToArray()),
            (_, _, _) => { writes++; return true; }, () => true);
        byte[] target = DiscoveryFanReference.BuildSoftwareTargets(
            DiscoveryFanReference.GetFactoryTable(5, 0)!, 0, 2000);
        Assert.IsFalse(controller.TryApply(5, target, out _));
        Assert.IsFalse(controller.TryApply(1, target, out _));
        Assert.AreEqual(0, writes);
    }

    [TestMethod]
    public void ZeroRpmDoesNotRequirePerModelOptIn()
    {
        var caps = new FanHardwareCapabilities
        {
            AbsoluteRpmSupported = true,
            FirmwareTableSupported = true,
            NativeTableSoftwareSupported = true,
            MaxCpuRpm = 6000,
            MaxGpuRpm = 6100
        };
        foreach (bool gpu in new[] { false, true })
        {
            Assert.AreEqual(0, caps.SelectableNativeMinRpm(gpu));
            Assert.AreEqual(0, caps.SelectableSoftwareMinRpm(gpu));
            Assert.IsTrue(caps.IsNativeTargetRpmQualified(5, 0, gpu));
            Assert.IsTrue(caps.IsNativeTargetRpmQualified(5, 1, gpu), "Research floors must not clamp selectable RPM.");
            Assert.IsFalse(caps.IsNativeTargetRpmQualified(5, -1, gpu));
        }
    }

    [TestMethod]
    public void LiveProbeV133Raw0800SnapshotMatchesSlot5AndRejectsMismatchedSelector054E()
    {
        // Verbatim 132-byte liveEcXram.raw0800Hex from Probe v1.3.3 issue #106 capture
        // (WMI mode=0x01 Balanced, XRAM[0x054E]=0x31 -> group 1, FANM=0, slot=5).
        byte[] liveCapture = Convert.FromHexString(
            "00ff370033000000000001053c32382e06d606d6020541373d33076c076c0305463c423808020802" +
            "04054b41473d0898089805ff50464c4209c409c406ff554b51470a5a0a8c07ff7f50564c0b860b86" +
            "08ff7f7f7f510ce40ce409ff7f7f7f7f0ce40ce40aff7f7f7f7f0ce40ce40bff7f7f7f7f0ce40ce4" +
            "000000000000000000000000");

        Assert.HasCount(DiscoveryFanReference.SnapshotSizeBytes, liveCapture);
        Assert.AreEqual(1, DiscoveryFanReference.DecodeCoolingGroup(0x31));
        Assert.IsTrue(DiscoveryFanReference.MatchesFactory(0x01, 0, 5, 0x31, liveCapture));
        CollectionAssert.AreEqual(
            DiscoveryFanReference.GetRawSlot(5),
            liveCapture[..DiscoveryFanReference.TableSizeBytes]);

        Assert.IsFalse(DiscoveryFanReference.MatchesFactory(0x01, 0, 5, 0x30, liveCapture));
        Assert.IsFalse(DiscoveryFanReference.MatchesFactory(0x01, 0, 5, 0x32, liveCapture));
        Assert.IsFalse(DiscoveryFanReference.MatchesFactory(0x01, 0, 5, 0x33, liveCapture));
    }

    [TestMethod]
    public void CoolingGroupSelectorAndStage11ContractMatchZgrbEc106()
    {
        for (int selector = 0; selector < 4; selector++)
        {
            Assert.AreEqual(selector, DiscoveryFanReference.DecodeCoolingGroup((byte)(0x30 | selector)));
        }

        Assert.AreEqual(0, DiscoveryFanReference.SlotForMode(0x01)); // Balanced
        Assert.AreEqual(1, DiscoveryFanReference.SlotForMode(0x00)); // Quiet
        Assert.AreEqual(2, DiscoveryFanReference.SlotForMode(0x04)); // Performance
        Assert.AreEqual(3, DiscoveryFanReference.SlotForMode(0x05)); // Turbo
        Assert.AreEqual(4, DiscoveryFanReference.SlotForMode(0x06)); // Eco

        // Coupled stages permit independent CPU/GPU RPM targets at Stage 11 while protecting Stage 11 rise=127.
        var perfGroup1 = DiscoveryFanReference.GetFactoryTable(0x04, 1)!;
        var stages = FanCurveProfile.CreateDefaultNativeStages(perfGroup1).ToArray();
        stages[11].CpuTargetRpm = 4900;
        stages[11].GpuTargetRpm = 5200;
        Assert.IsTrue(DiscoveryFanReference.TryCompile(stages, out byte[] compiled, out _));
        Assert.IsTrue(DiscoveryFanReference.IsValidCandidate(compiled));

        stages[11].CpuRiseC = 120;
        Assert.IsFalse(DiscoveryFanReference.TryCompile(stages, out _, out _));
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void DiscoveryGraphThresholdRepairPreservesOtherChannelAndValidatesPayload(bool gpu)
    {
        var factory = DiscoveryFanReference.GetFactoryTable(1, 1)!;
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        var stage = stages[1];
        var original = stage.Copy();
        if (gpu) stage.GpuRiseC = stage.GpuFallC - 1;
        else stage.CpuRiseC = stage.CpuFallC - 1;
        Assert.IsFalse(DiscoveryFanReference.TryCompile(stages, out _, out string? error));
        StringAssert.Contains(error!, $"stage 1: {(gpu ? "GPU" : "CPU")} fall temperature");
        PreySense.Frontend.Views.FanCurveWindow.ClampDiscoveryFallToRise(stage, gpu);
        Assert.IsTrue(DiscoveryFanReference.TryCompile(stages, out byte[] encoded, out error), error);
        Assert.HasCount(120, encoded);
        Assert.AreEqual(gpu ? original.CpuRiseC : original.GpuRiseC, gpu ? stage.CpuRiseC : stage.GpuRiseC);
        Assert.AreEqual(gpu ? original.CpuFallC : original.GpuFallC, gpu ? stage.CpuFallC : stage.GpuFallC);
        Assert.AreEqual(original.CpuTargetRpm, stage.CpuTargetRpm);
        Assert.AreEqual(original.GpuTargetRpm, stage.GpuTargetRpm);
    }

    [TestMethod]
    public void FanCurveProfile_Normalize_PreservesTwelveDiscoveryStagesWithoutFactoryCount()
    {
        var perfGroup1 = DiscoveryFanReference.GetFactoryTable(0x04, 1)!;
        var profile = FanCurveProfile.CreateDefault(0x04, perfGroup1);
        Assert.HasCount(DiscoveryFanReference.StageCount, profile.NativeStages!);

        profile.Normalize(0x04);

        Assert.HasCount(DiscoveryFanReference.StageCount, profile.NativeStages!);
    }
}
