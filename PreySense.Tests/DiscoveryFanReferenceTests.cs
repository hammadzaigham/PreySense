using System.Buffers.Binary;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class DiscoveryFanReferenceTests
{
    private static FanReferenceIdentity Identity => new("Predator PH16-71", "V1.16", "1.06")
        { BoardProduct = "Discovery_RTX" };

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
            MaxGpuRpm = 6100,
            QualifiedNonZeroCpuFloorRpm = 1600,
            QualifiedNonZeroGpuFloorRpm = 1800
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
}
