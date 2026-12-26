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
    Discovery = 4,
    Etron = 5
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
        Func<FanReferenceIdentity, int?, int?, int?, string?, FactoryFanTable?, FanReferenceResolution> resolveReference,
        Func<byte, int, FactoryFanTable?>? getFactoryTable = null)
    {
        Family = family;
        ProfileId = profileId;
        Matches = matches;
        Layout = layout;
        Capabilities = capabilities;
        SupportsDirectEcVariantSelector = supportsDirectEcVariantSelector;
        ResolveReference = resolveReference;
        GetFactoryTable = getFactoryTable;
    }

    public FanFamilyId Family { get; }
    public string ProfileId { get; }
    public Func<FanReferenceIdentity?, bool> Matches { get; }
    public NativeFanTableLayout Layout { get; }
    public FanHardwareCapabilities Capabilities { get; }
    public bool SupportsDirectEcVariantSelector { get; }
    internal Func<FanReferenceIdentity, int?, int?, int?, string?, FactoryFanTable?, FanReferenceResolution> ResolveReference { get; }
    internal Func<byte, int, FactoryFanTable?>? GetFactoryTable { get; }
}

/// <summary>
/// Declarative descriptor for read-only/gated platforms whose fan tables reside in immutable ROM.
/// </summary>
internal sealed record GatedFanProfile(
    string ProfileId,
    Func<FanReferenceIdentity?, bool> MatchesModel,
    Func<FanReferenceIdentity, FanReferenceResolution> ResolveGated);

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
        resolveReference: FanReferenceResolver.ResolveNeo16S,
        getFactoryTable: (mode, variantBit) => FactoryFanReference.GetTable(mode, variantBit));

    public static FanHardwareProfile Macan { get; } = new(
        family: FanFamilyId.Macan,
        profileId: "Macan",
        matches: MacanFanReference.Matches,
        layout: NativeFanTableLayout.Macan,
        capabilities: FanHardwareCapabilities.Phn1673Ec108,
        supportsDirectEcVariantSelector: true,
        resolveReference: FanReferenceResolver.ResolveMacan,
        getFactoryTable: (mode, variantBit) =>
            MacanFanReference.GetFactoryTable(mode, variantBit)
            ?? MacanFanReference.GetFactoryTable(1, Math.Clamp(variantBit, 0, 3)));

    public static FanHardwareProfile Compass { get; } = new(
        family: FanFamilyId.Compass,
        profileId: "Compass",
        matches: CompassFanReference.Matches,
        layout: NativeFanTableLayout.Compass,
        capabilities: FanHardwareCapabilities.Phn1671Ec105,
        supportsDirectEcVariantSelector: false,
        resolveReference: (identity, _, _, _, _, _) => FanReferenceResolver.ResolveCompass(identity),
        getFactoryTable: (mode, _) => FactoryFanReference.CreateCompassTable(mode));

    public static FanHardwareProfile Discovery { get; } = new(
        family: FanFamilyId.Discovery,
        profileId: "Discovery",
        matches: DiscoveryFanReference.Matches,
        layout: NativeFanTableLayout.Discovery,
        capabilities: FanHardwareCapabilities.DiscoveryEc106,
        supportsDirectEcVariantSelector: true,
        resolveReference: FanReferenceResolver.ResolveDiscovery,
        getFactoryTable: DiscoveryFanReference.GetFactoryTable);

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

    public static FanHardwareProfile Etron { get; } = new(
        FanFamilyId.Etron, "Etron", EtronFanReference.Matches, NativeFanTableLayout.Etron,
        new FanHardwareCapabilities
        {
            Model = "Predator PH16-72", EcVersion = "1.05", DirectEcBoostSupported = true,
            FactoryCpuLeadInZero = true, FactoryGpuLeadInZero = true,
            Notes = "Direct EFN boost over the active factory table. No table writes."
        },
        supportsDirectEcVariantSelector: true,
        resolveReference: (identity, _, _, group, detail, _) => new(
            group is >= 0 and < 4, "PH16-72 ZGWB-E EC 1.05", group ?? 0,
            group is >= 0 and < 4 ? FanVariantSource.DirectEcXramSelector : FanVariantSource.None,
            identity, detail, supportsDirectEcVariantSelector: true, layout: NativeFanTableLayout.Etron,
            profile: Etron),
        getFactoryTable: EtronFanReference.GetFactoryTable);

    public static IReadOnlyList<FanHardwareProfile> AllProfiles { get; } =
    [
        Neo16S,
        Macan,
        Compass,
        Discovery,
        Zpc,
        Zpd,
        Etron
    ];

    // ROM-only systems have a separate headroom interface, never an editable stage table.
    public static bool SupportsRomBoost(FanReferenceIdentity? identity) =>
        !string.IsNullOrWhiteSpace(identity?.BoardProduct) &&
        ((Phn1672FanReference.Matches(identity) && identity.BiosVersion == Phn1672FanReference.VerifiedBiosVersion) ||
         (ClubmanFanReference.Matches(identity) &&
            identity.BiosVersion is ClubmanFanReference.VerifiedBiosVersion or ClubmanFanReference.LegacyBiosVersion));

    internal static IReadOnlyList<GatedFanProfile> GatedProfiles { get; } =
    [
        new("PHN16-72", Phn1672FanReference.MatchesModel, Phn1672FanReference.ResolveGated),
        new("PT314-51s", ClubmanFanReference.MatchesModel, ClubmanFanReference.ResolveGated)
    ];

    internal static FanReferenceResolution? TryResolveGated(FanReferenceIdentity identity)
    {
        for (int i = 0; i < GatedProfiles.Count; i++)
        {
            var gated = GatedProfiles[i];
            if (gated.MatchesModel(identity))
                return gated.ResolveGated(identity);
        }
        return null;
    }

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
