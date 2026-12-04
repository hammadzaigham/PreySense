using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class ZpcFanReferenceTests
{
    // Coherent Turbo capture from issue #94, including XRAM padding.
    private const string TurboSnapshot =
        "00ff37003700000000000101053c263c26083408340102054136413609c409c40103ff463b463b0c1c0c1c0004ff4b404b400f0a0f0a0005ff50454e45132413240006ff7f4a524a157c157c0007ff7f7f7f4d177017d40008ff7f7f7f7f177017d40009ff7f7f7f7f177017d4000aff7f7f7f7f177017d4000000000000000000000000";

    [TestMethod]
    public void LiveTurboMatchesBothLoaderVariants()
    {
        var captured = ZpcFanReference.DecodeTable(Convert.FromHexString(TurboSnapshot));
        Assert.HasCount(11, captured.Stages);
        Assert.AreEqual(6000, captured.CpuCustomCeilingRpm);
        Assert.AreEqual(6100, captured.GpuCustomCeilingRpm);
        for (int variant = 0; variant < 2; variant++)
        {
            var table = ZpcFanReference.GetFactoryTable(0, variant);
            CollectionAssert.AreEqual(captured.Stages.ToArray(), table.Stages.ToArray());
        }

        var cpuCurve = captured.GetRisingCurve(gpu: false);
        Assert.AreEqual(0, cpuCurve.LeadIn);
        CollectionAssert.AreEqual(new[] { 55, 60, 65, 70, 75, 80 }, cpuCurve.Temperatures);
        CollectionAssert.AreEqual(new[] { 2100, 2500, 3100, 3850, 4900, 5500 }, cpuCurve.Targets);
    }

    [TestMethod]
    public void VariantSwitchChangesOnlyFanmOneAndPreservesCustomCeilings()
    {
        for (byte fanm = 0; fanm <= 4; fanm++)
        {
            Assert.AreEqual(fanm + 5, ZpcFanReference.GetFactorySlot(fanm, 1));
            var first = ZpcFanReference.GetFactoryTable(fanm, 0);
            var second = ZpcFanReference.GetFactoryTable(fanm, 1);
            Assert.AreEqual(fanm != 1, first.Stages.SequenceEqual(second.Stages));
            Assert.AreEqual(6000, first.CpuCustomCeilingRpm);
            Assert.AreEqual(6100, second.GpuCustomCeilingRpm);
        }
    }

    [TestMethod]
    public void DecoderRejectsUnexpectedPaddingAndOtherLayouts()
    {
        var bytes = Convert.FromHexString(TurboSnapshot);
        bytes[^1] = 1;
        Assert.ThrowsExactly<ArgumentException>(() => ZpcFanReference.DecodeTable(bytes));
        bytes[11] = 2;
        Assert.ThrowsExactly<ArgumentException>(() => ZpcFanReference.DecodeTable(bytes.AsSpan(0, 121)));
        Assert.ThrowsExactly<ArgumentException>(() => ZpcFanReference.DecodeTable(new byte[110]));
    }

    [TestMethod]
    public void IdentityMatchingDoesNotEnableHardwareWrites()
    {
        FanReferenceIdentity exact = new("Predator PH16-73", "V1.53", "1.05");
        Assert.IsTrue(ZpcFanReference.Matches(exact));
        Assert.IsTrue(ZpcFanReference.Matches(exact with { BiosVersion = "V1.54" }));
        Assert.IsFalse(ZpcFanReference.Matches(exact with { Model = "Predator PHN16S-71" }));
        Assert.IsFalse(FanReferenceResolver.Resolve(exact).HasVerifiedReference);
        Assert.AreEqual(FanHardwareCapabilities.Ph1673Ec105, FanHardwareCapabilities.TryGetVerified(exact));
    }
}
