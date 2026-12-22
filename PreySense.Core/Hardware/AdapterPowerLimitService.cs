using System;
using System.Collections.Generic;
using System.Buffers.Binary;
using PreySense.Mode;

namespace PreySense.Core.Hardware;

public readonly record struct AdapterPowerPreset(byte Code, int Watts, bool IsExperimental = false);

public sealed record AdapterPowerLimitProfile(
    string ModelId,
    string PlatformName,
    string RegisterName,
    ulong PhysicalAddress,
    int FactoryDefaultWatts,
    string FactoryAdapterSpecSummary,
    bool IsLiveTested,
    IReadOnlyList<AdapterPowerPreset> Presets)
{
    public int? DetailedWarningWatts { get; init; }
    public string? DetailedWarningText { get; init; }

    public string FormatExperimentalWarning(int presetWatts) =>
        DetailedWarningText is not null && DetailedWarningWatts == presetWatts
            ? DetailedWarningText
            : $"Experimental: {ModelId} factory limit is {FactoryAdapterSpecSummary}. Selecting {presetWatts} W exceeds the stock adapter spec — use an appropriately rated OEM power adapter.";
}

public readonly record struct AdapterPowerLimitReadResult(
    bool Success,
    byte? RawCode,
    int? Watts,
    string Status);

public readonly record struct AdapterPowerLimitApplyResult(
    bool Success,
    int RequestedWatts,
    byte? RequestedCode,
    int? ReadbackWatts,
    byte? ReadbackCode,
    string Status)
{
    public bool RequiresRatedAdapterConfirmation { get; init; }
}

/// <summary>
/// Read-only EC ACTP descriptor. Nominal presets describe static firmware policy labels.
/// They are independent of writable presets and live apply/restore qualification.
/// </summary>
public sealed record ReadOnlyActpDiagnosticProfile(
    string ModelId,
    string PlatformName,
    string RegisterName,
    ulong EramBaseAddress,
    ulong ActpPhysicalAddress,
    ushort BootPolicyWattageXramAddress,
    ushort ChargerInputCurrentXramAddress,
    string Notes)
{
    public bool AllowWrites => false;
    public IReadOnlyList<AdapterPowerPreset> NominalPresets { get; init; } = [];
}

/// <summary>
/// Whether the ACTP/ProjectHook preset may be written right now.
/// Predator ACTP is inlet-independent; non-Predator ProjectHook still blocks USB-C-driven writes.
/// </summary>
public readonly record struct BarrelAdapterPresetApplicability(
    bool CanApply,
    PowerInletKind Inlet,
    string Reason);

/// <summary>
/// Reads and writes the EC adapter power-limit preset byte (Quanta ACTP or Compal ProjectHook)
/// via <see cref="IPhysicalMemoryByteAccess"/> on verified Predator and Nitro hardware.
/// Success means the EC accepted the preset byte (readback match). It does not prove the laptop
/// can electrically draw that wattage or that PSYS/CPU/GPU limits were raised.
/// </summary>
public sealed class AdapterPowerLimitService
{
    private static readonly object ActpWriteGate = new();
    private static readonly IReadOnlyList<AdapterPowerPreset> MacanPresets =
    [
        new(Preset230WCode, FactoryDefaultWatts, IsExperimental: false),
        new(Preset330WCode, Preset330WWatts, IsExperimental: false)
    ];

    private static readonly AdapterPowerLimitProfile MacanProfile = new(
        "PHN16-73", "Predator Quanta ACTP", "ACTP (0x6D)", ActpPhysicalAddress,
        Preset330WWatts, "330 W", true, MacanPresets);

    private static readonly AdapterPowerLimitProfile ZpcProfile = new(
        "PH16-73", "Predator ZPC ACTP", "ACTP (0x6D)", ActpPhysicalAddress, Preset330WWatts, "330 W", false,
        [new(Preset180WCode, Preset180WWatts), new(Preset230WCode, FactoryDefaultWatts), new(Preset330WCode, Preset330WWatts)]);
    private const byte ZpdFactoryActpCode = 0x0B;
    // ZPD 0x09 raises the charger InputCurrent word above the 0x0B factory value.
    private static readonly AdapterPowerLimitProfile ZpdProfile = new(
        "PH18-73", "Predator ZPD ACTP", "ACTP (0x6D)", ActpPhysicalAddress, 400, "400 W", false,
        [new(Preset180WCode, Preset180WWatts), new(Preset230WCode, FactoryDefaultWatts), new(ZpdFactoryActpCode, 400)]);
    private static readonly AdapterPowerLimitProfile ZgrjProfile = new(
        "PHN16-71", "Predator ZGRJ ACTP", "ACTP (0x6D)", QuantaNitroActpPhysicalAddress, FactoryDefaultWatts, "230 W", false,
        [new(Preset230WCode, FactoryDefaultWatts), new(Preset330WCode, Preset330WWatts, IsExperimental: true)]);
    private static readonly AdapterPowerLimitProfile DiscoveryProfile = new(
        "PH16-71", "Predator Discovery ACTP", "ACTP (0x6D)", QuantaNitroActpPhysicalAddress, Preset330WWatts, "330 W", true,
        [new(Preset180WCode, Preset180WWatts), new(Preset230WCode, FactoryDefaultWatts), new(Preset330WCode, Preset330WWatts)]);

    // Same ZGRB-E firmware and ERAM/ACTP mapping; physical apply/restore on PH18-71 remains unverified.
    private static readonly AdapterPowerLimitProfile EqsProfile = DiscoveryProfile with
    {
        ModelId = "PH18-71",
        PlatformName = "Predator EQS ACTP",
        IsLiveTested = false
    };

    private ulong? _resolvedAddress;
    private string _addressEvidence = string.Empty;

    /// <summary>ACPI DSDT ERAM SystemMemory address for Predator PHN16S-71 ACTP (base 0xFE800500 + offset 0x6D).</summary>
    public const ulong ActpPhysicalAddress = 0xFE80056DUL;

    /// <summary>Quanta 8051 EC MMIO address for Nitro ACTP (EC XDATA 0x056D / ACPI EC offset 0x6D).</summary>
    public const ulong QuantaNitroActpPhysicalAddress = 0xFE70856DUL;

    /// <summary>Compal EC MMIO address for Nitro ProjectHook (EC XRAM 0xF404 / ACPI EC offset 0x04).</summary>
    public const ulong CompalProjectHookPhysicalAddress = 0xFC7E0804UL;

    public const byte Preset135WQuantaCode = 0x02;
    public const byte Preset135WCompalCode = 0x06;
    public const byte Preset180WCode = 0x07;
    public const byte Preset230WCode = 0x08;
    public const byte Preset230WCompalCode = 0x0A;
    public const byte Preset330WCode = 0x09;

    public const int Preset135WWatts = 135;
    public const int Preset180WWatts = 180;
    public const int FactoryDefaultWatts = 230;
    public const int Preset330WWatts = 330;

    /// <summary>
    /// Canonical PHN16S-71 (ZBJ-KQ EC 1.08 B1:F8C7..F958) ACTP code-to-wattage decoder.
    /// </summary>
    public static int? DecodePhn16s71ActpWatts(byte actp) => actp switch
    {
        0x00 => 65,
        0x01 => 90,
        0x02 => 135,
        0x03 => 65,
        0x04 => 45,
        0x05 => 280,
        0x06 => 100,
        0x07 => 180,
        0x08 => 230,
        0x09 => 330,
        0x0A => 140,
        0x0B => 400,
        0x0C => 65,
        _ => null
    };

    public static IReadOnlyList<AdapterPowerPreset> SupportedPresets { get; } =
    [
        new(Preset180WCode, Preset180WWatts, IsExperimental: false),
        new(Preset230WCode, FactoryDefaultWatts, IsExperimental: false),
        new(Preset330WCode, Preset330WWatts, IsExperimental: true)
    ];

    public static IReadOnlyList<AdapterPowerPreset> QuantaNitroPresets { get; } =
    [
        new(Preset135WQuantaCode, Preset135WWatts, IsExperimental: false),
        new(Preset180WCode, Preset180WWatts, IsExperimental: true),
        new(Preset230WCode, FactoryDefaultWatts, IsExperimental: true)
    ];

    public static IReadOnlyList<AdapterPowerPreset> CompalProjectHookPresets { get; } =
    [
        new(Preset135WCompalCode, Preset135WWatts, IsExperimental: false),
        new(Preset230WCompalCode, FactoryDefaultWatts, IsExperimental: true)
    ];

    public static IReadOnlyList<AdapterPowerLimitProfile> SupportedProfiles { get; } =
    [
        // Verified on Predator PHN16S-71 (FTYPE_ARX, BIOS V1.28, ERAM ACTP at 0xFE80056D).
        new("PHN16S-71", "Predator Quanta ACTP", "ACTP (0x6D)", ActpPhysicalAddress, FactoryDefaultWatts, "230 W (19.5 V, 11.8 A)", true, SupportedPresets)
        {
            DetailedWarningWatts = Preset330WWatts,
            DetailedWarningText = "Experimental: PHN16S-71 factory adapter specification is 230 W (19.5 V, 11.8 A). Selecting 330 W (~16.9 A) exceeds the factory power supply rating and has not been validated under sustained load."
        },

        // Live-tested Quanta Nitro ACTP models (EC XDATA 0x056D / MMIO 0xFE70856D).
        new("ANV15-41", "Nitro Quanta ACTP", "ACTP (0x6D)", QuantaNitroActpPhysicalAddress, Preset135WWatts, "135 W", true, QuantaNitroPresets),
        new("ANV15-51", "Nitro Quanta ACTP", "ACTP (0x6D)", QuantaNitroActpPhysicalAddress, Preset135WWatts, "135 W", true, QuantaNitroPresets),
        new("ANV15-52", "Nitro Quanta ACTP", "ACTP (0x6D)", QuantaNitroActpPhysicalAddress, Preset135WWatts, "135 W", true, QuantaNitroPresets),

        // Statically confirmed Quanta Nitro ACTP models (awaiting live confirmation).
        new("ANV15-42", "Nitro Quanta ACTP", "ACTP (0x6D)", QuantaNitroActpPhysicalAddress, Preset135WWatts, "135 W", false, QuantaNitroPresets),
        new("ANV15-A31", "Nitro Quanta ACTP", "ACTP (0x6D)", QuantaNitroActpPhysicalAddress, Preset135WWatts, "135 W", false, QuantaNitroPresets),
        new("ANV16S-41", "Nitro Quanta ACTP", "ACTP (0x6D)", QuantaNitroActpPhysicalAddress, Preset135WWatts, "135 W", false, QuantaNitroPresets),
        new("ANV16S-61", "Nitro Quanta ACTP", "ACTP (0x6D)", QuantaNitroActpPhysicalAddress, Preset135WWatts, "135 W", false, QuantaNitroPresets),
        new("ANV16-72", "Nitro Quanta ACTP", "ACTP (0x6D)", QuantaNitroActpPhysicalAddress, Preset135WWatts, "135 W", false, QuantaNitroPresets),

        // Compal ProjectHook Nitro models (EC XRAM 0xF404 / MMIO 0xFC7E0804).
        new("ANV16-41", "Nitro Compal ProjectHook", "ProjectHook (0x04)", CompalProjectHookPhysicalAddress, Preset135WWatts, "135 W", true, CompalProjectHookPresets),
        new("ANV16-61", "Nitro Compal ProjectHook", "ProjectHook (0x04)", CompalProjectHookPhysicalAddress, Preset135WWatts, "135 W", false, CompalProjectHookPresets)
    ];

    internal static readonly ReadOnlyActpDiagnosticProfile MacanActpProfile = new(
        "PHN16-73", "Predator Macan_ARX EC 1.08", "ACTP (0x6D)", AcerEramRegion.Phn16s71Base,
        ActpPhysicalAddress, 0x012E, 0x05DE, "330 W factory barrel baseline; experimental 230 W validation only.")
    {
        NominalPresets = [new(Preset230WCode, FactoryDefaultWatts), new(Preset330WCode, Preset330WWatts)]
    };

    public static IReadOnlyList<ReadOnlyActpDiagnosticProfile> ReadOnlyDiagnosticProfiles { get; } =
    [
        // ZPC EC 1.05 uses the 330 W nominal default. Runtime apply and restoration need physical validation.
        new(
            ModelId: "PH16-73",
            PlatformName: "Predator ZPC EC (Emira_ARX)",
            RegisterName: "ACTP (0x6D)",
            EramBaseAddress: AcerEramRegion.Phn16s71Base,
            ActpPhysicalAddress: ActpPhysicalAddress,
            BootPolicyWattageXramAddress: 0x012E,
            ChargerInputCurrentXramAddress: 0x05DE,
            Notes: "ACTP nominal labels are decoded from ZPC EC 1.05. Live preset application and restoration remain unverified.")
        {
            NominalPresets =
            [
                new(Preset180WCode, Preset180WWatts, IsExperimental: true),
                new(Preset230WCode, FactoryDefaultWatts, IsExperimental: true),
                new(Preset330WCode, Preset330WWatts, IsExperimental: true)
            ]
        },
        new(
            ModelId: "PH18-73",
            PlatformName: "Predator ZPD EC (Vantage_ARX)",
            RegisterName: "ACTP (0x6D)",
            EramBaseAddress: AcerEramRegion.Phn16s71Base,
            ActpPhysicalAddress: ActpPhysicalAddress,
            BootPolicyWattageXramAddress: 0x012E,
            ChargerInputCurrentXramAddress: 0x05DE,
            Notes: "ZPD EC 1.09 boots with code 0x0B. The nominal labels and charger input-current requests are distinct.")
        {
            NominalPresets =
            [
                new(0x07, 180), new(0x08, 230), new(0x09, 330), new(0x0A, 140), new(0x0B, 400)
            ]
        },
        // Both captured Compass DSDTs define ACTP in this ERAM window.
        new(
            ModelId: "PHN16-71",
            PlatformName: "Predator ZGRJ EC (Compass_RTX)",
            RegisterName: "ACTP (0x6D)",
            EramBaseAddress: AcerEramRegion.Phn1671Base,
            ActpPhysicalAddress: AcerEramRegion.Phn1671Base + AcerEramRegion.ActpOffset,
            BootPolicyWattageXramAddress: 0x012E,
            ChargerInputCurrentXramAddress: 0x05DE,
            Notes: "ZGRJ EC 1.05 initializes ACTP to 0x08. Live preset application and restoration remain unverified.")
        {
            NominalPresets =
            [
                new(Preset230WCode, FactoryDefaultWatts, IsExperimental: true),
                new(Preset330WCode, Preset330WWatts, IsExperimental: true)
            ]
        }
    ];

    private readonly Func<IPhysicalMemoryByteAccess?> _memoryProvider;
    private readonly Func<string> _productNameProvider;

    public AdapterPowerLimitService()
        : this(() => CpuDriverRuntime.Backend, () => AcerModel.ProductName)
    {
    }

    public AdapterPowerLimitService(
        IPhysicalMemoryByteAccess? memory,
        string? productName = null)
        : this(() => memory, () => productName ?? AcerModel.ProductName)
    {
    }

    public AdapterPowerLimitService(
        Func<IPhysicalMemoryByteAccess?> memoryProvider,
        Func<string> productNameProvider)
    {
        _memoryProvider = memoryProvider ?? throw new ArgumentNullException(nameof(memoryProvider));
        _productNameProvider = productNameProvider ?? throw new ArgumentNullException(nameof(productNameProvider));
    }

    private readonly Func<FanReferenceIdentity?>? _getIdentity;

    public AdapterPowerLimitService(Func<FanReferenceIdentity?> getIdentity)
        : this(() => CpuDriverRuntime.Backend, () => AcerModel.ProductName, getIdentity)
    {
    }

    internal AdapterPowerLimitService(Func<IPhysicalMemoryByteAccess?> memoryProvider,
        Func<string> productNameProvider, Func<FanReferenceIdentity?> getIdentity)
        : this(memoryProvider, productNameProvider)
    {
        _getIdentity = getIdentity ?? throw new ArgumentNullException(nameof(getIdentity));
    }

    private sealed record IdentityGatedActpProfile(
        AdapterPowerLimitProfile Profile,
        Func<FanReferenceIdentity?, bool> MatchesIdentity);

    private static readonly IReadOnlyList<IdentityGatedActpProfile> IdentityGatedProfiles =
    [
        new(MacanProfile, MacanFanReference.Matches),
        new(ZpcProfile, ZpcFanReference.Matches),
        new(ZpdProfile, ZpdFanReference.Matches),
        new(ZgrjProfile, CompassFanReference.Matches),
        new(DiscoveryProfile, id => DiscoveryFanReference.Matches(id) && id?.Model is string m && MatchesModelToken(m, DiscoveryProfile.ModelId)),
        new(EqsProfile, id => DiscoveryFanReference.Matches(id) && id?.Model is string m && MatchesModelToken(m, EqsProfile.ModelId))
    ];

    public AdapterPowerLimitProfile? CurrentProfile
    {
        get
        {
            string model = _productNameProvider();
            if (TryGetProfile(model, out var profile))
                return profile.ModelId != "PHN16S-71" || _getIdentity is null ||
                    FanReferenceResolver.MatchesPhn16s71(_getIdentity()) ? profile : null;

            var identity = _getIdentity?.Invoke();
            for (int i = 0; i < IdentityGatedProfiles.Count; i++)
            {
                var entry = IdentityGatedProfiles[i];
                if (MatchesModelToken(model, entry.Profile.ModelId) && entry.MatchesIdentity(identity))
                    return entry.Profile;
            }
            return null;
        }
    }

    /// <summary>
    /// True when the product name matches a known ACTP/ProjectHook family token, even if
    /// fan-reference identity has not yet qualified <see cref="CurrentProfile"/>.
    /// Used so startup probes do not permanently cache a transient identity miss as unsupported.
    /// </summary>
    public bool IsKnownActpModelCandidate
    {
        get
        {
            string model = _productNameProvider();
            if (string.IsNullOrWhiteSpace(model))
                return false;
            if (TryGetProfile(model, out _))
                return true;
            for (int i = 0; i < IdentityGatedProfiles.Count; i++)
            {
                if (MatchesModelToken(model, IdentityGatedProfiles[i].Profile.ModelId))
                    return true;
            }
            return false;
        }
    }

    public IReadOnlyList<AdapterPowerPreset> GetSupportedPresets() =>
        CurrentProfile?.Presets ?? SupportedPresets;

    public int GetFactoryDefaultWatts() =>
        CurrentProfile?.FactoryDefaultWatts ?? FactoryDefaultWatts;

    public static bool TryGetProfile(string? productName, out AdapterPowerLimitProfile profile)
    {
        string name = productName ?? AcerModel.ProductName;
        if (!string.IsNullOrWhiteSpace(name))
        {
            foreach (var candidate in SupportedProfiles)
            {
                if (MatchesModelToken(name, candidate.ModelId))
                {
                    profile = candidate;
                    return true;
                }
            }
        }

        profile = null!;
        return false;
    }

    internal static bool MatchesModelToken(string productName, string modelId)
    {
        int idx = productName.IndexOf(modelId, StringComparison.OrdinalIgnoreCase);
        while (idx >= 0)
        {
            bool leftOk = idx == 0 || !char.IsLetterOrDigit(productName[idx - 1]);
            int afterIdx = idx + modelId.Length;
            bool rightOk = afterIdx == productName.Length || !char.IsLetterOrDigit(productName[afterIdx]);
            if (leftOk && rightOk)
                return true;

            idx = productName.IndexOf(modelId, idx + 1, StringComparison.OrdinalIgnoreCase);
        }

        return false;
    }

    public static bool TryGetReadOnlyDiagnosticProfile(string? productName, out ReadOnlyActpDiagnosticProfile profile)
    {
        string name = productName ?? AcerModel.ProductName;
        if (!string.IsNullOrWhiteSpace(name))
        {
            foreach (var candidate in ReadOnlyDiagnosticProfiles)
            {
                if (MatchesModelToken(name, candidate.ModelId))
                {
                    profile = candidate;
                    return true;
                }
            }
        }

        profile = null!;
        return false;
    }

    public static bool HasVerifiedQuantaActpDecode(string? productName) =>
        TryGetProfile(productName, out var profile) &&
        profile.PlatformName.Contains("Quanta ACTP", StringComparison.OrdinalIgnoreCase);

    public static bool IsSupportedHardware(string? productName = null) =>
        TryGetProfile(productName, out _);

    public static bool TryEncodeWatts(int watts, out byte code) =>
        TryEncodeWatts(SupportedPresets, watts, out code);

    public static bool TryEncodeWatts(IReadOnlyList<AdapterPowerPreset> presets, int watts, out byte code)
    {
        foreach (var preset in presets)
        {
            if (preset.Watts == watts)
            {
                code = preset.Code;
                return true;
            }
        }

        code = 0;
        return false;
    }

    public static bool TryDecodeCode(byte code, out int watts) =>
        TryDecodeCode(SupportedPresets, code, out watts);

    public static bool TryDecodeCode(IReadOnlyList<AdapterPowerPreset> presets, byte code, out int watts)
    {
        foreach (var preset in presets)
        {
            if (preset.Code == code)
            {
                watts = preset.Watts;
                return true;
            }
        }

        watts = 0;
        return false;
    }

    public static bool IsSupportedWatts(int watts) => TryEncodeWatts(watts, out _);

    public static bool IsSupportedWatts(IReadOnlyList<AdapterPowerPreset> presets, int watts) =>
        TryEncodeWatts(presets, watts, out _);

    public static bool IsSupportedCode(byte code) => TryDecodeCode(code, out _);

    public static int PresetIndexToWatts(int index) =>
        PresetIndexToWatts(SupportedPresets, index);

    public static int PresetIndexToWatts(IReadOnlyList<AdapterPowerPreset> presets, int index)
    {
        if ((uint)index >= (uint)presets.Count)
            throw new ArgumentOutOfRangeException(nameof(index), index, $"Preset index must be between 0 and {presets.Count - 1}.");

        return presets[index].Watts;
    }

    public static int WattsToPresetIndex(int watts) =>
        WattsToPresetIndex(SupportedPresets, watts);

    public static int WattsToPresetIndex(IReadOnlyList<AdapterPowerPreset> presets, int watts)
    {
        for (int i = 0; i < presets.Count; i++)
        {
            if (presets[i].Watts == watts)
                return i;
        }

        throw new ArgumentOutOfRangeException(nameof(watts), watts, "Unsupported adapter power preset wattage.");
    }

    public bool CheckCapability(out string status)
    {
        string productName = _productNameProvider();
        if (CurrentProfile is not { } profile)
        {
            status = string.IsNullOrWhiteSpace(productName)
                ? "Unsupported hardware model (no verified ACTP or ProjectHook EC profile)."
                : $"Unsupported hardware model '{productName}' (no verified ACTP or ProjectHook EC profile).";
            return false;
        }

        if (_memoryProvider() is null)
        {
            status = CpuDriverRuntime.Status;
            return false;
        }

        string readiness = ReferenceEquals(profile, ZpdProfile)
            ? "Ready (firmware-qualified barrel presets with charger staging verification)."
            : profile.IsLiveTested
            ? "Ready (EC preset register control; electrical draw / PSYS enforcement not verified)."
            : $"Ready ({profile.ModelId} {profile.PlatformName} — statically matched; live hardware validation pending). EC preset register only.";

        if (TryResolveRegisterAddress(out ulong address, out string evidence))
            status = $"{readiness} Address 0x{address:X8} ({evidence}).";
        else
        {
            status = evidence;
            return false;
        }
        return true;
    }

    /// <summary>
    /// Resolves the physical ACTP/ProjectHook address for the active profile.
    /// Quanta ACTP families prefer DSDT ERAM discovery + Predator signature when available.
    /// </summary>
    public bool TryResolveRegisterAddress(out ulong address, out string evidence)
    {
        if (_resolvedAddress is ulong cached && CurrentProfile is { } cachedProfile &&
            _memoryProvider() is { } cachedMemory &&
            cachedMemory.ReadPhysicalByte(cached, out byte cachedCode) &&
            TryDecodeProfileOrFirmwareCode(cachedProfile, cachedCode, out _))
        {
            address = cached;
            evidence = _addressEvidence;
            return true;
        }

        if (CurrentProfile is not { } profile)
        {
            address = 0;
            evidence = "No adapter profile.";
            return false;
        }

        var memory = _memoryProvider();
        if (memory is null)
        {
            address = 0;
            evidence = "Driver memory backend unavailable.";
            return false;
        }

        if (UsesChargerStaging(profile))
        {
            if (!AcerEramRegion.TryResolveVerified(memory, profile.ModelId, out ulong eram, out evidence) ||
                eram + AcerEramRegion.ActpOffset != profile.PhysicalAddress)
            {
                address = 0;
                evidence = "ACTP address does not match the qualified Predator ERAM window.";
                return false;
            }

            address = profile.PhysicalAddress;
            if (!memory.ReadPhysicalByte(address, out byte predatorCode) ||
                !TryDecodeProfileOrFirmwareCode(profile, predatorCode, out _))
            {
                address = 0;
                evidence = "ACTP register did not return a qualified firmware code.";
                return false;
            }
            _resolvedAddress = address;
            _addressEvidence = evidence;
            return true;
        }

        address = profile.PhysicalAddress;
        evidence = $"Profile {profile.ModelId} catalog address 0x{address:X8}";

        if (profile.PlatformName.Contains("Quanta ACTP", StringComparison.OrdinalIgnoreCase) &&
            AcerEramRegion.TryResolveActpAddress(memory, out ulong discovered, out string discEvidence) &&
            memory.ReadPhysicalByte(discovered, out byte discCode) &&
            TryDecodeProfileOrFirmwareCode(profile, discCode, out _))
        {
            address = discovered;
            evidence = discEvidence;
        }
        else if (!memory.ReadPhysicalByte(address, out byte code) ||
                 !TryDecodeProfileOrFirmwareCode(profile, code, out _))
        {
            evidence = $"{evidence}; register semantics not confirmed on read";
            address = 0;
            return false;
        }

        _resolvedAddress = address;
        _addressEvidence = evidence;
        return true;
    }

    public AdapterPowerLimitReadResult ReadPreset()
    {
        if (!CheckCapability(out string capabilityStatus))
            return new(false, null, null, capabilityStatus);

        var profile = CurrentProfile!;
        var memory = _memoryProvider()!;
        if (!TryResolveRegisterAddress(out ulong address, out string evidence))
            return new(false, null, null, evidence);

        if (!memory.ReadPhysicalByte(address, out byte code))
            return new(false, null, null, $"Could not read {profile.RegisterName} register at 0x{address:X8} ({evidence}).");

        if (TryDecodeProfileOrFirmwareCode(profile, code, out int watts))
            return new(true, code, watts, $"Read {watts} W (0x{code:X2}) at 0x{address:X8}. EC preset accepted; not an electrical-draw measurement.");

        return new(false, code, null, $"Unrecognized {profile.RegisterName} preset code 0x{code:X2} at 0x{address:X8}.");
    }

    private static bool TryDecodeProfileOrFirmwareCode(AdapterPowerLimitProfile profile, byte code, out int watts)
    {
        if (TryDecodeCode(profile.Presets, code, out watts))
            return true;

        // Quanta ACTP firmware enum (shared Predator/Nitro Quanta family table).
        if (profile.PlatformName.Contains("Quanta ACTP", StringComparison.OrdinalIgnoreCase)
            && DecodePhn16s71ActpWatts(code) is int firmwareWatts)
        {
            watts = firmwareWatts;
            return true;
        }

        watts = 0;
        return false;
    }

    /// <summary>
    /// Predator ACTP writes require a verified writable profile and remain allowed on battery,
    /// USB-C or barrel. Non-Predator ProjectHook still refuses USB-C-driven writes.
    /// Inlet changes leave the configured preference intact.
    /// </summary>
    public BarrelAdapterPresetApplicability GetBarrelPresetApplicability()
    {
        var memory = _memoryProvider();
        string model = _productNameProvider();
        EcPowerInletTelemetry inlet = default;
        bool hasInlet = memory is not null &&
            EcDiagnosticsReader.TryReadPowerInletTelemetry(memory, model, out inlet) &&
            inlet.Supported;

        if (CurrentProfile is not { } profile)
        {
            PowerInletKind observedInlet = hasInlet ? inlet.Inlet : PowerInletKind.Unknown;
            if (TryGetReadOnlyDiagnosticProfile(model, out var roProfile))
            {
                return new(false, observedInlet,
                    $"Read-only {roProfile.PlatformName} ACTP diagnostics only; no verified writable ACTP profile.");
            }

            return new(false, observedInlet,
                "No verified writable ACTP / ProjectHook profile for this model.");
        }

        return EvaluateBarrelPresetApplicability(profile, hasInlet ? inlet : null);
    }

    public static BarrelAdapterPresetApplicability EvaluateBarrelPresetApplicability(
        AdapterPowerLimitProfile? profile, EcPowerInletTelemetry? telemetry)
    {
        PowerInletKind inletKind = telemetry is { Supported: true } current ? current.Inlet : PowerInletKind.Unknown;
        if (profile is null)
            return new(false, inletKind, "No verified writable ACTP / ProjectHook profile for this model.");

        if (ReferenceEquals(profile, ZpdProfile))
        {
            bool verifiedBarrel = inletKind == PowerInletKind.Barrel && telemetry?.SourceMirrorMatches == true;
            return new(verifiedBarrel, inletKind, verifiedBarrel
                ? "Verify the current ZPD barrel ACTP code and charger staging."
                : "This adapter preset requires a verified barrel power connection.");
        }

        if (IsPredatorActp(profile))
        {
            if (telemetry?.SourceMirrorMatches != true)
                return new(true, PowerInletKind.Unknown,
                    "Verified inlet unavailable. Verify the ACTP register directly.");

            return new(true, inletKind, inletKind == PowerInletKind.Barrel
                ? "Verify the ACTP register and applicable barrel charger staging."
                : "Verify the ACTP register. The barrel charger path is inactive.");
        }

        if (telemetry is not { Supported: true } inlet)
        {
            return new(true, PowerInletKind.Unknown,
                "EC USB-C inlet telemetry unavailable; barrel ACTP writes follow existing capability checks only.");
        }

        if (inlet.Inlet == PowerInletKind.UsbCPd)
        {
            string contract = inlet.Contract.IsValid && inlet.Contract.NegotiatedWatts is int w
                ? $"{w} W contract"
                : "USB-C active";
            return new(false, inlet.Inlet,
                $"Barrel adapter preset (ACTP) is not applied while USB-C PD is the active power source ({contract}). Configured barrel preference is preserved for when barrel power returns.");
        }

        return new(true, inlet.Inlet, "Barrel adapter preset may be applied.");
    }

    /// <summary>
    /// Applies a configured ACTP preference when the current profile allows writes.
    /// Used for startup and resume; never clears caller config. Matching live presets are a no-op.
    /// </summary>
    public AdapterPowerLimitApplyResult TryReconcileConfiguredBarrelPreset(int configuredWatts) =>
        TryReconcileConfiguredBarrelPreset(configuredWatts, ratedAdapterConfirmed: false);

    /// <summary>
    /// Applies a configured ACTP preference when the current profile allows writes, honoring
    /// persisted user confirmation when <paramref name="ratedAdapterConfirmed"/> is true.
    /// </summary>
    public AdapterPowerLimitApplyResult TryReconcileConfiguredBarrelPreset(int configuredWatts, bool ratedAdapterConfirmed)
    {
        var applicability = GetBarrelPresetApplicability();
        if (!applicability.CanApply)
        {
            TryEncodeWatts(GetSupportedPresets(), configuredWatts, out byte blockedCode);
            return new(false, configuredWatts, blockedCode == 0 ? null : blockedCode, null, null, applicability.Reason);
        }

        return ApplyPreset(configuredWatts, ratedAdapterConfirmed);
    }

    public AdapterPowerLimitApplyResult ApplyPreset(int watts, bool ratedAdapterConfirmed = false)
    {
        lock (ActpWriteGate)
            return ApplyPresetUnsafe(watts, ratedAdapterConfirmed);
    }

    private AdapterPowerLimitApplyResult ApplyPresetUnsafe(int watts, bool ratedAdapterConfirmed)
    {
        if (!CheckCapability(out string capabilityStatus))
        {
            TryEncodeWatts(GetSupportedPresets(), watts, out byte maybeCode);
            return new(false, watts, maybeCode == 0 ? null : maybeCode, null, null, capabilityStatus);
        }

        var applicability = GetBarrelPresetApplicability();
        if (!applicability.CanApply)
        {
            TryEncodeWatts(GetSupportedPresets(), watts, out byte blockedCode);
            return new(false, watts, blockedCode == 0 ? null : blockedCode, null, null, applicability.Reason);
        }

        var profile = CurrentProfile!;
        if (!TryEncodeWatts(profile.Presets, watts, out byte requestedCode))
        {
            string supported = string.Join(", ", FormatSupportedWatts(profile.Presets));
            return new(false, watts, null, null, null,
                $"Unsupported adapter preset for {profile.ModelId}. Supported values: {supported}.");
        }

        var memory = _memoryProvider()!;
        if (!TryResolveRegisterAddress(out ulong address, out string evidence))
            return new(false, watts, requestedCode, null, null, evidence);

        if (!memory.ReadPhysicalByte(address, out byte beforeCode))
        {
            return new(false, watts, requestedCode, null, null,
                $"Could not verify {profile.RegisterName} register at 0x{address:X8} before writing ({evidence}).");
        }

        if (!TryDecodeProfileOrFirmwareCode(profile, beforeCode, out int beforeWatts))
        {
            return new(false, watts, requestedCode, null, beforeCode,
                $"Safety abort: {profile.RegisterName} at 0x{address:X8} returned unexpected value 0x{beforeCode:X2}. Writable address alone is not treated as compatible.");
        }

        if (beforeCode == requestedCode && !ReferenceEquals(profile, ZpdProfile))
            return new(true, watts, requestedCode, beforeWatts, beforeCode,
                $"EC already reports the configured {watts} W preset.");

        if (!ratedAdapterConfirmed && (watts > beforeWatts || watts > profile.FactoryDefaultWatts) &&
            IsPredatorActp(profile))
            return new(false, watts, requestedCode, beforeWatts, beforeCode,
                "Confirm the connected adapter is rated for the higher nominal preset before applying it.")
            {
                RequiresRatedAdapterConfirmation = true
            };

        if (IsPredatorActp(profile) && memory is PreySenseDriverBackend backend)
            return ApplyPredatorPreset(profile, backend, address, watts, beforeCode, requestedCode);
        if (UsesChargerStaging(profile))
            return new(false, watts, requestedCode, beforeWatts, beforeCode, "ACTP requires the qualified ITE controller.");

        if (!memory.WritePhysicalByte(address, requestedCode))
            return new(false, watts, requestedCode, beforeWatts, beforeCode,
                $"Could not write {profile.RegisterName} register 0x{address:X8}.");

        if (!memory.ReadPhysicalByte(address, out byte readbackCode))
            return new(false, watts, requestedCode, null, null,
                $"Wrote {watts} W (0x{requestedCode:X2}), but readback failed.");

        int? readbackWatts = TryDecodeCode(profile.Presets, readbackCode, out int decodedWatts) ? decodedWatts : null;
        if (readbackCode != requestedCode)
        {
            string actual = readbackWatts.HasValue
                ? $"{readbackWatts.Value} W (0x{readbackCode:X2})"
                : $"0x{readbackCode:X2}";
            return new(false, watts, requestedCode, readbackWatts, readbackCode,
                $"{profile.RegisterName} readback mismatch: requested {watts} W (0x{requestedCode:X2}), got {actual}.");
        }

        return new(true, watts, requestedCode, readbackWatts, readbackCode,
            $"EC accepted {watts} W preset (0x{requestedCode:X2}) at 0x{address:X8}. This confirms register write/readback only — not sustained electrical input power or PSYS/CPU/GPU limit changes.");
    }

    private static bool UsesChargerStaging(AdapterPowerLimitProfile profile) =>
        ReferenceEquals(profile, MacanProfile) || ReferenceEquals(profile, ZpcProfile) || ReferenceEquals(profile, ZpdProfile) ||
        ReferenceEquals(profile, ZgrjProfile) || IsDiscoveryActp(profile);

    private static bool IsDiscoveryActp(AdapterPowerLimitProfile profile) =>
        ReferenceEquals(profile, DiscoveryProfile) || ReferenceEquals(profile, EqsProfile);

    private static bool IsPredatorActp(AdapterPowerLimitProfile profile) =>
        UsesChargerStaging(profile) || profile.ModelId == "PHN16S-71";

    private AdapterPowerLimitApplyResult ApplyPredatorPreset(AdapterPowerLimitProfile profile,
        PreySenseDriverBackend backend, ulong address, int watts, byte baseline, byte requested)
    {
        if (!backend.TryReadIteEcChipId(out ushort chipId, out _, out _) || chipId != 0x5570)
            return new(false, watts, requested, null, baseline, "ACTP requires the qualified ITE controller.");

        var inlet = GetBarrelPresetApplicability();
        bool zpd = ReferenceEquals(profile, ZpdProfile);
        if (!inlet.CanApply || !TryUseBarrelStaging(out bool verifyStaging) ||
            !backend.ReadPhysicalByte(address, out byte before) || before != baseline ||
            (zpd && !MatchesLivePolicy(baseline)))
            return new(false, watts, requested, null, baseline, "ACTP baseline or active charger policy could not be verified.");

        if (baseline == requested)
            return new(true, watts, requested, watts, requested, "The ZPD barrel ACTP code and charger staging already match.");

        bool written = backend.WritePhysicalByte(address, requested);
        if (written && WaitForPolicy(requested))
            return new(true, watts, requested, watts, requested, verifyStaging
                ? "EC accepted the preset and verified barrel charger staging."
                : "EC accepted the preset. Barrel charger staging was inactive.");

        bool restored = MatchesLivePolicy(baseline) ||
            (HasSameInlet() && backend.ReadPhysicalByte(address, out byte observed) && observed == requested &&
             backend.WritePhysicalByte(address, baseline) && WaitForPolicy(baseline));
        return new(false, watts, requested, null, restored ? baseline : null,
            restored ? "ACTP verification failed. Verified the original preset." :
                "ACTP verification failed and the original preset could not be verified.");

        bool HasSameInlet() => GetBarrelPresetApplicability() is { CanApply: true } current && current.Inlet == inlet.Inlet;

        bool TryUseBarrelStaging(out bool active)
        {
            active = inlet.Inlet == PowerInletKind.Barrel;
            if (!active || (!ReferenceEquals(profile, ZgrjProfile) && !IsDiscoveryActp(profile)))
                return true;
            if (!backend.TryReadIteEcXramByte(0x1604, out byte chargerGate, out _) ||
                !backend.TryReadIteEcXramByte(0x0540, out byte policyGate, out _))
                return false;
            active = (chargerGate & policyGate & 1) != 0;
            return true;
        }

        bool WaitForPolicy(byte code)
        {
            int consecutiveMatches = 0;
            for (int attempt = 0; attempt < 8; attempt++)
            {
                consecutiveMatches = MatchesLivePolicy(code) ? consecutiveMatches + 1 : 0;
                if (consecutiveMatches >= (zpd ? 2 : 1))
                    return true;
                if (!HasSameInlet())
                    return false;
                System.Threading.Thread.Sleep(50);
            }
            return false;
        }

        bool MatchesLivePolicy(byte code)
        {
            if (!backend.ReadPhysicalByte(address, out byte live) || live != code ||
                !HasSameInlet() || !TryUseBarrelStaging(out bool active) || active != verifyStaging)
                return false;

            if (!verifyStaging)
                return true;

            int? expected = GetQualifiedChargerStaging(profile, code);
            byte[] staging = new byte[2];
            return expected.HasValue && backend.TryReadIteEcXramBytes(0x05DE, staging, out _) &&
                BinaryPrimitives.ReadUInt16LittleEndian(staging) == expected &&
                backend.ReadPhysicalByte(address, out live) && live == code && (!zpd || HasSameInlet());
        }
    }

    internal static int? GetQualifiedChargerStaging(AdapterPowerLimitProfile profile, byte code) => code switch
    {
        ZpdFactoryActpCode when ReferenceEquals(profile, ZpdProfile) => 5760,
        not (Preset180WCode or Preset230WCode) when ReferenceEquals(profile, ZpdProfile) => null,
        Preset230WCode when ReferenceEquals(profile, ZgrjProfile) => 5760,
        0x09 or 0x0A when profile.ModelId == "PHN16S-71" => 8064,
        _ => GetZpcChargerStaging(code)
    };

    internal sealed record ZpcActpJournal(byte BaselineCode, byte RequestedCode);

    internal sealed record ZpcActpProbeResult(bool Applied, bool Restored, string Status, bool WriteAttempted = false);

    internal static ZpcActpProbeResult ProbeZpcActp(
        IPhysicalMemoryByteAccess memory,
        int watts,
        Func<ReadOnlyActpDiagnosticSnapshot?> read,
        Action<ZpcActpJournal> saveJournal,
        Action wait, ReadOnlyActpDiagnosticProfile? descriptor = null) =>
        ExecuteZpcActpDownshift(memory, watts, read, saveJournal, wait, keepApplied: false, descriptor);

    internal static ZpcActpProbeResult ApplyZpcActpDownshift(
        IPhysicalMemoryByteAccess memory,
        int watts,
        Func<ReadOnlyActpDiagnosticSnapshot?> read,
        Action<ZpcActpJournal> saveJournal,
        Action wait) => ExecuteZpcActpDownshift(memory, watts, read, saveJournal, wait, keepApplied: true);

    private static ZpcActpProbeResult ExecuteZpcActpDownshift(
        IPhysicalMemoryByteAccess memory,
        int watts,
        Func<ReadOnlyActpDiagnosticSnapshot?> read,
        Action<ZpcActpJournal> saveJournal,
        Action wait,
        bool keepApplied, ReadOnlyActpDiagnosticProfile? descriptor = null)
    {
        if ((descriptor is null && !TryGetReadOnlyDiagnosticProfile("PH16-73", out descriptor)) ||
            !TryEncodeWatts(descriptor.NominalPresets, watts, out byte requested) ||
            !IsZpcDownshiftCode(requested))
            return new(false, false, "Choose a lower nominal preset of 180 or 230 W.");

        var baseline = read();
        if (!IsZpcFactoryBarrelBaseline(baseline, descriptor.ModelId))
            return new(false, false, "Requires matching barrel-inlet indicators and the factory 0x09/8064/330 W policy baseline.");

        var journal = new ZpcActpJournal(Preset330WCode, requested);
        saveJournal(journal);

        bool applied = false;
        bool writeAttempted = false;
        ZpcActpProbeResult restoration;
        try
        {
            if (!IsZpcFactoryBarrelBaseline(read(), descriptor.ModelId) ||
                !memory.ReadPhysicalByte(ActpPhysicalAddress, out byte code) || code != Preset330WCode)
                return new(false, false, "The baseline changed before the ACTP write.");

            writeAttempted = true;
            bool reportedSuccess = memory.WritePhysicalByte(ActpPhysicalAddress, requested);
            applied = reportedSuccess && VerifyZpcActpStaging(read, requested, wait, descriptor.ModelId);
        }
        finally
        {
            if (applied && keepApplied)
                restoration = new(false, false, "Lower preset left active with its recovery journal.");
            else if (writeAttempted)
                restoration = RecoverZpcActp(memory, journal, read, wait, descriptor);
            else
                restoration = new(false, false, "No ACTP write was attempted.");
        }

        string status = applied
            ? "Requested ACTP code and charger staging verified."
            : "Requested ACTP code and charger staging did not verify.";
        return new(applied, restoration.Restored, $"{status} {restoration.Status}", writeAttempted);
    }

    internal static ZpcActpProbeResult RecoverZpcActp(
        IPhysicalMemoryByteAccess memory,
        ZpcActpJournal journal,
        Func<ReadOnlyActpDiagnosticSnapshot?> read,
        Action wait, ReadOnlyActpDiagnosticProfile? descriptor = null)
    {
        string modelId = descriptor?.ModelId ?? "PH16-73";
        if (journal.BaselineCode != Preset330WCode || !IsZpcDownshiftCode(journal.RequestedCode) ||
            (descriptor is not null && !descriptor.NominalPresets.Any(p => p.Code == journal.RequestedCode)))
            return new(false, false, "Invalid ZPC ACTP recovery values.");

        var current = read();
        if (!HasVerifiedZpcBarrelInlet(current, modelId))
            return new(false, false, "Restoration requires matching barrel-inlet indicators.");

        if (current!.RawActpCode == journal.RequestedCode)
        {
            // The backend may report a failed write even after the byte changed. Verify the outcome.
            TryReplaceZpcActpCode(memory, journal.RequestedCode, journal.BaselineCode);
        }
        else if (current.RawActpCode != journal.BaselineCode)
        {
            return new(false, false, "Live ACTP differs from both journal values. Possible ownership conflict.");
        }

        return VerifyZpcActpStaging(read, journal.BaselineCode, wait, modelId)
            ? new(false, true, "Baseline ACTP code and charger staging restored.")
            : new(false, false, "Baseline ACTP code and charger staging did not verify. Recovery journal retained.");
    }

    private static bool TryReplaceZpcActpCode(IPhysicalMemoryByteAccess memory, byte expected, byte desired) =>
        memory.ReadPhysicalByte(ActpPhysicalAddress, out byte code) &&
        code == expected &&
        memory.WritePhysicalByte(ActpPhysicalAddress, desired);

    private static bool VerifyZpcActpStaging(
        Func<ReadOnlyActpDiagnosticSnapshot?> read, byte code, Action wait, string modelId)
    {
        int consecutive = 0;
        for (int attempt = 0; attempt < 30; attempt++)
        {
            var observed = read();
            if (!HasVerifiedZpcBarrelInlet(observed, modelId) || observed!.RawActpCode != code)
                return false;

            consecutive = observed.ChargerInputCurrentRegister == GetZpcChargerStaging(code) ? consecutive + 1 : 0;
            if (consecutive == 2)
                return true;

            wait();
        }

        return false;
    }

    private static bool HasVerifiedZpcBarrelInlet(ReadOnlyActpDiagnosticSnapshot? snapshot, string modelId) =>
        snapshot is { ActpPhysicalAddress: ActpPhysicalAddress,
            BootPolicyAdapterWatts: Preset330WWatts,
            PowerInlet: { Supported: true, Inlet: PowerInletKind.Barrel, SourceMirrorMatches: true } } && snapshot.ModelId == modelId;

    private static bool IsZpcFactoryBarrelBaseline(ReadOnlyActpDiagnosticSnapshot? snapshot, string modelId) =>
        HasVerifiedZpcBarrelInlet(snapshot, modelId) &&
        snapshot is { RawActpCode: Preset330WCode, ChargerInputCurrentRegister: 8064 };

    private static bool IsZpcDownshiftCode(byte code) => code is Preset180WCode or Preset230WCode;

    private static int? GetZpcChargerStaging(byte code) => code switch
    {
        Preset180WCode => 4480,
        Preset230WCode => 5632,
        Preset330WCode => 8064,
        _ => null
    };

    private static string[] FormatSupportedWatts(IReadOnlyList<AdapterPowerPreset> presets)
    {
        var items = new string[presets.Count];
        for (int i = 0; i < presets.Count; i++)
            items[i] = $"{presets[i].Watts} W";
        return items;
    }
}
