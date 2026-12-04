using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class MacanFanReferenceTests
{
    private static readonly FanReferenceIdentity Identity =
        new("Predator PHN16-73", "V1.28", "1.08") { BoardProduct = "Macan_ARX" };

    [TestMethod]
    [DataRow(0, 0, 6350, 6150)]
    [DataRow(1, 1, 6400, 6150)]
    [DataRow(2, 2, 5100, 5150)]
    [DataRow(3, 3, 5070, 5120)]
    [DataRow(4, 2, 5100, 5150)]
    [DataRow(5, 3, 5070, 5120)]
    [DataRow(6, 2, 5100, 5150)]
    [DataRow(7, 3, 5070, 5120)]
    public void QualifiedIdentityExposesReadOnlyFactoryCurvesForEveryMode(
        int selector, int expectedGroup, int cpuCeiling, int gpuCeiling)
    {
        int group = MacanFanReference.DecodeCoolingGroup((byte)(0x20 | selector));
        Assert.AreEqual(expectedGroup, group);
        var reference = FanReferenceResolver.Resolve(Identity, directEcVariantBit: group);
        Assert.IsTrue(reference.HasReadOnlyPreview);
        Assert.IsTrue(reference.HasVerifiedReference);
        Assert.AreEqual(NativeFanTableLayout.Macan, reference.Layout);
        var caps = FanHardwareCapabilities.TryGetVerified(Identity);
        Assert.IsNotNull(caps);
        Assert.IsTrue(caps.FirmwareTableSupported);
        Assert.IsTrue(caps.DirectEcBoostSupported);
        Assert.IsTrue(caps.HybridAbsoluteSoftwareSupported);
        Assert.IsFalse(AdapterPowerLimitService.IsSupportedHardware(Identity.Model));
        var actp = new AdapterPowerLimitService(() => null, () => Identity.Model!, () => Identity);
        Assert.IsNotNull(actp.CurrentProfile);
        CollectionAssert.AreEqual(new byte[] { 0x08, 0x09 }, actp.GetSupportedPresets().Select(p => p.Code).ToArray());

        foreach (byte mode in new byte[] { 0x05, 0x04, 0x01, 0x00, 0x06 })
        {
            var curve = reference.TryGetReadOnlyPreview(mode);
            Assert.IsNotNull(curve);
            Assert.IsTrue(curve.IsModeMappingVerified);
            Assert.AreEqual(cpuCeiling, curve.TerminalCpuRpm);
            Assert.AreEqual(gpuCeiling, curve.TerminalGpuRpm);
            Assert.IsNotEmpty(curve.CpuTemperatures);
            Assert.IsNotEmpty(curve.GpuTemperatures);
            var table = reference.TryGetTable(mode);
            Assert.IsNotNull(table);
            Assert.AreEqual(cpuCeiling, table.MaxCpuRpm);
            Assert.AreEqual(gpuCeiling, table.MaxGpuRpm);
            Assert.IsNull(reference.TryGetZpcFactoryTable(mode));
        }
    }

    [TestMethod]
    public void ChartsUseTheMacanModeSlots()
    {
        var reference = FanReferenceResolver.Resolve(Identity, directEcVariantBit: 0);
        Assert.AreEqual(55, reference.TryGetReadOnlyPreview(0x05)!.CpuTemperatures[0]);
        Assert.AreEqual(45, reference.TryGetReadOnlyPreview(0x04)!.CpuTemperatures[0]);
        Assert.AreEqual(53, reference.TryGetReadOnlyPreview(0x01)!.GpuTemperatures[0]);
        Assert.AreEqual(56, reference.TryGetReadOnlyPreview(0x00)!.GpuTemperatures[0]);
        Assert.AreEqual(56, reference.TryGetReadOnlyPreview(0x06)!.GpuTemperatures[0]);
    }

    [TestMethod]
    public void ProbeOnlyRaisesOneNormalCpuTargetAndKeepsFactoryTerminal()
    {
        var factory = MacanFanReference.GetFactoryTable(0x01, 0)!;
        byte[] baseline = NativeEcFanTableController.EncodeFactoryTable(factory);
        Assert.IsTrue(MacanFanReference.MatchesFactoryRecords(2, baseline));
        Assert.IsTrue(NativeEcFanTableController.TryCompileMacanProbe(factory, 2, out byte[] candidate));
        Assert.IsFalse(MacanFanReference.MatchesFactoryRecords(2, candidate));
        Assert.IsTrue(FactoryFanReference.TryDecodeLiveXramTable(candidate, 0x01, 0, out var changed, out _));
        Assert.IsNotNull(changed);
        Assert.AreEqual(factory.Stages[2].CpuTargetRpm + 250, changed.Stages[2].CpuTargetRpm);
        Assert.IsTrue(baseline.AsSpan(0, 28).SequenceEqual(candidate.AsSpan(0, 28)));
        Assert.IsTrue(baseline.AsSpan(30).SequenceEqual(candidate.AsSpan(30)));
        Assert.IsFalse(NativeEcFanTableController.TryCompileMacanProbe(factory, 0, out _));
        Assert.IsFalse(NativeEcFanTableController.TryCompileMacanProbe(factory, 11, out _));
    }

    [TestMethod]
    public void PreviewRequiresTheExactFirmwareAndAReadCoolingGroup()
    {
        Assert.IsFalse(FanReferenceResolver.Resolve(Identity).HasReadOnlyPreview);
        Assert.IsFalse(FanReferenceResolver.Resolve(Identity, directEcVariantBit: 4).HasReadOnlyPreview);
        foreach (var unsupported in new[]
        {
            Identity with { BoardProduct = null },
            Identity with { BoardProduct = "Emira_ARX" },
            Identity with { Model = "Predator PH16-73" },
            Identity with { BiosVersion = "V1.26" },
            Identity with { EcVersion = "1.05" }
        })
        {
            var reference = FanReferenceResolver.Resolve(unsupported, directEcVariantBit: 0);
            Assert.IsFalse(reference.HasReadOnlyPreview);
            Assert.IsFalse(reference.SupportsDirectEcVariantSelector);
        }
    }
}
