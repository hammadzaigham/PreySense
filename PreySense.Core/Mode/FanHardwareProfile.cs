using System;
using System.Collections.Generic;

namespace PreySense.Mode;

/// <summary>Canonical native EC fan-table hardware family identifier.</summary>
public enum FanFamilyId
{
    Neo16S = 0,
    Macan = 1,
    Compass = 2,
    Zpc = 3,
    Discovery = 4
}

/// <summary>
/// Centralized hardware profile binding identity matching, table layout, verified capabilities,
/// and factory reference resolution for a single EC fan-table family.
/// </summary>
public sealed class FanHardwareProfile
{
    internal FanHardwareProfile(
        FanFamilyId family,
        string profileId,
        Func<FanReferenceIdentity?, bool> matches,
        NativeFanTableLayout layout,
        FanHardwareCapabilities capabilities,
        bool supportsDirectEcVariantSelector,
        Func<FanReferenceIdentity, int?, int?, int?, string?, FactoryFanTable?, FanReferenceResolution> resolveReference)
    {
        Family = family;
        ProfileId = profileId;
        Matches = matches;
        Layout = layout;
        Capabilities = capabilities;
        SupportsDirectEcVariantSelector = supportsDirectEcVariantSelector;
        ResolveReference = resolveReference;
    }

    public FanFamilyId Family { get; }
    public string ProfileId { get; }
    public Func<FanReferenceIdentity?, bool> Matches { get; }
    public NativeFanTableLayout Layout { get; }
    public FanHardwareCapabilities Capabilities { get; }
    public bool SupportsDirectEcVariantSelector { get; }
    internal Func<FanReferenceIdentity, int?, int?, int?, string?, FactoryFanTable?, FanReferenceResolution> ResolveReference { get; }
}

/// <summary>
/// Single authoritative registry for verified/qualified native EC fan hardware profiles.
/// Eliminates duplicated per-family identity switches across Core, services, and ViewModels.
/// </summary>
public static class FanHardwareProfileRegistry
{
    public static FanHardwareProfile Neo16S { get; } = new(
        family: FanFamilyId.Neo16S,
        profileId: "Neo16S",
        matches: FanReferenceResolver.MatchesPhn16s71,
        layout: NativeFanTableLayout.Neo16S,
        capabilities: FanHardwareCapabilities.Phn16s71Ec108,
        supportsDirectEcVariantSelector: true,
        resolveReference: FanReferenceResolver.ResolveNeo16S);

    public static FanHardwareProfile Macan { get; } = new(
        family: FanFamilyId.Macan,
        profileId: "Macan",
        matches: MacanFanReference.Matches,
        layout: NativeFanTableLayout.Macan,
        capabilities: FanHardwareCapabilities.Phn1673Ec108,
        supportsDirectEcVariantSelector: true,
        resolveReference: FanReferenceResolver.ResolveMacan);

    public static FanHardwareProfile Compass { get; } = new(
        family: FanFamilyId.Compass,
        profileId: "Compass",
        matches: CompassFanReference.Matches,
        layout: NativeFanTableLayout.Compass,
        capabilities: FanHardwareCapabilities.Phn1671Ec105,
        supportsDirectEcVariantSelector: false,
        resolveReference: (identity, _, _, _, _, _) => FanReferenceResolver.ResolveCompass(identity));

    public static FanHardwareProfile Discovery { get; } = new(
        family: FanFamilyId.Discovery,
        profileId: "Discovery",
        matches: DiscoveryFanReference.Matches,
        layout: NativeFanTableLayout.Discovery,
        capabilities: FanHardwareCapabilities.DiscoveryEc106,
        supportsDirectEcVariantSelector: true,
        resolveReference: FanReferenceResolver.ResolveDiscovery);

    public static FanHardwareProfile Zpc { get; } = new(
        family: FanFamilyId.Zpc,
        profileId: "Zpc",
        matches: ZpcFanReference.Matches,
        layout: NativeFanTableLayout.Emira,
        capabilities: FanHardwareCapabilities.Ph1673Ec105,
        supportsDirectEcVariantSelector: true,
        resolveReference: (identity, _, _, directEcVariantBit, directEcDetail, observedFactoryTable) =>
            FanReferenceResolver.ResolveZpcLayoutPreview(identity, directEcVariantBit, directEcDetail, observedFactoryTable));

    public static FanHardwareProfile Zpd { get; } = new(
        family: FanFamilyId.Zpc,
        profileId: "Zpd",
        matches: ZpdFanReference.Matches,
        layout: NativeFanTableLayout.Emira,
        capabilities: FanHardwareCapabilities.Ph1873Ec109,
        supportsDirectEcVariantSelector: true,
        resolveReference: (identity, _, _, directEcVariantBit, directEcDetail, observedFactoryTable) =>
            FanReferenceResolver.ResolveZpcLayoutPreview(identity, directEcVariantBit, directEcDetail, observedFactoryTable));

    public static IReadOnlyList<FanHardwareProfile> AllProfiles { get; } =
    [
        Neo16S,
        Macan,
        Compass,
        Discovery,
        Zpc,
        Zpd
    ];

    public static FanHardwareProfile? TryResolve(FanReferenceIdentity? identity)
    {
        if (identity is null)
            return null;

        for (int i = 0; i < AllProfiles.Count; i++)
        {
            var profile = AllProfiles[i];
            if (profile.Matches(identity))
                return profile;
        }

        return null;
    }

    public static FanHardwareProfile GetRequired(FanFamilyId family)
    {
        for (int i = 0; i < AllProfiles.Count; i++)
        {
            if (AllProfiles[i].Family == family)
                return AllProfiles[i];
        }

        throw new ArgumentOutOfRangeException(nameof(family), family, "Unknown fan hardware family.");
    }
}
