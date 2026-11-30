using System;
using System.Collections.Generic;

namespace PreySense.Core.Hardware;

public readonly record struct AdapterPowerPreset(byte Code, int Watts, bool IsExperimental = false);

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
    string Status);

/// <summary>
/// Reads and writes the EC ERAM ACTP adapter power-limit preset byte (0xFE80056D)
/// via <see cref="IPhysicalMemoryByteAccess"/> on supported Predator hardware.
/// </summary>
public sealed class AdapterPowerLimitService
{
    /// <summary>ACPI DSDT ERAM SystemMemory address for ACTP (base 0xFE800500 + offset 0x6D).</summary>
    public const ulong ActpPhysicalAddress = 0xFE80056DUL;

    public const byte Preset180WCode = 0x07;
    public const byte Preset230WCode = 0x08;
    public const byte Preset330WCode = 0x0A;

    public const int Preset180WWatts = 180;
    public const int FactoryDefaultWatts = 230;
    public const int Preset330WWatts = 330;

    public static IReadOnlyList<AdapterPowerPreset> SupportedPresets { get; } =
    [
        new(Preset180WCode, Preset180WWatts, IsExperimental: false),
        new(Preset230WCode, FactoryDefaultWatts, IsExperimental: false),
        new(Preset330WCode, Preset330WWatts, IsExperimental: true)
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

    public static bool IsSupportedHardware(string? productName = null)
    {
        string name = productName ?? AcerModel.ProductName;
        if (string.IsNullOrWhiteSpace(name))
            return false;

        // Verified on Predator PHN16S-71 (FTYPE_ARX, BIOS V1.28, ERAM ACTP at 0xFE80056D).
        return name.Contains("PHN16S-71", StringComparison.OrdinalIgnoreCase);
    }

    public static bool TryEncodeWatts(int watts, out byte code)
    {
        switch (watts)
        {
            case Preset180WWatts:
                code = Preset180WCode;
                return true;
            case FactoryDefaultWatts:
                code = Preset230WCode;
                return true;
            case Preset330WWatts:
                code = Preset330WCode;
                return true;
            default:
                code = 0;
                return false;
        }
    }

    public static bool TryDecodeCode(byte code, out int watts)
    {
        switch (code)
        {
            case Preset180WCode:
                watts = Preset180WWatts;
                return true;
            case Preset230WCode:
                watts = FactoryDefaultWatts;
                return true;
            case Preset330WCode:
                watts = Preset330WWatts;
                return true;
            default:
                watts = 0;
                return false;
        }
    }

    public static bool IsSupportedWatts(int watts) => TryEncodeWatts(watts, out _);

    public static bool IsSupportedCode(byte code) => TryDecodeCode(code, out _);

    public static int PresetIndexToWatts(int index) => index switch
    {
        0 => Preset180WWatts,
        1 => FactoryDefaultWatts,
        2 => Preset330WWatts,
        _ => throw new ArgumentOutOfRangeException(nameof(index), index, "Preset index must be 0, 1, or 2.")
    };

    public static int WattsToPresetIndex(int watts) => watts switch
    {
        Preset180WWatts => 0,
        FactoryDefaultWatts => 1,
        Preset330WWatts => 2,
        _ => throw new ArgumentOutOfRangeException(nameof(watts), watts, "Supported presets are 180, 230, or 330 W.")
    };

    public bool CheckCapability(out string status)
    {
        string productName = _productNameProvider();
        if (!IsSupportedHardware(productName))
        {
            status = string.IsNullOrWhiteSpace(productName)
                ? "Unsupported hardware model (ACTP requires Predator PHN16S-71)."
                : $"Unsupported hardware model '{productName}' (ACTP requires Predator PHN16S-71).";
            return false;
        }

        if (_memoryProvider() is null)
        {
            status = CpuDriverRuntime.Status;
            return false;
        }

        status = "Ready.";
        return true;
    }

    public AdapterPowerLimitReadResult ReadPreset()
    {
        if (!CheckCapability(out string capabilityStatus))
            return new(false, null, null, capabilityStatus);

        var memory = _memoryProvider()!;
        if (!memory.ReadPhysicalByte(ActpPhysicalAddress, out byte code))
            return new(false, null, null, $"Could not read ACTP register at 0x{ActpPhysicalAddress:X8}.");

        if (TryDecodeCode(code, out int watts))
            return new(true, code, watts, $"Read {watts} W (0x{code:X2}).");

        return new(false, code, null, $"Unrecognized ACTP preset code 0x{code:X2}.");
    }

    public AdapterPowerLimitApplyResult ApplyPreset(int watts)
    {
        if (!TryEncodeWatts(watts, out byte requestedCode))
            return new(false, watts, null, null, null, "Unsupported adapter preset. Supported values: 180 W, 230 W, 330 W.");

        if (!CheckCapability(out string capabilityStatus))
            return new(false, watts, requestedCode, null, null, capabilityStatus);

        var memory = _memoryProvider()!;
        if (!memory.WritePhysicalByte(ActpPhysicalAddress, requestedCode))
            return new(false, watts, requestedCode, null, null, $"Could not write ACTP register 0x{ActpPhysicalAddress:X8}.");

        if (!memory.ReadPhysicalByte(ActpPhysicalAddress, out byte readbackCode))
            return new(false, watts, requestedCode, null, null, $"Wrote {watts} W (0x{requestedCode:X2}), but readback failed.");

        int? readbackWatts = TryDecodeCode(readbackCode, out int decodedWatts) ? decodedWatts : null;
        if (readbackCode != requestedCode)
        {
            string actual = readbackWatts.HasValue
                ? $"{readbackWatts.Value} W (0x{readbackCode:X2})"
                : $"0x{readbackCode:X2}";
            return new(false, watts, requestedCode, readbackWatts, readbackCode,
                $"ACTP readback mismatch: requested {watts} W (0x{requestedCode:X2}), got {actual}.");
        }

        return new(true, watts, requestedCode, readbackWatts, readbackCode,
            $"Applied {watts} W (0x{requestedCode:X2}) and read back {readbackWatts} W.");
    }
}
