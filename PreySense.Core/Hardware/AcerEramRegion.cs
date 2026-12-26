using System;
using System.Runtime.InteropServices;

namespace PreySense.Core.Hardware;

/// <summary>
/// Discovers the ACPI SystemMemory ERAM window used for Quanta ACTP and related EC fields.
/// Mirrors <see cref="AcerErm4Table"/>: resolve from live DSDT, then verify known candidate bases.
/// A readable address alone is not enough — callers must still validate register semantics.
/// </summary>
public static class AcerEramRegion
{
    public const ulong Phn16s71Base = HardwareDefinitions.Eram.Phn16s71Base;
    public const ulong Phn1671Base = HardwareDefinitions.Eram.Phn1671Base;
    public static readonly ulong[] CandidateBases = [Phn16s71Base, Phn1671Base];
    public const byte ActpOffset = HardwareDefinitions.Eram.ActpOffset;

    private sealed record VerifiedEramCacheEntry(ulong EramBase, string Evidence, string? ModelHint, bool Verified = true);

    private sealed class BackendCache
    {
        public VerifiedEramCacheEntry? Discovery;
        public ulong? TelemetrySignatureBase;
    }

    private static readonly object Gate = new();
    private static ulong? _resolvedBase;
    private static System.Runtime.CompilerServices.ConditionalWeakTable<IPhysicalMemoryByteAccess, BackendCache> _verifiedCache = new();

    public static ulong? ResolvedBase
    {
        get { lock (Gate) return _resolvedBase; }
    }

    public static void Reset()
    {
        lock (Gate)
        {
            _resolvedBase = null;
            _verifiedCache = new();
        }
    }

    public static void SetBase(ulong baseAddress)
    {
        lock (Gate) _resolvedBase = baseAddress;
    }

    // Fixed-address telemetry can reuse discovery evidence. A signature alone must never
    // populate the general discovery result used by hardware-control paths.
    internal static bool HasPredatorSignatureForTelemetry(IPhysicalMemoryByteAccess memory, ulong eramBase)
    {
        BackendCache cache;
        lock (Gate)
        {
            cache = _verifiedCache.GetValue(memory, static _ => new());
            if (cache.TelemetrySignatureBase == eramBase ||
                (cache.Discovery is { Verified: true, ModelHint: null } verified && verified.EramBase == eramBase))
                return true;
        }

        if (!AcerErm4Table.HasPredatorSignature(memory, eramBase - 0x100UL))
            return false;

        lock (Gate)
            cache.TelemetrySignatureBase = eramBase;
        return true;
    }

    /// <summary>
    /// Locate ERAM via DSDT OpRegion "ERAM", preferring bases that also have a Predator ERM4 signature nearby.
    /// </summary>
    public static bool TryResolve(IPhysicalMemoryByteAccess memory, out ulong baseAddress, out string evidence)
    {
        lock (Gate)
        {
            if (_resolvedBase is ulong cached)
            {
                baseAddress = cached;
                evidence = $"Cached ERAM 0x{cached:X8}";
                return true;
            }
        }

        if (TryReadEramBaseFromDsdt(out ulong fromDsdt))
        {
            if (IsPlausibleEramBase(memory, fromDsdt))
            {
                SetBase(fromDsdt);
                baseAddress = fromDsdt;
                evidence = $"DSDT ERAM OpRegion 0x{fromDsdt:X8}";
                return true;
            }
        }

        foreach (ulong candidate in CandidateBases)
        {
            if (!IsPlausibleEramBase(memory, candidate))
                continue;
            SetBase(candidate);
            baseAddress = candidate;
            evidence = $"Candidate ERAM probe 0x{candidate:X8}";
            return true;
        }

        baseAddress = 0;
        evidence = "ERAM base unresolved";
        return false;
    }

    public static bool TryResolveActpAddress(IPhysicalMemoryByteAccess memory, out ulong actpAddress, out string evidence)
    {
        if (!TryResolve(memory, out ulong eramBase, out evidence))
        {
            actpAddress = 0;
            return false;
        }

        actpAddress = eramBase + ActpOffset;
        evidence = $"{evidence}; ACTP @ +0x{ActpOffset:X2} = 0x{actpAddress:X8}";
        return true;
    }

    /// <summary>
    /// Resolve the ERAM SystemMemory base and verify the neighboring Predator ERM4 signature.
    /// Positive verified results are cached per memory backend (reset with <see cref="Reset"/>).
    /// </summary>
    public static bool TryResolveVerified(
        IPhysicalMemoryByteAccess memory,
        string? model,
        out ulong eramBase,
        out string evidence)
    {
        BackendCache cache;
        lock (Gate)
        {
            cache = _verifiedCache.GetValue(memory, static _ => new());
            if (cache.Discovery is { } cached)
            {
                if (cached.Verified &&
                    (cached.ModelHint is null || string.Equals(cached.ModelHint, model, StringComparison.OrdinalIgnoreCase)))
                {
                    eramBase = cached.EramBase;
                    evidence = cached.Evidence;
                    return true;
                }
                if (!cached.Verified &&
                    string.Equals(cached.ModelHint, model, StringComparison.OrdinalIgnoreCase))
                {
                    eramBase = 0;
                    evidence = cached.Evidence;
                    return false;
                }
            }
        }

        if (TryResolve(memory, out ulong resolved, out string discEvidence) &&
            AcerErm4Table.HasPredatorSignature(memory, resolved - 0x100UL))
        {
            eramBase = resolved;
            evidence = $"{discEvidence}; Predator ERM4 signature verified at 0x{resolved - 0x100UL:X8}";
            lock (Gate)
                cache.Discovery = new VerifiedEramCacheEntry(eramBase, evidence, ModelHint: null);
            return true;
        }

        if (!string.IsNullOrWhiteSpace(model) &&
            model.Contains("PHN16S-71", StringComparison.OrdinalIgnoreCase) &&
            AcerErm4Table.HasPredatorSignature(memory, AcerErm4Table.Phn16s71Base))
        {
            eramBase = Phn16s71Base;
            evidence = "PHN16S-71 model hint + catalog ERAM 0xFE800500 with Predator signature";
            lock (Gate)
                cache.Discovery = new VerifiedEramCacheEntry(eramBase, evidence, ModelHint: model);
            return true;
        }

        if (AdapterPowerLimitService.TryGetReadOnlyDiagnosticProfile(model, out var roProfile) &&
            AcerErm4Table.HasPredatorSignature(memory, roProfile.EramBaseAddress - 0x100UL))
        {
            eramBase = roProfile.EramBaseAddress;
            evidence = $"{roProfile.ModelId} read-only diagnostic hint + catalog ERAM 0x{roProfile.EramBaseAddress:X8} with Predator signature";
            lock (Gate)
                cache.Discovery = new VerifiedEramCacheEntry(eramBase, evidence, ModelHint: model);
            return true;
        }

        eramBase = 0;
        evidence = "Predator Quanta ERAM unverified";
        lock (Gate)
            cache.Discovery = new VerifiedEramCacheEntry(0, evidence, ModelHint: model, Verified: false);
        return false;
    }

    /// <summary>
    /// Structural plausibility: ERAM window should accept reads around ACTP and preferably neighbor a Predator ERM4 image.
    /// </summary>
    public static bool IsPlausibleEramBase(IPhysicalMemoryByteAccess memory, ulong eramBase)
    {
        if (!memory.ReadPhysicalByte(eramBase + ActpOffset, out _))
            return false;

        // Prefer Predator platforms where ERM4 sits 0x100 below ERAM (0xFE800400 / 0xFE708400).
        ulong erm4 = eramBase - 0x100UL;
        if (AcerErm4Table.HasPredatorSignature(memory, erm4))
            return true;

        // Fall back: ACTP byte must decode under the PHN16S-71 firmware table (shared Quanta enum).
        return memory.ReadPhysicalByte(eramBase + ActpOffset, out byte actp)
            && AdapterPowerLimitService.DecodePhn16s71ActpWatts(actp) is not null;
    }

    internal static bool TryReadEramBaseFromDsdt(out ulong baseAddress) =>
        TryReadRegionBaseFromDsdt("ERAM"u8, out baseAddress);

    internal static bool TryReadRegionBaseFromDsdt(ReadOnlySpan<byte> name, out ulong baseAddress)
    {
        baseAddress = 0;
        byte[]? dsdt;
        try { dsdt = GetAcpiTable("DSDT"); }
        catch { return false; }
        if (dsdt is null || dsdt.Length < 16) return false;

        if (name.Length != 4) return false;
        Span<byte> needle = stackalloc byte[6];
        needle[0] = 0x5B;
        needle[1] = 0x80;
        name.CopyTo(needle[2..]);
        for (int i = 0; i <= dsdt.Length - needle.Length - 2; i++)
        {
            if (!dsdt.AsSpan(i, needle.Length).SequenceEqual(needle)) continue;
            int p = i + needle.Length;
            if (p >= dsdt.Length) return false;
            byte regionSpace = dsdt[p++];
            if (regionSpace != 0) continue; // SystemMemory
            if (!TryReadAmlInteger(dsdt, ref p, out ulong regionOffset)) continue;
            baseAddress = regionOffset;
            return true;
        }
        return false;
    }

    private static bool TryReadAmlInteger(byte[] data, ref int p, out ulong value)
    {
        value = 0;
        if (p >= data.Length) return false;
        byte op = data[p++];
        if (op <= 0x09) { value = op; return true; }
        return op switch
        {
            0x0A when p < data.Length => Read(data, ref p, 1, out value),
            0x0B when p + 1 < data.Length => Read(data, ref p, 2, out value),
            0x0C when p + 3 < data.Length => Read(data, ref p, 4, out value),
            0x0E when p + 7 < data.Length => Read(data, ref p, 8, out value),
            _ => false
        };

        static bool Read(byte[] buf, ref int index, int size, out ulong result)
        {
            result = 0;
            for (int i = 0; i < size; i++)
                result |= (ulong)buf[index++] << (8 * i);
            return true;
        }
    }

    private static byte[]? GetAcpiTable(string signature)
    {
        if (signature.Length != 4) return null;
        uint sig = (uint)(signature[0] | signature[1] << 8 | signature[2] << 16 | signature[3] << 24);
        uint size = GetSystemFirmwareTable(FirmwareAcpiTableProvider, sig, nint.Zero, 0);
        if (size == 0) return null;
        byte[] buffer = new byte[size];
        var handle = GCHandle.Alloc(buffer, GCHandleType.Pinned);
        try
        {
            uint written = GetSystemFirmwareTable(FirmwareAcpiTableProvider, sig, handle.AddrOfPinnedObject(), size);
            return written == 0 ? null : buffer;
        }
        finally { handle.Free(); }
    }

    private const uint FirmwareAcpiTableProvider = 0x41435049;

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern uint GetSystemFirmwareTable(uint provider, uint tableId, nint buffer, uint bufferSize);
}
