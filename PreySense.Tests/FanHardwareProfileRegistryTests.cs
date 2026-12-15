using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class FanHardwareProfileRegistryTests
{
    public static IEnumerable<object[]> AllVerifiedFamilies()
    {
        yield return [FanFamilyId.Neo16S, new FanReferenceIdentity("Predator PHN16S-71", EcVersion: "1.08"), NativeFanTableLayout.Neo16S, FanHardwareCapabilities.Phn16s71Ec108];
        yield return [FanFamilyId.Macan, new FanReferenceIdentity("Predator PHN16-73", BiosVersion: "V1.28", EcVersion: "1.08") { BoardProduct = "Macan_ARX" }, NativeFanTableLayout.Macan, FanHardwareCapabilities.Phn1673Ec108];
        yield return [FanFamilyId.Compass, new FanReferenceIdentity("Predator PHN16-71", EcVersion: "1.05"), NativeFanTableLayout.Compass, FanHardwareCapabilities.Phn1671Ec105];
        yield return [FanFamilyId.Discovery, new FanReferenceIdentity("Predator PH16-71", EcVersion: "1.06") { BoardProduct = "Discovery_RTX" }, NativeFanTableLayout.Discovery, FanHardwareCapabilities.DiscoveryEc106];
        yield return [FanFamilyId.Discovery, new FanReferenceIdentity("Predator PH18-71", BiosVersion: "V1.18", EcVersion: "1.06") { BoardProduct = "EQS_RTX" }, NativeFanTableLayout.Discovery, FanHardwareCapabilities.DiscoveryEc106];
        yield return [FanFamilyId.Zpc, new FanReferenceIdentity("Predator PH16-73", EcVersion: "1.05"), NativeFanTableLayout.Emira, FanHardwareCapabilities.Ph1673Ec105];
        yield return [FanFamilyId.Zpc, new FanReferenceIdentity("Predator PH18-73", "V1.54", "1.09") { BoardProduct = "Vantage_ARX" }, NativeFanTableLayout.Emira, FanHardwareCapabilities.Ph1873Ec109];
    }

    [TestMethod]
    public void VantageNativeSupportRequiresMatchingIdentityAndAnObservedTurboTable()
    {
        var identity = new FanReferenceIdentity("Predator PH18-73", "V1.54", "1.09") { BoardProduct = "Vantage_ARX" };
        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(identity with { BoardProduct = "Emira_ARX" }));
        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(identity with { EcVersion = "1.05" }));
        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(identity with { BiosVersion = "V1.53" }));
        Assert.IsNull(FanReferenceResolver.Resolve(identity).TryGetZpcFactoryTable(0x05));

        var factory = ZpdFanReference.GetFactoryTable(0, 0).ToFactoryFanTable("Turbo", 0x05, 0, 0);
        var resolution = FanReferenceResolver.Resolve(identity, observedFactoryTable: factory);
        Assert.AreEqual(5000, resolution.TryGetZpcFactoryTable(0x05)?.MaxCpuRpm);
        Assert.AreEqual(5000, resolution.TryGetZpcFactoryTable(0x05)?.MaxGpuRpm);
        Assert.IsNull(resolution.TryGetZpcFactoryTable(0x04));
    }

    [TestMethod]
    [DynamicData(nameof(AllVerifiedFamilies))]
    public void TryResolve_AgreesWithLayoutCapabilitiesAndReferenceResolver(
        FanFamilyId expectedFamily,
        FanReferenceIdentity identity,
        NativeFanTableLayout expectedLayout,
        FanHardwareCapabilities expectedCapabilities)
    {
        var profile = FanHardwareProfileRegistry.TryResolve(identity);
        Assert.IsNotNull(profile);
        Assert.AreEqual(expectedFamily, profile.Family);
        Assert.AreSame(expectedLayout, profile.Layout);
        Assert.AreSame(expectedCapabilities, profile.Capabilities);

        Assert.AreSame(expectedLayout, NativeFanTableLayout.TryGetForIdentity(identity));
        Assert.AreSame(expectedCapabilities, FanHardwareCapabilities.TryGetVerified(identity));

        var resolution = FanReferenceResolver.Resolve(identity);
        Assert.AreSame(expectedLayout, resolution.Layout);
        Assert.AreEqual(profile.SupportsDirectEcVariantSelector, resolution.SupportsDirectEcVariantSelector);
    }

    [TestMethod]
    public void TryResolve_UnverifiedOrUnknownIdentity_ReturnsNullAndUnsupported()
    {
        var unverifiedNeo = new FanReferenceIdentity("Predator PHN16S-71", EcVersion: "1.05");
        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(unverifiedNeo));
        Assert.IsNull(FanHardwareCapabilities.TryGetVerified(unverifiedNeo));
        Assert.IsNull(NativeFanTableLayout.TryGetForIdentity(unverifiedNeo));

        var resolution = FanReferenceResolver.Resolve(unverifiedNeo);
        Assert.IsFalse(resolution.HasVerifiedReference);
        StringAssert.Contains(resolution.ReferenceSource, "Unverified EC version");

        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(null));
        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(new FanReferenceIdentity("Unknown Laptop", EcVersion: "1.00")));
    }

    [TestMethod]
    [DataRow("Predator PHN16-72", "EQE_RTX", "1.15", "immutable ROM-only")]
    [DataRow("Predator PT314-51s", "Clubman_TLM", "1.08", "immutable ROM-only")]
    public void TryResolveGated_ReturnsCompalDiagnosticResolutionWithoutWriteAccess(
        string model,
        string board,
        string ecVersion,
        string expectedDiagnosticToken)
    {
        var identity = new FanReferenceIdentity(model, EcVersion: ecVersion) { BoardProduct = board };
        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(identity));

        var resolution = FanReferenceResolver.Resolve(identity);
        Assert.IsFalse(resolution.HasVerifiedReference);
        Assert.IsNull(resolution.TryGetTable(1));
        StringAssert.Contains(resolution.ReferenceSource, expectedDiagnosticToken);
    }

    [TestMethod]
    [DataRow(FanFamilyId.Discovery, NativeRestorationCapability.VerifiedXramAndModeRestore)]
    [DataRow(FanFamilyId.Zpc, NativeRestorationCapability.Unverified)]
    [DataRow(FanFamilyId.Neo16S, NativeRestorationCapability.VerifiedXramAndModeRestore)]
    [DataRow(FanFamilyId.Macan, NativeRestorationCapability.VerifiedXramAndModeRestore)]
    [DataRow(FanFamilyId.Compass, NativeRestorationCapability.VerifiedXramAndModeRestore)]
    public void UnverifiedRestorationGates_ArePreservedInRegistry(
        FanFamilyId family,
        NativeRestorationCapability expectedCapability)
    {
        Assert.AreEqual(
            expectedCapability,
            FanHardwareProfileRegistry.GetRequired(family).Layout.RestorationCapability);
    }
}
