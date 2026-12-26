using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class Phn1672FanReferenceTests
{
    private static FanReferenceIdentity VerifiedIdentity =>
        new("Predator PHN16-72", "V1.20", "1.15") { BoardProduct = "EQE_RTX" };

    [TestMethod]
    public void IdentityMatching_AcceptsVerifiedBoardAliasesAndRejectsOtherModelsOrEc()
    {
        Assert.IsTrue(Phn1672FanReference.Matches(VerifiedIdentity));
        Assert.IsTrue(Phn1672FanReference.Matches(new FanReferenceIdentity("PHN16-72", EcVersion: "1.15")));
        Assert.IsTrue(Phn1672FanReference.Matches(VerifiedIdentity with { BoardProduct = "JH63T" }));
        Assert.IsTrue(Phn1672FanReference.Matches(VerifiedIdentity with { BoardProduct = "JH83T" }));

        Assert.IsFalse(Phn1672FanReference.Matches(VerifiedIdentity with { EcVersion = "1.14" }));
        Assert.IsFalse(Phn1672FanReference.Matches(VerifiedIdentity with { BoardProduct = "Discovery_RTX" }));
        Assert.IsFalse(Phn1672FanReference.Matches(new FanReferenceIdentity("Predator PHN16S-71", EcVersion: "1.15")));
        Assert.IsFalse(Phn1672FanReference.Matches(new FanReferenceIdentity("Predator PHN16-73", EcVersion: "1.15")));
        Assert.IsFalse(Phn1672FanReference.Matches(null));

        Assert.IsTrue(Phn1672FanReference.MatchesModel(VerifiedIdentity with { EcVersion = "1.10" }));
    }

    [TestMethod]
    public void NativeEcAndAbsoluteRpmCapabilities_RemainStrictlyGated()
    {
        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(VerifiedIdentity));
        Assert.IsNull(FanHardwareCapabilities.TryGetVerified(VerifiedIdentity));
        Assert.IsNull(NativeFanTableLayout.TryGetForIdentity(VerifiedIdentity));
        Assert.AreEqual(FanControlAuthority.None, FanControlAuthority.Resolve(VerifiedIdentity));

        var gated = Phn1672FanReference.ResolveGated(VerifiedIdentity);
        Assert.IsFalse(gated.HasVerifiedReference);
        Assert.IsFalse(gated.HasReadOnlyPreview);
        Assert.IsFalse(gated.SupportsDirectEcVariantSelector);
        Assert.IsNull(gated.Layout);
        StringAssert.Contains(gated.ReferenceSource, "ROM-only");
        StringAssert.Contains(gated.ReferenceSource, "direct headroom boost requires verified PECM");

        var resolved = FanReferenceResolver.Resolve(VerifiedIdentity);
        Assert.IsFalse(resolved.HasVerifiedReference);
        Assert.IsFalse(resolved.HasReadOnlyPreview);
        Assert.IsFalse(resolved.SupportsDirectEcVariantSelector);
        Assert.IsNull(resolved.Layout);
        Assert.AreEqual(gated.ReferenceSource, resolved.ReferenceSource);

        var unverifiedEc = FanReferenceResolver.Resolve(VerifiedIdentity with { EcVersion = "1.10" });
        Assert.IsFalse(unverifiedEc.HasVerifiedReference);
        Assert.IsNull(unverifiedEc.Layout);
        StringAssert.Contains(unverifiedEc.ReferenceSource, "unverified EC version '1.10'");
    }

    [TestMethod]
    public void MmioToXramAddressMapping_MatchesVerifiedPecmAcpiOffsets()
    {
        Assert.AreEqual(0xFE0B0813UL, Phn1672FanReference.XramToMmioAddress(Phn1672FanReference.C1frOffset));
        Assert.AreEqual((ushort)0xF413, Phn1672FanReference.MmioToXramAddress(Phn1672FanReference.C1frOffset));

        Assert.AreEqual(0xFE0B0815UL, Phn1672FanReference.XramToMmioAddress(Phn1672FanReference.G1frOffset));
        Assert.AreEqual((ushort)0xF415, Phn1672FanReference.MmioToXramAddress(Phn1672FanReference.G1frOffset));

        Assert.AreEqual(0xFE0B0821UL, Phn1672FanReference.XramToMmioAddress(Phn1672FanReference.FanBehaviorGpuOffset));
        Assert.AreEqual(0xFE0B0822UL, Phn1672FanReference.XramToMmioAddress(Phn1672FanReference.FanBehaviorCpuOffset));
        Assert.AreEqual(0xFE0B082CUL, Phn1672FanReference.XramToMmioAddress(Phn1672FanReference.OpmsOffset));

        Assert.AreEqual(0xFE0B0837UL, Phn1672FanReference.XramToMmioAddress(Phn1672FanReference.CpufOffset));
        Assert.AreEqual((ushort)0xF437, Phn1672FanReference.MmioToXramAddress(Phn1672FanReference.CpufOffset));

        Assert.AreEqual(0xFE0B083AUL, Phn1672FanReference.XramToMmioAddress(Phn1672FanReference.GpufOffset));
        Assert.AreEqual((ushort)0xF43A, Phn1672FanReference.MmioToXramAddress(Phn1672FanReference.GpufOffset));

        Assert.AreEqual(0xFE0B085CUL, Phn1672FanReference.XramToMmioAddress(Phn1672FanReference.FtblOffset));
        Assert.AreEqual((ushort)0xF45C, Phn1672FanReference.MmioToXramAddress(Phn1672FanReference.FtblOffset));

        Assert.AreEqual(0xFE0B0D82UL, Phn1672FanReference.XramToMmioAddress(Phn1672FanReference.EccdMailboxOffset));
        Assert.AreEqual((ushort)0xF982, Phn1672FanReference.MmioToXramAddress(Phn1672FanReference.EccdMailboxOffset));
    }

    [TestMethod]
    public void DecodedRomDutyTables_AreCompleteMonotonicAndBounded()
    {
        foreach (bool gpu in new[] { false, true })
        foreach (bool f750Eq08 in new[] { false, true })
        {
            ReadOnlySpan<byte> curve = Phn1672FanReference.GetRomDutyCurve(gpu, f750Eq08);
            Assert.AreEqual(Phn1672FanReference.RomDutyCurveLength, curve.Length);
            Assert.AreEqual((byte)0, curve[0]);
            Assert.AreEqual((byte)100, curve[99]);

            for (int i = 1; i < curve.Length; i++)
            {
                Assert.IsGreaterThanOrEqualTo(curve[i - 1], curve[i], $"Non-monotonic ROM curve at index {i}");
                Assert.IsLessThanOrEqualTo((byte)100, curve[i]);
            }
        }

        // Verified endpoints from EC 1.15 ROM (0x5E94, 0x5EF8, 0x5F5C, 0x5FC0)
        Assert.AreEqual((byte)100, Phn1672FanReference.LookupRomDutyPercent(75, gpu: false, isF750Variant08: true));
        Assert.AreEqual((byte)100, Phn1672FanReference.LookupRomDutyPercent(66, gpu: true, isF750Variant08: true));
        Assert.AreEqual((byte)100, Phn1672FanReference.LookupRomDutyPercent(75, gpu: false, isF750Variant08: false));
        Assert.AreEqual((byte)100, Phn1672FanReference.LookupRomDutyPercent(69, gpu: true, isF750Variant08: false));

        Assert.AreEqual(24, Phn1672FanReference.GetRomFan2PairTable(secondaryVariant: false).Length);
        Assert.AreEqual(24, Phn1672FanReference.GetRomFan2PairTable(secondaryVariant: true).Length);

        for (int g = 0; g < Phn1672FanReference.RomThermalLimitGroupCount; g++)
            Assert.AreEqual(Phn1672FanReference.RomThermalLimitGroupBytes, Phn1672FanReference.GetRomThermalLimitGroup(g).Length);
    }
}
