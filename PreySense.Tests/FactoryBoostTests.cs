using PreySense.Core.Hardware;
using PreySense.Mode;
using Calibration = PreySense.Mode.CompalFanBoost.Calibration;

namespace PreySense.Tests;

[TestClass]
public sealed class FactoryBoostTests
{
    private static readonly FanReferenceIdentity Etron = new("Predator PH16-72", "V1.11", "1.05")
        { BoardProduct = "eTron_RTX" };

    [TestMethod]
    public void FactoryReferenceRequiresQualifiedBoardEcAndGroup()
    {
        Assert.IsNull(FanReferenceResolver.Resolve(Etron).TryGetTable(1));
        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(Etron with { BoardProduct = "EQE_RTX" }));
        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(Etron with { Model = "PH18-72" }));
        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(Etron with { EcVersion = "1.04" }));
        for (int group = 0; group < 4; group++)
        {
            var resolution = FanReferenceResolver.Resolve(Etron, directEcVariantBit: group);
            Assert.IsNull(resolution.TryGetTable(2));
            foreach (byte mode in new byte[] { 1, 0, 4, 5, 6 })
            {
                var table = resolution.TryGetTable(mode)!;
                Assert.HasCount(12, table.Stages);
                Assert.AreEqual(0, table.Layout.WritableRecordCount);
                Assert.IsTrue(table.Layout.UsesFactoryBoost);
                var points = FanCurveProfile.CreateDefaultSoftwareCoolingPoints(table);
                Assert.IsTrue(FanCurveProfile.HasValidSoftwareCoolingPoints(points));
                foreach (bool gpu in new[] { false, true })
                for (int temp = 0; temp <= 100; temp++)
                    Assert.AreEqual(table.GetSelectableRpmRange(temp, gpu).FactoryRpm,
                        FanCurveFollower.FactoryCurveTarget(points, table, temp, gpu));
            }
        }
    }

    [TestMethod]
    public void EcoReportRequiresMatchingSlotAndUnmodifiedFactoryBytes()
    {
        byte[] eco = Convert.FromHexString(
            "00ff370039000000000001053c323c3707080708020540383f3a079407940305443d423d0848084804057f4145400910091005ff7f7f7f430a500a5006ff7f7f7f7f0a500a5007ff7f7f7f7f0a500a5008ff7f7f7f7f0a500a5009ff7f7f7f7f0a500a500aff7f7f7f7f0a500a500bff7f7f7f7f16b21716");
        Assert.IsTrue(EtronFanReference.MatchesFactory(6, 0, 4, 4, eco));
        Assert.IsFalse(EtronFanReference.MatchesFactory(6, 0, 4, 1, eco));
        Assert.IsFalse(EtronFanReference.MatchesFactory(6, 1, 4, 4, eco));
        Assert.IsFalse(EtronFanReference.MatchesFactory(1, 0, 4, 4, eco));
        eco[^1] ^= 1;
        Assert.IsFalse(EtronFanReference.MatchesFactory(6, 0, 4, 4, eco));
    }

    [TestMethod]
    public void RpmInterpolationIsStraightAcrossStepsAndClipsAtFactory()
    {
        var table = EtronFanReference.GetFactoryTable(1, 0)!;
        SoftwareCoolingPoint[] points =
        [
            new() { CpuTempC = 40, GpuTempC = 40, CoolingPercent = 40 },
            new() { CpuTempC = 60, GpuTempC = 60, CoolingPercent = 80 }
        ];
        int start = table.EstimateTargetRpmAtTemperature(40, 40);
        int end = table.EstimateTargetRpmAtTemperature(60, 80);
        for (int t = 40; t <= 60; t++)
            Assert.AreEqual(start + (end - start) * (t - 40) / 20,
                FanCurveFollower.FactoryCurveTarget(points, table, t, false), 1);
        points[0].CoolingPercent = 0;
        points[1].CoolingPercent = 5;
        Assert.AreEqual(1800, FanCurveFollower.FactoryCurveTarget(points, table, 50, false));
        var profile = new FanCurveProfile { SoftwareCoolingPoints = [.. points] };
        Assert.AreEqual(0, new FanCurveFollower().EvaluateProfile(50, 50, profile, table).CpuPercent);
    }

    [TestMethod]
    public void SeparatePercentagesStillFollowTheFartherSensor()
    {
        var profile = new FanCurveProfile
        {
            SoftwareCoolingPoints =
            [
                new() { CpuTempC = 30, GpuTempC = 40, CoolingPercent = 10, GpuCoolingPercent = 0 },
                new() { CpuTempC = 70, GpuTempC = 80, CoolingPercent = 90, GpuCoolingPercent = 40 }
            ]
        };
        foreach (var (cpu, gpu) in new[] { (50, 40), (30, 60) })
        {
            var result = new FanCurveFollower().EvaluateProfile(cpu, gpu, profile, null);
            Assert.AreEqual(50, result.CpuPercent);
            Assert.AreEqual(20, result.GpuPercent);
        }
    }

    [TestMethod]
    public void PercentageEditsPreserveTheOtherFanAndRoundTripSharedLegacyPoints()
    {
        var point = new SoftwareCoolingPoint { CoolingPercent = 40 };
        point.SetDemand(false, 10);
        Assert.AreEqual(40, point.Demand(true));
        point.SetDemand(true, 80);
        Assert.AreEqual(10, point.Demand(false));
        point.SetDemand(false, 80);
        Assert.IsNull(point.GpuCoolingPercent);
    }

    [TestMethod]
    public void RomRisingStagesUseTheCorrectProfileAndFanCalibration()
    {
        Assert.IsNull(CompalFanCurve.ForClubman(6));
        Assert.IsNull(CompalFanCurve.ForNeo(2, true));
        var neo = CompalFanCurve.ForNeo(1, false)!;
        Assert.AreEqual(0, neo.EstimateTargetRpmAtTemperature(41, 0, false));
        Assert.AreEqual(1900, neo.EstimateTargetRpmAtTemperature(42, 0, false));
        Assert.AreEqual(1800, CompalFanCurve.ForNeo(1, true)!.EstimateTargetRpmAtTemperature(42, 0, false));
        Assert.AreEqual(2100, neo.EstimateTargetRpmAtTemperature(55, 0, true));
        Assert.AreEqual(2900, CompalFanCurve.ForClubman(1)!.EstimateTargetRpmAtTemperature(65, 0, true));
        foreach (byte mode in new byte[] { 0, 1, 4, 5, 6 })
        foreach (var curve in new[] { CompalFanCurve.ForNeo(mode, true), CompalFanCurve.ForNeo(mode, false), CompalFanCurve.ForClubman(mode) })
        {
            if (curve is null) continue;
            var points = curve.CreateDefaultPoints();
            Assert.IsTrue(FanCurveProfile.HasValidSoftwareCoolingPoints(points));
            foreach (bool gpu in new[] { false, true })
            for (int temp = 0; temp <= 100; temp++)
            {
                int floor = curve.EstimateTargetRpmAtTemperature(temp, 0, gpu);
                Assert.AreEqual(floor, FanCurveFollower.FactoryCurveTarget(points, curve, temp, gpu));
                int previous = floor;
                for (int boost = 0; boost <= 100; boost += 10)
                {
                    int rpm = curve.EstimateTargetRpmAtTemperature(temp, boost, gpu);
                    Assert.IsGreaterThanOrEqualTo(previous, rpm);
                    int applied = curve.EstimateBoostPercentAtTemperature(temp, rpm, gpu);
                    Assert.AreEqual(rpm, curve.EstimateTargetRpmAtTemperature(temp, applied, gpu));
                    previous = rpm;
                }
            }
        }
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public void DirectRequestsRequireCustomOwnershipAndAppliedReadback(bool compal)
    {
        ulong address = compal ? ClubmanFanReference.PecmMmioBaseAddress : AcerEramRegion.Phn1671Base;
        ulong cpu = address + (compal ? 0x37UL : 0x49UL);
        ulong gpu = address + (compal ? 0x3AUL : 0x4AUL);
        using var memory = new Memory();
        var data = memory.Bytes;
        data[cpu] = data[gpu] = 0;
        if (compal)
        {
            data[address + 3] = 0x10;
            data[address + 0x21] = 0x30;
            data[address + 0x22] = 0x0C;
        }
        else
        {
            data[address + 0x4E] = 0x30;
            data[address + 0x54] = 4;
            data[address + 0x63] = 0x20;
            data[address + 0x64] = 0x71;
            data[address + 0x5F0] = 0x0F;
        }
        bool Update(byte c, byte g) => compal ? CompalFanBoost.TryUpdate(memory, c, g)
            : EtronFanAdapter.TryUpdate(memory, 0, 4, c, g);
        Assert.IsTrue(Update(30, 60));
        Assert.IsTrue(Update(30, 60));
        Assert.IsTrue(Update(30, 80));
        CollectionAssert.AreEqual(new[] { cpu, gpu, gpu }, memory.Writes);
        memory.Ignore = gpu;
        Assert.IsFalse(Update(40, 20));
        int count = memory.Writes.Count;
        data[address + (compal ? 3UL : 0x5F0UL)] = 0;
        Assert.IsFalse(Update(20, 20));
        Assert.HasCount(count, memory.Writes);
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public void CompalFactoryPolicyAllowsDiscoveryButNeverGrantsWriteOwnership(bool neo)
    {
        const ulong address = ClubmanFanReference.PecmMmioBaseAddress;
        using var memory = new Memory();
        var bytes = memory.Bytes;
        bytes[address + 0x37] = bytes[address + 0x3A] = 0;
        bytes[address + 0x21] = bytes[address + 0x22] = 0;
        bytes[address + 3] = 0;
        if (neo) bytes[address + 0x350] = 8;
        Assert.IsFalse(CompalFanBoost.TryReadProfile(memory, neo, out _, out _));

        bytes[address + 3] = 0x50;
        Assert.IsTrue(CompalFanBoost.TryReadProfile(memory, neo, out var variant, out string reason), reason);
        Assert.AreEqual(neo ? Calibration.Neo08 : Calibration.Clubman, variant);
        Assert.IsFalse(CompalFanBoost.TryUpdate(memory, 20, 30));
        bytes[address + 0x21] = 0x30;
        Assert.IsFalse(CompalFanBoost.TryUpdate(memory, 20, 30));
        bytes[address + 0x22] = 0xFF;
        Assert.IsFalse(CompalFanBoost.TryReadProfile(memory, neo, out _, out _));
        Assert.IsFalse(CompalFanBoost.TryUpdate(memory, 20, 30));
        bytes[address + 0x22] = 0x04;
        bytes[address + 0x21] = 0x10;
        bytes[address + 0x350] = 0xFF;
        Assert.IsTrue(CompalFanBoost.TryReadProfile(memory, neo, out variant, out _));
        Assert.AreEqual(neo ? Calibration.NeoUnknown : Calibration.Clubman, variant);
        bytes[address + 0x350] = 0;
        Assert.IsTrue(CompalFanBoost.TryReadProfile(memory, neo, out variant, out _));
        Assert.AreEqual(neo ? Calibration.NeoDefault : Calibration.Clubman, variant);
        bytes[address + 0x37] = 101;
        Assert.IsFalse(CompalFanBoost.TryReadProfile(memory, neo, out _, out _));
        Assert.IsEmpty(memory.Writes);
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void Phn1672MissingSelectorKeepsFactoryCoolingAndUsesBothRomProfiles(bool returnedFf)
    {
        const ulong address = Phn1672FanReference.PecmMmioBaseAddress;
        using var memory = new Memory();
        var bytes = memory.Bytes;
        bytes[address + 0x37] = bytes[address + 0x3A] = 0;
        bytes[address + 0x21] = 0x10;
        bytes[address + 0x22] = 0x04;
        bytes[address + 3] = 0x10;
        if (returnedFf) bytes[address + 0x350] = 0xFF;
        Assert.IsTrue(CompalFanBoost.TryReadProfile(memory, true, out var calibration, out string detail));
        Assert.AreEqual(returnedFf ? "returned 0xFF" : "read failed", detail);
        Assert.AreEqual(Calibration.NeoUnknown, calibration);
        Assert.IsNull(CompalFanBoost.CurveFor(0xFE, calibration));
        foreach (byte mode in new byte[] { 0, 1, 4, 5, 6 })
        {
            var curve = CompalFanBoost.CurveFor(mode, calibration)!;
            var first = CompalFanCurve.ForNeo(mode, true)!;
            var second = CompalFanCurve.ForNeo(mode, false)!;
            Assert.IsTrue(curve.UsesCombinedEstimate);
            var points = curve.CreateDefaultPoints();
            Assert.IsTrue(FanCurveProfile.HasValidSoftwareCoolingPoints(points));
            foreach (bool gpu in new[] { false, true })
            {
                var temperatures = curve.Temperatures(gpu);
                var targets = curve.Targets(gpu);
                Assert.AreEqual(Math.Max(first.MaxRpm(gpu), second.MaxRpm(gpu)), curve.MaxRpm(gpu));
                for (int t = 0; t <= 105; t++)
                {
                    int index = Array.FindLastIndex(temperatures, rise => rise <= t);
                    int floor = index < 0 ? 0 : targets[index];
                    Assert.AreEqual(floor, FanCurveFollower.FactoryCurveTarget(points, curve, t, gpu));
                    Assert.AreEqual(0, curve.EstimateBoostPercentAtTemperature(t, floor, gpu));
                    for (int boost = 0; boost <= 100; boost += 10)
                    {
                        int rpm = Math.Max(first.EstimateTargetRpmAtTemperature(t, boost, gpu),
                            second.EstimateTargetRpmAtTemperature(t, boost, gpu));
                        Assert.AreEqual(rpm, curve.EstimateTargetRpmAtTemperature(t, boost, gpu));
                        int applied = curve.EstimateBoostPercentAtTemperature(t, rpm, gpu);
                        Assert.AreEqual(rpm, curve.EstimateTargetRpmAtTemperature(t, applied, gpu));
                    }
                }
            }
        }
        Assert.IsFalse(CompalFanBoost.TryUpdate(memory, 20, 30));
        Assert.IsEmpty(memory.Writes);
    }

    private sealed class Memory : IPhysicalMemoryByteAccess
    {
        public readonly Dictionary<ulong, byte> Bytes = [];
        public readonly List<ulong> Writes = [];
        public ulong Ignore;
        public bool ReadPhysicalByte(ulong address, out byte value) => Bytes.TryGetValue(address, out value);
        public bool WritePhysicalByte(ulong address, byte value)
        {
            Writes.Add(address);
            if (address != Ignore) Bytes[address] = value;
            return true;
        }
        public void Dispose() { }
    }
}
