using System.Buffers.Binary;

namespace PreySense.GpuPower.Runtime;

public enum RuntimeState
{
    Ready, Applying, Verified, StoredLimitDiffers, ExternalConstraint, RequestChanging,
    UnsupportedDriver, TransportUnavailable, PendingRecovery, RecoveryPossible,
    RecoveryVerifying, RecoveredVerified, RecoveryFailed, ExternalStateChanged,
    ManualIntervention, RejectedNoMutation, Cancelled
}

public sealed record RecoveryAssessment(RuntimeState State, string Details)
{
    public bool BlocksApply => State is not RuntimeState.Ready and not RuntimeState.RecoveredVerified;
}

public sealed record RuntimeQualification(bool CanWrite, string Details,
    bool WireContractKnown = false, int? PcfInitializationStatus = null);

public sealed record RuntimeObservation(
    string Identity, string GpuName, string Driver, string Vbios, decimal? MaximumWatts,
    uint? RawF7, uint? F8, uint? FE, decimal? EnforcedWatts, decimal? DrawWatts,
    decimal? Temperature, RuntimeQualification Qualification, string Details = "",
    uint? PcfRuntimeMw = null, decimal? MinimumWatts = null,
    uint? UnoverriddenBaselineMw = null, uint? Bank6OverrideMw = null, uint? Bank7OverrideMw = null,
    string? Bdf = null, string? DriverBinding = null);

public sealed record SleepSafePcfContext(
    string Identity,
    string Bdf,
    string DriverBinding,
    string Driver,
    string Vbios,
    decimal MinimumWatts,
    decimal MaximumWatts,
    uint OriginalBank5OverrideMw,
    DateTimeOffset QualifiedUtc);

public sealed record SleepSafeWriteResult(
    RuntimeState State,
    string Details,
    uint? RequestedMw,
    bool AppliedInD3,
    bool AdapterAwake);

public sealed record RuntimeResult(RuntimeState State, string Details, decimal? RequestedWatts,
    RuntimeObservation? Observation = null)
{
    public bool Success => State == RuntimeState.Verified;
}

public enum TelemetryConfidence
{
    Unavailable,
    Unverified,
    Observed,
    Verified
}

public sealed record PowerLimitField<T>(
    T? Value,
    string Source,
    TelemetryConfidence Confidence,
    string Details = "") where T : struct;

public sealed record PcfBank0Summary(
    uint TotalMw,
    uint DefaultMw,
    uint MinMw,
    uint TargetMw,
    uint RuntimeOverrideMw);

public sealed record PcfBank3Summary(
    int SignedTgpaMw,
    int SignedTppaMw,
    int SignedMagaMw,
    int SignedMigaMw);

public sealed record NativeGpuPowerLimits(
    string Identity,
    string GpuName,
    DateTimeOffset CapturedUtc,
    PowerLimitField<decimal> EnforcedLimitWatts,
    PowerLimitField<uint> RawF7Mw,
    PowerLimitField<decimal> DefaultLimitWatts,
    PowerLimitField<decimal> MaximumLimitWatts,
    PowerLimitField<decimal> MinimumLimitWatts,
    PowerLimitField<uint> PcfCompositeTotalMw,
    PowerLimitField<uint> PcfCompositeTargetMw,
    PowerLimitField<uint> PcfBank5OverrideMw,
    PowerLimitField<uint> RawF8CapMw,
    PowerLimitField<uint> RawFECapMw,
    PowerLimitField<decimal> OemModeCeilingWatts,
    PowerLimitField<decimal> CurrentDrawWatts);

public static class RuntimeSampling
{
    public static bool Matches(uint? value, uint target) =>
        value.HasValue && Math.Abs((long)value.Value - target) <= 750;

    public static bool EnforcedMatches(decimal? watts, decimal target) =>
        watts.HasValue && Math.Abs(watts.Value - target) <= 0.75m;
}

public static class RuntimePcfPacket
{
    public const int V2Bytes = 5696;
    public const int V2HeaderBytes = 64;
    public const int V2RecordBytes = 176;
    public const uint V2Version = 0x00021640;
    public const byte V2Bank0Type = 0;
    public const byte V2Bank3Type = 3;
    public const byte V2Bank5Type = 4;
    public const byte V2Bank6Type = 5;
    public const byte V2Bank7Type = 6;
    public const byte V2UnoverriddenBank0Type = 8;
    public const int V2RuntimeOverrideRelativeOffset = 0x80;
    public const uint ClearOverrideSentinel = uint.MaxValue;

    public static byte[] BuildV2GetRequest(byte selector)
    {
        byte[] bytes = new byte[V2Bytes];
        BinaryPrimitives.WriteUInt32LittleEndian(bytes, 1);
        BinaryPrimitives.WriteUInt32LittleEndian(bytes.AsSpan(4), V2Version);
        bytes[V2HeaderBytes] = 1;
        bytes[V2HeaderBytes + 0x22] = selector; // rec[0x22]; P+106 remains 0
        return bytes;
    }

    public static uint? ReadBank5RuntimeOverrideMw(ReadOnlySpan<byte> bank5Get) =>
        ReadBankRuntimeOverrideMw(bank5Get, V2Bank5Type);

    public static uint? ReadBank6RuntimeOverrideMw(ReadOnlySpan<byte> bank6Get) =>
        ReadBankRuntimeOverrideMw(bank6Get, V2Bank6Type);

    public static uint? ReadBank7RuntimeOverrideMw(ReadOnlySpan<byte> bank7Get) =>
        ReadBankRuntimeOverrideMw(bank7Get, V2Bank7Type);

    private static uint? ReadBankRuntimeOverrideMw(ReadOnlySpan<byte> packet, byte expectedSelector)
    {
        if (packet.Length < V2Bytes ||
            BinaryPrimitives.ReadUInt32LittleEndian(packet) != 1 ||
            BinaryPrimitives.ReadUInt32LittleEndian(packet[4..]) != V2Version ||
            packet[V2HeaderBytes] != 1 ||
            packet[V2HeaderBytes + 0x22] != expectedSelector)
            return null;
        return BinaryPrimitives.ReadUInt32LittleEndian(packet[(V2HeaderBytes + V2RuntimeOverrideRelativeOffset)..]);
    }

    public static PcfBank0Summary? ReadBank0Summary(ReadOnlySpan<byte> bank0Get) =>
        ReadBank0SummaryCore(bank0Get, allowUnoverriddenSelector: false);

    public static PcfBank0Summary? ReadUnoverriddenBank0Summary(ReadOnlySpan<byte> bank8Get) =>
        ReadBank0SummaryCore(bank8Get, allowUnoverriddenSelector: true);

    private static PcfBank0Summary? ReadBank0SummaryCore(ReadOnlySpan<byte> bank0Get, bool allowUnoverriddenSelector)
    {
        if (bank0Get.Length < V2Bytes ||
            BinaryPrimitives.ReadUInt32LittleEndian(bank0Get) != 1 ||
            BinaryPrimitives.ReadUInt32LittleEndian(bank0Get[4..]) != V2Version ||
            bank0Get[V2HeaderBytes] != 1)
            return null;
        byte selector = bank0Get[V2HeaderBytes + 0x22];
        if (allowUnoverriddenSelector ? (selector != V2UnoverriddenBank0Type && selector != V2Bank0Type) : selector != V2Bank0Type)
            return null;
        ReadOnlySpan<byte> rec = bank0Get.Slice(V2HeaderBytes, V2RecordBytes);
        return new(
            Word(rec, 0x08),
            Word(rec, 0x0C),
            Word(rec, 0x10),
            Word(rec, 0x14),
            Word(rec, V2RuntimeOverrideRelativeOffset));
    }

    public static PcfBank3Summary? ReadBank3Summary(ReadOnlySpan<byte> bank3Get)
    {
        if (bank3Get.Length < V2Bytes ||
            BinaryPrimitives.ReadUInt32LittleEndian(bank3Get) != 1 ||
            BinaryPrimitives.ReadUInt32LittleEndian(bank3Get[4..]) != V2Version ||
            bank3Get[V2HeaderBytes] != 1 ||
            bank3Get[V2HeaderBytes + 0x22] != V2Bank3Type)
            return null;
        ReadOnlySpan<byte> rec = bank3Get.Slice(V2HeaderBytes, V2RecordBytes);
        return new(
            IntWord(rec, 0x30),
            IntWord(rec, 0x34),
            IntWord(rec, 0x38),
            IntWord(rec, 0x3C));
    }

    /// <summary>
    /// Infers the active nominal mode GPU power ceiling strictly from NVIDIA-native telemetry
    /// by verifying PCF V2 Bank 0 composite limits against NVML constraints/default and Bank 3
    /// signed offsets using the verified nvpcf.sys 0x140016480/0x140016960/0x140017230 bounds.
    /// Bank 0 Target (rec+0x14) already equals clamp(round500(NVML Default + TGPA) + MAGA);
    /// never double-counts MAGA, never hardcodes OEM wattages, and never queries ACPI/OEM names.
    /// </summary>
    public static PowerLimitField<decimal> InferNominalModeCeiling(
        uint? nvmlDefaultMw,
        uint? nvmlMinMw,
        uint? nvmlMaxMw,
        PcfBank0Summary? bank0,
        PcfBank3Summary? bank3,
        int bank0Status = 0,
        int bank3Status = 0)
    {
        const string source = "PCF V2 Bank 0 Target (rec+0x14) reconciled with NVML Default + Bank 3 (TGPA/MAGA)";
        if (bank0Status != 0 || bank3Status != 0)
            return new(null, source, TelemetryConfidence.Unavailable,
                $"PCF V2 GET unavailable (Bank0 status={bank0Status}, Bank3 status={bank3Status}).");
        if (bank0 is null || bank3 is null)
            return new(null, source, TelemetryConfidence.Unavailable,
                "PCF Bank 0 or Bank 3 telemetry is unavailable.");
        if (nvmlDefaultMw is null or 0)
            return new(null, source, TelemetryConfidence.Unverified,
                "NVML default power limit is unavailable to cross-check PCF offsets.");
        if (bank3.SignedMagaMw < 0)
            return new(null, source, TelemetryConfidence.Unverified,
                $"Negative PCF Bank 3 MAGA offset ({bank3.SignedMagaMw} mW) cannot form a verified ceiling.");

        static long Round500(long mw) => mw <= 0 ? 0L : ((mw + 250L) / 500L) * 500L;

        long lower = nvmlMinMw ?? 0L;
        long upper = nvmlMaxMw ?? 10_000_000L;
        long clampedTgpa = Math.Clamp((long)bank3.SignedTgpaMw, 0L, 10_000_000L);
        long clampedMaga = Math.Clamp((long)bank3.SignedMagaMw, 5_000L, 25_000L);
        long clampedMiga = Math.Clamp((long)bank3.SignedMigaMw, -10_000_000L, 0L);
        long clampedTppa = Math.Clamp((long)bank3.SignedTppaMw, 5_000L, 10_000_000L);

        long expectedDefault = Math.Clamp(Round500((long)nvmlDefaultMw.Value + clampedTgpa), lower, upper);
        long expectedMin = Math.Clamp(Round500(Math.Max(0L, expectedDefault + clampedMiga)), lower, upper);
        long expectedTotal = Math.Max(expectedDefault, Round500(expectedDefault + clampedTppa));
        long expectedTarget = Math.Clamp(
            Round500(expectedDefault + clampedMaga),
            expectedMin,
            Math.Min(expectedTotal, upper));

        bool boundsValid = bank0.TargetMw > 0 && bank0.TargetMw >= lower && bank0.TargetMw <= upper;
        if (bank0.DefaultMw != expectedDefault || bank0.TargetMw != expectedTarget || !boundsValid)
            return new(null, source, TelemetryConfidence.Unverified,
                $"PCF Bank 0/3 telemetry failed NVML cross-check (Default {bank0.DefaultMw} vs {expectedDefault}, Target {bank0.TargetMw} vs {expectedTarget}).");

        bool fullMatch = bank0.MinMw == expectedMin && bank0.TotalMw == expectedTotal;
        return new(
            bank0.TargetMw / 1000m,
            source,
            fullMatch ? TelemetryConfidence.Verified : TelemetryConfidence.Observed,
            $"Inferred from Bank 0 Target ({bank0.TargetMw} mW) = clamp(NVML Default {nvmlDefaultMw.Value} + TGPA {bank3.SignedTgpaMw} + MAGA {bank3.SignedMagaMw}, [{lower}, {upper}]).");
    }

    public static PowerLimitField<decimal> InferOemModeCeiling(
        uint? nvmlDefaultMw,
        uint? nvmlMinMw,
        uint? nvmlMaxMw,
        PcfBank0Summary? bank0,
        PcfBank3Summary? bank3,
        int bank0Status = 0,
        int bank3Status = 0) =>
        InferNominalModeCeiling(nvmlDefaultMw, nvmlMinMw, nvmlMaxMw, bank0, bank3, bank0Status, bank3Status);

    public static (uint Total, uint Default, uint Min, uint Target, uint RuntimeOverride) ReadControllerSummary(
        ReadOnlySpan<byte> pcfGet, byte expectedType)
    {
        if (pcfGet.Length < V2Bytes ||
            BinaryPrimitives.ReadUInt32LittleEndian(pcfGet) != 1 ||
            BinaryPrimitives.ReadUInt32LittleEndian(pcfGet[4..]) != V2Version ||
            pcfGet[V2HeaderBytes] != 1 ||
            pcfGet[V2HeaderBytes + 0x22] != expectedType)
            throw new InvalidOperationException($"PCF GET reply did not match selected V2 type {expectedType}.");
        ReadOnlySpan<byte> rec = pcfGet.Slice(V2HeaderBytes, V2RecordBytes);
        return (Word(rec, 0x08), Word(rec, 0x0C), Word(rec, 0x10), Word(rec, 0x14), Word(rec, V2RuntimeOverrideRelativeOffset));
    }

    public static void ValidateBank5Baseline(ReadOnlySpan<byte> bank5Get, uint? expectedExistingOverrideMw = null)
    {
        if (bank5Get.Length < V2Bytes ||
            BinaryPrimitives.ReadUInt32LittleEndian(bank5Get) != 1 ||
            BinaryPrimitives.ReadUInt32LittleEndian(bank5Get[4..]) != V2Version)
            throw new InvalidOperationException("Bank 5 GET baseline did not have Mask=1 and V2 version 0x21640.");

        ReadOnlySpan<byte> rec = bank5Get.Slice(V2HeaderBytes, V2RecordBytes);
        if (rec[0x00] != 1 || rec[0x22] != V2Bank5Type || rec[0x24] != 0)
            throw new InvalidOperationException("Bank 5 GET baseline did not have Kind=1, Type=4, Reset=0.");

        uint currentOverride = Word(rec, V2RuntimeOverrideRelativeOffset);
        if (expectedExistingOverrideMw.HasValue && currentOverride != expectedExistingOverrideMw.Value)
            throw new InvalidOperationException(
                $"Bank 5 Runtime override baseline was {currentOverride} mW; expected {expectedExistingOverrideMw.Value} mW.");
    }

    private static uint Word(ReadOnlySpan<byte> span, int rel) => BinaryPrimitives.ReadUInt32LittleEndian(span[rel..]);
    private static int IntWord(ReadOnlySpan<byte> span, int rel) => BinaryPrimitives.ReadInt32LittleEndian(span[rel..]);

    public static byte[] PrepareBank5RuntimeOverride(ReadOnlySpan<byte> bank5Get, uint targetMw,
        uint? expectedExistingOverrideMw = 0)
    {
        if (targetMw is 0 or ClearOverrideSentinel)
            throw new ArgumentOutOfRangeException(nameof(targetMw), "Runtime GPU target must be finite milliwatts.");
        ValidateBank5Baseline(bank5Get, expectedExistingOverrideMw);
        return BuildMinimalBank5Type4Write(targetMw);
    }

    public static byte[] PrepareBank5RuntimeClear(ReadOnlySpan<byte> bank5Get,
        uint? expectedExistingOverrideMw = null)
    {
        ValidateBank5Baseline(bank5Get, expectedExistingOverrideMw);
        return BuildMinimalBank5Type4Write(ClearOverrideSentinel);
    }

    public static byte[] PrepareSleepSafeBank5RuntimeOverride(uint targetMw)
    {
        if (targetMw is 0 or ClearOverrideSentinel)
            throw new ArgumentOutOfRangeException(nameof(targetMw), "Runtime GPU target must be finite milliwatts.");
        return BuildMinimalBank5Type4Write(targetMw);
    }

    public static byte[] PrepareSleepSafeBank5RuntimeClear() =>
        BuildMinimalBank5Type4Write(ClearOverrideSentinel);

    public static void VerifyBank5Mutation(ReadOnlySpan<byte> bank5Before, ReadOnlySpan<byte> bank5After,
        uint expectedOverrideMw)
    {
        if (bank5Before.Length < V2Bytes || bank5After.Length < V2Bytes)
            throw new InvalidOperationException("Short Bank 5 GET buffer.");
        uint? observed = ReadBank5RuntimeOverrideMw(bank5After);
        if (observed != expectedOverrideMw)
            throw new IOException(
                $"Post-SET Bank 5 Runtime override read {observed?.ToString() ?? "null"} mW instead of expected {expectedOverrideMw} mW.");
        const int overrideAbs = V2HeaderBytes + V2RuntimeOverrideRelativeOffset;
        if (!bank5Before[..overrideAbs].SequenceEqual(bank5After[..overrideAbs]) ||
            !bank5Before[(overrideAbs + 4)..V2Bytes].SequenceEqual(bank5After[(overrideAbs + 4)..V2Bytes]))
            throw new IOException("Post-SET Bank 5 GET showed unexpected changes outside rec+0x80 (abs+0xC0).");
    }

    private static byte[] BuildMinimalBank5Type4Write(uint value)
    {
        byte[] packet = new byte[V2Bytes];
        BinaryPrimitives.WriteUInt32LittleEndian(packet.AsSpan(0), 1);
        BinaryPrimitives.WriteUInt32LittleEndian(packet.AsSpan(4), V2Version);
        packet[V2HeaderBytes + 0x00] = 1;
        packet[V2HeaderBytes + 0x22] = V2Bank5Type;
        BinaryPrimitives.WriteUInt32LittleEndian(packet.AsSpan(V2HeaderBytes + V2RuntimeOverrideRelativeOffset), value);
        return packet;
    }
}
