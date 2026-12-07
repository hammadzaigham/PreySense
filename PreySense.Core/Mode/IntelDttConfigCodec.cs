using System.Buffers.Binary;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace PreySense.Mode;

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
