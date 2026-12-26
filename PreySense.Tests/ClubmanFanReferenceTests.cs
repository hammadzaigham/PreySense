using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class ClubmanFanReferenceTests
{
    private static FanReferenceIdentity VerifiedIdentity =>
        new("Predator PT314-51s", "V1.11", "1.08") { BoardProduct = "Clubman_TLM" };

    [TestMethod]
    public void IdentityMatching_AcceptsVerifiedBoardAliasesAndRejectsOtherModelsOrEc()
    {
        Assert.IsTrue(ClubmanFanReference.Matches(VerifiedIdentity));
        Assert.IsTrue(ClubmanFanReference.Matches(new FanReferenceIdentity("PT314-51s", EcVersion: "1.08")));
        Assert.IsTrue(ClubmanFanReference.Matches(VerifiedIdentity with { BiosVersion = "V1.10" }));
        Assert.IsTrue(ClubmanFanReference.Matches(VerifiedIdentity with { BoardProduct = "GH47H" }));

        Assert.IsFalse(ClubmanFanReference.Matches(VerifiedIdentity with { EcVersion = "1.07" }));
        Assert.IsFalse(ClubmanFanReference.Matches(VerifiedIdentity with { BoardProduct = "EQE_RTX" }));
        Assert.IsFalse(ClubmanFanReference.Matches(new FanReferenceIdentity("Predator PHN16S-71", EcVersion: "1.08")));
        Assert.IsFalse(ClubmanFanReference.Matches(new FanReferenceIdentity("Predator PHN16-72", EcVersion: "1.08")));
        Assert.IsFalse(ClubmanFanReference.Matches(null));

        Assert.IsTrue(ClubmanFanReference.MatchesModel(VerifiedIdentity with { EcVersion = "1.05" }));
    }

    [TestMethod]
    public void NativeEcAndAbsoluteRpmCapabilities_RemainStrictlyGated()
    {
        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(VerifiedIdentity));
        Assert.IsNull(FanHardwareCapabilities.TryGetVerified(VerifiedIdentity));
        Assert.IsNull(NativeFanTableLayout.TryGetForIdentity(VerifiedIdentity));
        Assert.AreEqual(FanControlAuthority.None, FanControlAuthority.Resolve(VerifiedIdentity));

        var gated = ClubmanFanReference.ResolveGated(VerifiedIdentity);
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

        var unverifiedEc = FanReferenceResolver.Resolve(VerifiedIdentity with { EcVersion = "1.05" });
        Assert.IsFalse(unverifiedEc.HasVerifiedReference);
        Assert.IsNull(unverifiedEc.Layout);
        StringAssert.Contains(unverifiedEc.ReferenceSource, "unverified EC version '1.05'");
    }

    [TestMethod]
    public void MmioToXramAddressMapping_MatchesVerifiedPecmAcpiOffsets()
    {
        Assert.AreEqual(0xFE0B0803UL, ClubmanFanReference.XramToMmioAddress(ClubmanFanReference.PseeOffset));
        Assert.AreEqual((ushort)0xF403, ClubmanFanReference.MmioToXramAddress(ClubmanFanReference.PseeOffset));

        Assert.AreEqual(0xFE0B0813UL, ClubmanFanReference.XramToMmioAddress(ClubmanFanReference.C1frOffset));
        Assert.AreEqual((ushort)0xF413, ClubmanFanReference.MmioToXramAddress(ClubmanFanReference.C1frOffset));

        Assert.AreEqual(0xFE0B0815UL, ClubmanFanReference.XramToMmioAddress(ClubmanFanReference.G1frOffset));
        Assert.AreEqual((ushort)0xF415, ClubmanFanReference.MmioToXramAddress(ClubmanFanReference.G1frOffset));

        Assert.AreEqual(0xFE0B0821UL, ClubmanFanReference.XramToMmioAddress(ClubmanFanReference.FanBehaviorGpuOffset));
        Assert.AreEqual(0xFE0B0822UL, ClubmanFanReference.XramToMmioAddress(ClubmanFanReference.FanBehaviorCpuOffset));
        Assert.AreEqual(0xFE0B082CUL, ClubmanFanReference.XramToMmioAddress(ClubmanFanReference.OpmsOffset));
        Assert.AreEqual(0xFE0B0837UL, ClubmanFanReference.XramToMmioAddress(ClubmanFanReference.CpufOffset));
        Assert.AreEqual(0xFE0B083AUL, ClubmanFanReference.XramToMmioAddress(ClubmanFanReference.GpufOffset));
        Assert.AreEqual(0xFE0B085CUL, ClubmanFanReference.XramToMmioAddress(ClubmanFanReference.FtblOffset));
        Assert.AreEqual(0xFE0B0D82UL, ClubmanFanReference.XramToMmioAddress(ClubmanFanReference.EccdMailboxOffset));
    }
}
