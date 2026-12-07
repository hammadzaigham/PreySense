using System.Buffers.Binary;
using System.Runtime.Intrinsics.X86;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace PreySense.Mode;

public sealed record IntelEpoControlReference(
    string SettingName,
    bool IsDynamic,
    int? AcValue,
    int? DcValue,
    int? AcMin,
    int? AcMax,
    int? DcMin,
    int? DcMax,
    IReadOnlyList<int> AcDistinctValues,
    IReadOnlyList<int> DcDistinctValues,
    bool ContainsUnlimited);

/// <summary>
/// Decodes, validates, and modifies Intel DTT/EPO <c>.config</c> containers
/// (16-byte <c>&lt;HHHHII</c> header + LZMA-Alone payload + 32-bit FNV-1a seed-0 checksum).
/// </summary>
public static class IntelDttConfigCodec
{
    public const ushort Magic = 0xD07F;
    public const ushort HeaderVersion = 0;
    public const ushort FlagsLzmaAlone = 1;
    public const ushort HeaderSize = 16;
    private const uint Fnv1aPrime = 0x01000193u;

    public static readonly IReadOnlyList<string> ConflictingEpoProcessorSettings =
    [
        "FrequencyCapAtom",
        "FrequencyCapCore",
        "EnergyPerfPreferenceAtom",
        "EnergyPerfPreferenceCore"
    ];

    private static readonly HashSet<string> ConflictingKeySet =
        new(ConflictingEpoProcessorSettings, StringComparer.Ordinal);

    private static readonly JsonSerializerOptions IndentedJsonOptions = new()
    {
        WriteIndented = true
    };

    public static uint ComputeFnv1a32Seed0(ReadOnlySpan<byte> data)
    {
        uint hash = 0;
        for (int i = 0; i < data.Length; i++)
        {
            hash ^= data[i];
            hash *= Fnv1aPrime;
        }
        return hash;
    }

    public static IReadOnlyList<string> DecodeSegments(ReadOnlySpan<byte> raw)
    {
        var segments = new List<string>();
        int pos = 0;
        while (pos < raw.Length)
        {
            if (pos + HeaderSize > raw.Length)
                throw new InvalidDataException($"Truncated DTT segment header at offset 0x{pos:X}.");

            ushort magic = BinaryPrimitives.ReadUInt16LittleEndian(raw.Slice(pos, 2));
            ushort version = BinaryPrimitives.ReadUInt16LittleEndian(raw.Slice(pos + 2, 2));
            ushort flags = BinaryPrimitives.ReadUInt16LittleEndian(raw.Slice(pos + 4, 2));
            ushort headerLen = BinaryPrimitives.ReadUInt16LittleEndian(raw.Slice(pos + 6, 2));
            uint expectedCrc = BinaryPrimitives.ReadUInt32LittleEndian(raw.Slice(pos + 8, 4));
            uint payloadLen = BinaryPrimitives.ReadUInt32LittleEndian(raw.Slice(pos + 12, 4));

            if (magic != Magic || headerLen < HeaderSize)
                throw new InvalidDataException($"Invalid DTT segment header at 0x{pos:X}: magic=0x{magic:X4}, hdrLen={headerLen}.");
            if (version != HeaderVersion)
                throw new InvalidDataException($"Unsupported DTT segment version {version} at 0x{pos:X}.");

            int payloadStart = pos + headerLen;
            int payloadEnd = checked(payloadStart + (int)payloadLen);
            if (payloadEnd > raw.Length)
                throw new InvalidDataException($"Truncated DTT payload at 0x{pos:X}: expected {payloadLen} bytes.");

            ReadOnlySpan<byte> payload = raw.Slice(payloadStart, (int)payloadLen);
            uint actualCrc = ComputeFnv1a32Seed0(payload);
            if (actualCrc != expectedCrc)
                throw new InvalidDataException($"FNV-1a checksum mismatch at 0x{pos:X}: expected 0x{expectedCrc:X8}, got 0x{actualCrc:X8}.");

            byte[] utf8 = (flags & FlagsLzmaAlone) != 0
                ? LzmaAloneCodec.Decompress(payload)
                : payload.ToArray();

            segments.Add(Encoding.UTF8.GetString(utf8));
            pos = payloadEnd;
        }

        return segments;
    }

    public static byte[] EncodeSegments(IReadOnlyList<string> segments)
    {
        ArgumentNullException.ThrowIfNull(segments);
        using var ms = new MemoryStream();
        Span<byte> header = stackalloc byte[HeaderSize];

        foreach (string segment in segments)
        {
            byte[] utf8 = Encoding.UTF8.GetBytes(segment);
            byte[] compressed = LzmaAloneCodec.Compress(utf8);
            uint crc = ComputeFnv1a32Seed0(compressed);

            BinaryPrimitives.WriteUInt16LittleEndian(header.Slice(0, 2), Magic);
            BinaryPrimitives.WriteUInt16LittleEndian(header.Slice(2, 2), HeaderVersion);
            BinaryPrimitives.WriteUInt16LittleEndian(header.Slice(4, 2), FlagsLzmaAlone);
            BinaryPrimitives.WriteUInt16LittleEndian(header.Slice(6, 2), HeaderSize);
            BinaryPrimitives.WriteUInt32LittleEndian(header.Slice(8, 4), crc);
            BinaryPrimitives.WriteUInt32LittleEndian(header.Slice(12, 4), (uint)compressed.Length);

            ms.Write(header);
            ms.Write(compressed);
        }

        return ms.ToArray();
    }

    /// <summary>
    /// Removes only <c>FrequencyCapAtom</c>, <c>FrequencyCapCore</c>,
    /// <c>EnergyPerfPreferenceAtom</c>, and <c>EnergyPerfPreferenceCore</c>
    /// from <c>Configuration.PPMSettings.AC/DC</c> packages while preserving
    /// <c>CommonConfiguration.WindowsOsSettings.Settings</c>, core parking,
    /// SoC optimization, CLMT, and all unrelated platform segments.
    /// </summary>
    public static (IReadOnlyList<string> Segments, int StrippedKeyCount) StripConflictingEpoProcessorSettings(
        IReadOnlyList<string> segments,
        IReadOnlySet<string>? targetCpuIds = null)
    {
        ArgumentNullException.ThrowIfNull(segments);
        var updated = new List<string>(segments.Count);
        int strippedCount = 0;

        foreach (string segText in segments)
        {
            JsonNode? root = JsonNode.Parse(segText)
                ?? throw new InvalidDataException("DTT segment is null JSON.");

            bool modified = false;
            bool matchesCpu = MatchesTargetCpuIds(root, targetCpuIds);

            if (matchesCpu &&
                root["Configuration"]?["PPMSettings"] is JsonObject ppm)
            {
                foreach (string sourceKey in new[] { "AC", "DC" })
                {
                    if (ppm[sourceKey] is not JsonArray packages)
                        continue;

                    foreach (JsonNode? pkgEntry in packages)
                    {
                        if (pkgEntry is not JsonObject pkgObj)
                            continue;

                        foreach (var kv in pkgObj)
                        {
                            if (kv.Value is not JsonObject pkgBody)
                                continue;

                            foreach (string key in ConflictingEpoProcessorSettings)
                            {
                                if (pkgBody.Remove(key))
                                {
                                    strippedCount++;
                                    modified = true;
                                }
                            }
                        }
                    }
                }
            }

            updated.Add(modified ? root.ToJsonString(IndentedJsonOptions) : segText);
        }

        return (updated, strippedCount);
    }

    public static bool ValidateModifiedEpoConfig(
        ReadOnlySpan<byte> encodedBytes,
        int expectedSegmentCount,
        IReadOnlySet<string>? targetCpuIds,
        out string? error)
    {
        try
        {
            IReadOnlyList<string> decoded = DecodeSegments(encodedBytes);
            if (decoded.Count != expectedSegmentCount || decoded.Count == 0)
            {
                error = $"Expected {expectedSegmentCount} segments, got {decoded.Count}.";
                return false;
            }

            for (int i = 0; i < decoded.Count; i++)
            {
                JsonNode? node = JsonNode.Parse(decoded[i]);
                if (node is null)
                {
                    error = $"Segment {i} parsed to null.";
                    return false;
                }

                if (i == 0 && node["CommonConfiguration"]?["WindowsOsSettings"]?["Settings"] is not JsonArray osSettings || (i == 0 && ((JsonArray)node["CommonConfiguration"]!["WindowsOsSettings"]!["Settings"]!).Count == 0))
                {
                    error = "Segment 0 WindowsOsSettings.Settings was not preserved.";
                    return false;
                }

                if (MatchesTargetCpuIds(node, targetCpuIds) &&
                    node["Configuration"]?["PPMSettings"] is JsonObject ppm)
                {
                    foreach (string sourceKey in new[] { "AC", "DC" })
                    {
                        if (ppm[sourceKey] is not JsonArray packages)
                            continue;

                        foreach (JsonNode? pkgEntry in packages)
                        {
                            if (pkgEntry is not JsonObject pkgObj)
                                continue;

                            foreach (var kv in pkgObj)
                            {
                                if (kv.Value is not JsonObject pkgBody)
                                    continue;

                                foreach (var prop in pkgBody)
                                {
                                    if (ConflictingKeySet.Contains(prop.Key))
                                    {
                                        error = $"Segment {i} still contains conflicting key '{prop.Key}'.";
                                        return false;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            error = null;
            return true;
        }
        catch (Exception ex)
        {
            error = ex.Message;
            return false;
        }
    }

    public static string? GetCurrentPlatformCpuId()
    {
        if (!X86Base.IsSupported)
            return null;

        int eax = X86Base.CpuId(1, 0).Eax;
        uint modelId = ((uint)eax >> 4) & 0x0FFFFFFFu;
        return modelId == 0 ? null : $"0x{modelId:X}";
    }

    public static bool TryReadOemEpoReferences(
        ReadOnlySpan<byte> rawEpoBytes,
        string? targetCpuId,
        out string? matchedCpuId,
        out IReadOnlyDictionary<string, IntelEpoControlReference> references)
    {
        matchedCpuId = null;
        references = new Dictionary<string, IntelEpoControlReference>(StringComparer.Ordinal);
        if (rawEpoBytes.IsEmpty || string.IsNullOrWhiteSpace(targetCpuId))
            return false;

        IReadOnlyList<string> segments;
        try
        {
            segments = DecodeSegments(rawEpoBytes);
        }
        catch
        {
            return false;
        }

        string normalizedCpuId = targetCpuId.Trim();
        var cpuIdFilter = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { normalizedCpuId };

        foreach (string segText in segments)
        {
            JsonNode? root;
            try { root = JsonNode.Parse(segText); }
            catch { continue; }

            if (root is null || !MatchesTargetCpuIds(root, cpuIdFilter))
                continue;

            matchedCpuId = FindMatchingCpuIdString(root, normalizedCpuId) ?? normalizedCpuId;
            if (root["Configuration"]?["PPMSettings"] is not JsonObject ppm)
                return false;

            string? acPkg = ResolveBalancedDefaultPackageName(root["Configuration"], "AC");
            string? dcPkg = ResolveBalancedDefaultPackageName(root["Configuration"], "DC");

            var acPackages = CollectPackageValues(ppm["AC"] as JsonArray);
            var dcPackages = CollectPackageValues(ppm["DC"] as JsonArray);

            var result = new Dictionary<string, IntelEpoControlReference>(StringComparer.Ordinal);
            foreach (string key in ConflictingEpoProcessorSettings)
            {
                bool isFreq = key.StartsWith("FrequencyCap", StringComparison.Ordinal);
                var acStats = SummarizeSource(acPackages, acPkg, key, isFreq);
                var dcStats = SummarizeSource(dcPackages, dcPkg, key, isFreq);
                if (acStats.Distinct.Count == 0 && dcStats.Distinct.Count == 0)
                    continue;

                bool isDynamic = acStats.Distinct.Count > 1 || dcStats.Distinct.Count > 1;
                result[key] = new IntelEpoControlReference(
                    SettingName: key,
                    IsDynamic: isDynamic,
                    AcValue: acStats.Representative,
                    DcValue: dcStats.Representative,
                    AcMin: acStats.Min,
                    AcMax: acStats.Max,
                    DcMin: dcStats.Min,
                    DcMax: dcStats.Max,
                    AcDistinctValues: acStats.Distinct,
                    DcDistinctValues: dcStats.Distinct,
                    ContainsUnlimited: isFreq && (acStats.ContainsZero || dcStats.ContainsZero));
            }

            references = result;
            return result.Count > 0;
        }

        return false;
    }

    private static string? FindMatchingCpuIdString(JsonNode root, string targetCpuId)
    {
        if (root["ApplicableEnvironment"]?["PlatformCpuIds"] is not JsonArray cpuIds)
            return null;

        foreach (JsonNode? item in cpuIds)
        {
            string? val = item?.GetValue<string>();
            if (!string.IsNullOrWhiteSpace(val) && string.Equals(val, targetCpuId, StringComparison.OrdinalIgnoreCase))
                return val;
        }

        return null;
    }

    private static string? ResolveBalancedDefaultPackageName(JsonNode? config, string powerSource)
    {
        if (config is null)
            return null;

        int? defaultGear = null;
        if (config["Tables"] is JsonArray tables)
        {
            foreach (JsonNode? table in tables)
            {
                if (!string.Equals(table?["Name"]?.GetValue<string>(), "EPOT", StringComparison.OrdinalIgnoreCase))
                    continue;

                if (table?["Rows"] is not JsonArray rows)
                    continue;

                foreach (JsonNode? row in rows)
                {
                    string? src = row?["PowerSource"]?["Value"]?.GetValue<string>();
                    string? mode = row?["Mode"]?["Value"]?.GetValue<string>();
                    if (string.Equals(src, powerSource, StringComparison.OrdinalIgnoreCase)
                        && string.Equals(mode, "Balanced", StringComparison.OrdinalIgnoreCase))
                    {
                        defaultGear = row?["DefaultGear"]?["Value"]?.GetValue<int>();
                        break;
                    }
                }
            }
        }

        if (defaultGear is int gear && gear > 0)
        {
            JsonNode? gearNode = config["Gears"]?[powerSource]?["Balanced"]?[gear.ToString()];
            string? pkg = gearNode?["BurPPM"]?.GetValue<string>() ?? gearNode?["SusPPM"]?.GetValue<string>();
            if (!string.IsNullOrWhiteSpace(pkg))
                return pkg;
        }

        return null;
    }

    private static List<(string PackageName, JsonObject Body)> CollectPackageValues(JsonArray? packages)
    {
        var list = new List<(string, JsonObject)>();
        if (packages is null)
            return list;

        foreach (JsonNode? pkgEntry in packages)
        {
            if (pkgEntry is not JsonObject pkgObj)
                continue;

            foreach (var kv in pkgObj)
            {
                if (kv.Value is JsonObject body)
                    list.Add((kv.Key, body));
            }
        }

        return list;
    }

    private static (int? Representative, int? Min, int? Max, IReadOnlyList<int> Distinct, bool ContainsZero) SummarizeSource(
        List<(string PackageName, JsonObject Body)> packages,
        string? representativePkg,
        string settingKey,
        bool isFreq)
    {
        var distinct = new SortedSet<int>();
        int? representative = null;
        int? first = null;

        foreach (var (pkgName, body) in packages)
        {
            if (body[settingKey] is not JsonValue val || !val.TryGetValue<int>(out int num))
                continue;

            first ??= num;
            if (!string.IsNullOrEmpty(representativePkg)
                && string.Equals(pkgName, representativePkg, StringComparison.OrdinalIgnoreCase))
            {
                representative = num;
            }
            distinct.Add(num);
        }

        representative ??= first;
        if (distinct.Count == 0)
            return (null, null, null, Array.Empty<int>(), false);

        bool containsZero = distinct.Contains(0);
        int[] ordered = distinct.ToArray();
        int? min;
        int? max;
        if (isFreq)
        {
            int[] nonZero = ordered.Where(v => v > 0).ToArray();
            if (nonZero.Length > 0)
            {
                min = nonZero[0];
                max = nonZero[^1];
            }
            else
            {
                min = 0;
                max = 0;
            }
        }
        else
        {
            min = ordered[0];
            max = ordered[^1];
        }

        return (representative, min, max, Array.AsReadOnly(ordered), containsZero);
    }

    private static bool MatchesTargetCpuIds(JsonNode root, IReadOnlySet<string>? targetCpuIds)
    {
        if (targetCpuIds is null || targetCpuIds.Count == 0)
            return true;

        if (root["ApplicableEnvironment"]?["PlatformCpuIds"] is not JsonArray cpuIds)
            return false;

        foreach (JsonNode? item in cpuIds)
        {
            string? val = item?.GetValue<string>();
            if (!string.IsNullOrWhiteSpace(val) && targetCpuIds.Contains(val))
                return true;
        }

        return false;
    }
}
