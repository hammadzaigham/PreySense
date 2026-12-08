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
        "FrequencyCapCore"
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
            if (payloadLen > (uint)(raw.Length - payloadStart))
                throw new InvalidDataException($"Truncated DTT payload at 0x{pos:X}: expected {payloadLen} bytes.");
            int payloadEnd = payloadStart + (int)payloadLen;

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
    /// Removes only <c>FrequencyCapAtom</c> and <c>FrequencyCapCore</c>
    /// from modern <c>Configuration.PPMSettings.AC/DC</c> and legacy
    /// <c>Platform.Mobile/Desktop.PPMSettings.AC/DC</c> ProcPower packages while preserving
    /// <c>EnergyPerfPreferenceAtom</c>, <c>EnergyPerfPreferenceCore</c>,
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
            foreach (string sourceKey in new[] { "AC", "DC" })
            {
                foreach (var (_, body) in EnumerateProcessorPackages(root, sourceKey, targetCpuIds))
                {
                    foreach (string key in ConflictingEpoProcessorSettings)
                    {
                        if (body.Remove(key))
                        {
                            strippedCount++;
                            modified = true;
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

            var nodes = new JsonNode?[decoded.Count];
            bool hasLegacy = false;
            bool requiresModernMap = false;
            for (int i = 0; i < decoded.Count; i++)
            {
                JsonNode? parsed = JsonNode.Parse(decoded[i]);
                if (parsed is null)
                {
                    error = $"Segment {i} parsed to null.";
                    return false;
                }

                nodes[i] = parsed;
                hasLegacy |= IsLegacyProcessorConfig(parsed);
                requiresModernMap |= parsed["Configuration"]?["PPMSettings"] is JsonObject;
            }

            // Modern containers require their shared OS setting map; legacy containers
            // have GUID-bearing entries in ProcPower instead of a shared map.
            requiresModernMap |= !hasLegacy || nodes[0]?["CommonConfiguration"] is JsonObject;

            for (int i = 0; i < nodes.Length; i++)
            {
                JsonNode node = nodes[i]!;

                if (i == 0 && requiresModernMap &&
                    (node["CommonConfiguration"]?["WindowsOsSettings"]?["Settings"] is not JsonArray osSettings ||
                     osSettings.Count == 0))
                {
                    error = "Segment 0 WindowsOsSettings.Settings was not preserved.";
                    return false;
                }

                foreach (string sourceKey in new[] { "AC", "DC" })
                {
                    foreach (var (_, body) in EnumerateProcessorPackages(node, sourceKey, targetCpuIds))
                    {
                        foreach (var prop in body)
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

            error = null;
            return true;
        }
        catch (Exception ex)
        {
            error = ex.Message;
            return false;
        }
    }

    private static bool IsLegacyProcessorConfig(JsonNode? root) =>
        root is JsonObject && root["Platform"] is JsonObject platforms &&
        platforms.Any(p => p.Value?["PPMSettings"] is JsonObject);

    private static IEnumerable<(string PackageName, JsonObject Body)> EnumerateProcessorPackages(
        JsonNode root, string sourceKey, IReadOnlySet<string>? targetCpuIds)
    {
        if (MatchesTargetCpuIds(root, targetCpuIds) &&
            root["Configuration"]?["PPMSettings"] is JsonObject modern)
        {
            foreach (var entry in CollectPackageValues(modern[sourceKey] as JsonArray))
                yield return entry;
        }

        // Legacy v4/v5/v6+ files store per-variant settings under Platform.<Variant>
        // (and optional ".cpuid" arrays on each variant). Remove only the two cap keys
        // in each ProcPower package, never unrelated controls or GUID mappings.
        if (root["Platform"] is not JsonObject platforms ||
            (root["ApplicableEnvironment"]?["PlatformCpuIds"] is JsonArray &&
             !MatchesTargetCpuIds(root, targetCpuIds)))
            yield break;

        foreach (var variant in platforms)
        {
            if (variant.Value is not JsonObject variantObj)
                continue;
            if (variantObj[".cpuid"] is JsonArray variantCpuIds &&
                targetCpuIds is not null && targetCpuIds.Count > 0 &&
                !MatchesCpuIdArray(variantCpuIds, targetCpuIds, out _))
                continue;
            if (variantObj["PPMSettings"] is not JsonObject ppm)
                continue;

            if (ppm[sourceKey] is JsonObject packages)
            {
                foreach (var package in packages)
                {
                    if (package.Value is not JsonObject pkgObj)
                        continue;
                    if (pkgObj["ProcPower"] is JsonObject procPower)
                        yield return (package.Key, procPower);
                    else
                        yield return (package.Key, pkgObj);
                }
            }
            else if (ppm[sourceKey] is JsonArray packageArray)
            {
                foreach (var entry in CollectPackageValues(packageArray))
                    yield return entry;
            }
        }
    }

    // True/false means an applicable explicit policy list was found; null means
    // that the available config cannot establish whether EPO is configured.
    internal static bool? ReadEpoDefaultPolicy(IReadOnlyList<string> segments, string? cpuId)
    {
        var target = string.IsNullOrWhiteSpace(cpuId) ? null :
            new HashSet<string>(StringComparer.OrdinalIgnoreCase) { cpuId };
        bool found = false;
        foreach (string segment in segments)
        {
            if (JsonNode.Parse(segment) is not JsonObject root)
                continue;
            if (root["ApplicableEnvironment"]?["PlatformCpuIds"] is JsonArray &&
                (target is null || !MatchesTargetCpuIds(root, target)))
                continue;

            var scopes = new List<JsonNode?> { root, root["Configuration"] };
            if (root["Platform"] is JsonObject platforms)
            {
                foreach (var variant in platforms)
                {
                    if (variant.Value is not JsonObject variantObj)
                        continue;
                    if (variantObj[".cpuid"] is JsonArray variantCpuIds &&
                        (target is null || !MatchesCpuIdArray(variantCpuIds, target, out _)))
                        continue;
                    scopes.Add(variantObj);
                }
            }

            foreach (JsonNode? scope in scopes)
            {
                if (scope is not JsonObject || scope["DefaultPolicies"] is not JsonArray policies)
                    continue;
                found = true;
                foreach (JsonNode? policy in policies)
                {
                    if (ContainsEpoPolicy(policy))
                        return true;
                }
            }
        }
        return found ? false : null;
    }

    private static bool ContainsEpoPolicy(JsonNode? node)
    {
        if (node is JsonValue value && value.TryGetValue<string>(out string? name))
            return string.Equals(name, "EPO", StringComparison.OrdinalIgnoreCase) ||
                (Guid.TryParse(name, out Guid guid) &&
                 guid == new Guid("64BA264E-AEDE-E244-8796-95E7D0584890"));
        if (node is JsonObject obj)
            return obj.Any(entry => string.Equals(entry.Key, "EPO", StringComparison.OrdinalIgnoreCase) ||
                                    ContainsEpoPolicy(entry.Value));
        if (node is JsonArray array)
            return array.Any(ContainsEpoPolicy);
        return false;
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

            if (root is null)
                continue;

            var acPackages = EnumerateProcessorPackages(root, "AC", cpuIdFilter).ToList();
            var dcPackages = EnumerateProcessorPackages(root, "DC", cpuIdFilter).ToList();
            if (acPackages.Count == 0 && dcPackages.Count == 0)
                continue;

            matchedCpuId = FindMatchingCpuIdString(root, cpuIdFilter, out JsonObject? matchedLegacyPlatform);
            JsonNode? policyRoot = matchedLegacyPlatform ?? root["Configuration"];
            string? acPkg = ResolveBalancedDefaultPackageName(policyRoot, "AC");
            string? dcPkg = ResolveBalancedDefaultPackageName(policyRoot, "DC");

            var result = new Dictionary<string, IntelEpoControlReference>(StringComparer.Ordinal);
            foreach (string key in ConflictingEpoProcessorSettings)
            {
                var acStats = SummarizeSource(acPackages, acPkg, key);
                var dcStats = SummarizeSource(dcPackages, dcPkg, key);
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
                    ContainsUnlimited: acStats.ContainsZero || dcStats.ContainsZero);
            }

            references = result;
            return result.Count > 0;
        }

        return false;
    }

    private static string? FindMatchingCpuIdString(
        JsonNode root,
        IReadOnlySet<string> targetCpuIds,
        out JsonObject? matchedLegacyPlatform)
    {
        matchedLegacyPlatform = null;

        if (MatchesCpuIdArray(root["ApplicableEnvironment"]?["PlatformCpuIds"] as JsonArray, targetCpuIds, out string? matched))
            return matched;

        if (root["Platform"] is JsonObject platforms)
        {
            foreach (var variant in platforms)
            {
                if (variant.Value is JsonObject variantObj &&
                    MatchesCpuIdArray(variantObj[".cpuid"] as JsonArray, targetCpuIds, out string? variantMatched))
                {
                    matchedLegacyPlatform = variantObj;
                    return variantMatched;
                }
            }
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
        string settingKey)
    {
        var distinct = new SortedSet<int>();
        int? representative = null;
        int? first = null;

        foreach (var (pkgName, body) in packages)
        {
            JsonNode? setting = body[settingKey];
            if (setting is JsonObject entry)
                setting = entry["value"];
            if (setting is not JsonValue val || !val.TryGetValue<int>(out int num))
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
        int[] nonZero = ordered.Where(v => v > 0).ToArray();
        int min = nonZero.Length > 0 ? nonZero[0] : 0;
        int max = nonZero.Length > 0 ? nonZero[^1] : 0;

        return (representative, min, max, Array.AsReadOnly(ordered), containsZero);
    }

    private static bool MatchesTargetCpuIds(JsonNode root, IReadOnlySet<string>? targetCpuIds)
    {
        if (targetCpuIds is null || targetCpuIds.Count == 0)
            return true;

        return MatchesCpuIdArray(root["ApplicableEnvironment"]?["PlatformCpuIds"] as JsonArray, targetCpuIds, out _);
    }

    private static bool MatchesCpuIdArray(
        JsonArray? cpuIds,
        IReadOnlySet<string> targetCpuIds,
        out string? matchedCpuId)
    {
        matchedCpuId = null;
        if (cpuIds is null)
            return false;

        foreach (JsonNode? item in cpuIds)
        {
            if (item is not JsonValue value || !value.TryGetValue<string>(out string? val) || string.IsNullOrWhiteSpace(val))
                continue;

            string trimmed = val.Trim();
            if (targetCpuIds.Contains(trimmed) || MatchesNormalizedHexCpuId(trimmed, targetCpuIds))
            {
                matchedCpuId = trimmed;
                return true;
            }
        }

        return false;
    }

    private static bool MatchesNormalizedHexCpuId(string candidate, IReadOnlySet<string> targets)
    {
        if (!TryParseCpuId(candidate, out uint candidateId))
            return false;

        foreach (string target in targets)
        {
            if (TryParseCpuId(target, out uint targetId) && targetId == candidateId)
                return true;
        }
        return false;
    }

    private static bool TryParseCpuId(string raw, out uint value)
    {
        string trimmed = raw.Trim();
        if (trimmed.StartsWith("0x", StringComparison.OrdinalIgnoreCase))
            trimmed = trimmed[2..];
        return uint.TryParse(trimmed, System.Globalization.NumberStyles.HexNumber,
            System.Globalization.CultureInfo.InvariantCulture, out value);
    }
}
