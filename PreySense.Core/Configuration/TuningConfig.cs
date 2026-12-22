using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json.Serialization;

namespace PreySense.Core.Configuration
{
    public sealed class TuningConfig
    {
        /// <summary>Preserves unrecognized settings when a newer file is edited by this build.</summary>
        [JsonExtensionData]
        public Dictionary<string, System.Text.Json.JsonElement>? AdditionalSettings { get; set; }

        /// <summary>Hardware default power limit in Watts detected via NVML or factory calibration.</summary>
        [JsonPropertyOrder(8)]
        public int? GpuBasePowerWatts { get; set; }

        /// <summary>Whether factory calibration found the Acer ERM4 GPU profile table.</summary>
        public bool? Erm4GpuProfilesSupported { get; set; }

        /// <summary>Global static CPU PL1 from MSR 0x610 at calibration (RAPL package floor).</summary>
        [JsonPropertyOrder(12)]
        public int? FactoryStaticCpuPl1Watts { get; set; }

        /// <summary>Global static CPU PL2 from MSR 0x610 at calibration (RAPL package floor).</summary>
        [JsonPropertyOrder(13)]
        public int? FactoryStaticCpuPl2Watts { get; set; }

        /// <summary>Driver-read factory profiles, saved only after all five modes were captured.</summary>
        [JsonPropertyOrder(14)]
        public Dictionary<string, ModeTuningConfig> FactoryDefaults { get; set; } = new();

        /// <summary>Requested EC ACTP adapter power-limit preset in Watts (180, 230, or 330).</summary>
        [JsonPropertyOrder(15)]
        public int? AdapterPowerLimitWatts { get; set; }

        /// <summary>Tracks migration of legacy 330 W (0x0A -> 0x09) ACTP preset configs across SchemaVersion 4 builds.</summary>
        [JsonPropertyOrder(16)]
        public int AdapterPowerPresetVersion { get; set; }

        /// <summary>Highest higher-than-factory ACTP wattage explicitly confirmed by the user for a rated adapter.</summary>
        [JsonPropertyOrder(19)]
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public int? AdapterPowerLimitConfirmedWatts { get; set; }

        /// <summary>Persisted ownership snapshot of Windows processor policy values modified by PreySense.</summary>
        [JsonPropertyOrder(17)]
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public ProcessorPolicySnapshotState? ProcessorPolicySnapshot { get; set; }

        /// <summary>Persisted state and backup metadata for granular Intel EPO DriverData overrides.</summary>
        [JsonPropertyOrder(18)]
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public IntelEpoOverrideState? IntelEpoOverride { get; set; }

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public CpuThermalLimitSettings? CpuThermalLimit { get; set; }

        private static readonly string[] CoreFactoryModeNames = { "Quiet", "Balanced", "Performance", "Turbo" };
        private static readonly string[] AllFactoryModeNames = { "Eco", "Quiet", "Balanced", "Performance", "Turbo" };

        /// <summary>
        /// True when all firmware-required modes have valid CPU factory limits (models without Eco
        /// require Quiet, Balanced, Performance, and Turbo).
        /// </summary>
        [JsonIgnore]
        public bool HasFactoryDefaults => HasValidModes(CoreFactoryModeNames) && AllPresentKnownModesValid();

        public bool HasFactoryDefaultsFor(IReadOnlyCollection<byte>? supportedModes)
        {
            if (!HasFactoryDefaults)
                return false;
            if (supportedModes is not { Count: > 0 } || !supportedModes.Any(m => m == 0x06))
                return true;
            return FactoryDefaults.TryGetValue("Eco", out var eco) && eco != null && HasValidFactoryCpu(eco);
        }

        private bool HasValidModes(IEnumerable<string> modeNames) =>
            FactoryDefaults != null && modeNames.All(name =>
                FactoryDefaults.TryGetValue(name, out var profile) && profile != null && HasValidFactoryCpu(profile));

        private bool AllPresentKnownModesValid() =>
            FactoryDefaults != null && AllFactoryModeNames.All(name =>
                !FactoryDefaults.TryGetValue(name, out var profile) || (profile != null && HasValidFactoryCpu(profile)));

        [JsonIgnore]
        public bool HasFactoryGpuProfiles => Erm4GpuProfilesSupported != false && HasFactoryDefaults && FactoryDefaults.Values.All(p => p.GpuWatts is > 0);

        private static bool HasValidFactoryCpu(ModeTuningConfig profile) =>
            profile.CpuPl1Watts is >= 5 and <= 1000
            && profile.CpuPl2Watts is >= 5 and <= 1000
            && profile.TauSeconds is >= 0 and <= 449;

        [JsonIgnore]
        public bool HasFactoryStaticCpuLimits =>
            FactoryStaticCpuPl1Watts is >= 5 and <= 1000
            && FactoryStaticCpuPl2Watts is >= 5 and <= 1000;

        [JsonPropertyOrder(2)]
        public ModeTuningConfig Quiet { get; set; } = new();

        [JsonPropertyOrder(3)]
        public ModeTuningConfig Eco { get; set; } = new();

        [JsonPropertyOrder(4)]
        public ModeTuningConfig Balanced { get; set; } = new();

        [JsonPropertyOrder(5)]
        public ModeTuningConfig Performance { get; set; } = new();

        [JsonPropertyOrder(6)]
        public ModeTuningConfig Turbo { get; set; } = new();

        public TuningConfig Clone() => new()
        {
            AdditionalSettings = AdditionalSettings is not null ? new Dictionary<string, System.Text.Json.JsonElement>(AdditionalSettings) : null,
            GpuBasePowerWatts = GpuBasePowerWatts,
            Erm4GpuProfilesSupported = Erm4GpuProfilesSupported,
            FactoryStaticCpuPl1Watts = FactoryStaticCpuPl1Watts,
            FactoryStaticCpuPl2Watts = FactoryStaticCpuPl2Watts,
            FactoryDefaults = FactoryDefaults?.ToDictionary(kvp => kvp.Key, kvp => kvp.Value?.Clone()!)!,
            AdapterPowerLimitWatts = AdapterPowerLimitWatts,
            AdapterPowerPresetVersion = AdapterPowerPresetVersion,
            AdapterPowerLimitConfirmedWatts = AdapterPowerLimitConfirmedWatts,
            ProcessorPolicySnapshot = ProcessorPolicySnapshot?.Clone(),
            IntelEpoOverride = IntelEpoOverride?.Clone(),
            CpuThermalLimit = CpuThermalLimit,
            Quiet = Quiet?.Clone()!,
            Eco = Eco?.Clone()!,
            Balanced = Balanced?.Clone()!,
            Performance = Performance?.Clone()!,
            Turbo = Turbo?.Clone()!
        };
    }

    public sealed class ModeTuningConfig
    {
        public PreySense.Mode.WindowsPowerMode? WindowsPowerMode { get; set; }

        /// <summary>Preserves unrecognized settings when a newer file is edited by this build.</summary>
        [JsonExtensionData]
        public Dictionary<string, System.Text.Json.JsonElement>? AdditionalSettings { get; set; }

        public ModeTuningConfig Clone()
        {
            var copy = (ModeTuningConfig)MemberwiseClone();
            copy.AdditionalSettings = AdditionalSettings is not null
                ? new Dictionary<string, System.Text.Json.JsonElement>(AdditionalSettings)
                : null;
            return copy;
        }

        [JsonIgnore]
        public bool HasCpuLimitValues => CpuPl1Watts.HasValue && CpuPl2Watts.HasValue && TauSeconds.HasValue;

        /// <summary>True when at least one apply flag or custom GPU target is active.</summary>
        [JsonIgnore]
        public bool HasValues =>
            (ApplyCpuLimits || ApplyGpuLimits || GpuPowerCapWatts.HasValue)
            && (!ApplyCpuLimits || HasCpuLimitValues);

        [JsonIgnore]
        public bool HasProcessorPolicyValues =>
            CpuPCoreMaxFrequencyMhz.HasValue || CpuECoreMaxFrequencyMhz.HasValue;

        /// <summary>Windows PERFBOOSTMODE 0–6 from <see cref="CpuBoostMode"/>, or legacy on/off <see cref="CpuBoost"/>.</summary>
        [JsonIgnore]
        public int? EffectiveCpuBoostMode =>
            CpuBoostMode is >= 0 and <= 6 ? CpuBoostMode
            : CpuBoost == true ? 1
            : CpuBoost == false ? 0
            : null;

        /// <summary>CPU Long-term power limit (PL1) in Watts.</summary>
        [JsonPropertyOrder(1)]
        public int? CpuPl1Watts { get; set; }

        /// <summary>CPU Short-term burst power limit (PL2) in Watts.</summary>
        [JsonPropertyOrder(2)]
        public int? CpuPl2Watts { get; set; }

        /// <summary>CPU Tau burst duration in seconds (0-449).</summary>
        [JsonPropertyName("CpuTurboTimeLimitSeconds")]
        [JsonPropertyOrder(3)]
        public int? TauSeconds { get; set; }

        /// <summary>Legacy on/off boost flag. Prefer <see cref="CpuBoostMode"/>.</summary>
        [JsonPropertyOrder(5)]
        public bool? CpuBoost { get; set; }

        /// <summary>Per-mode Windows PERFBOOSTMODE (0 Disabled … 6 Efficient Aggressive At Guaranteed).</summary>
        [JsonPropertyOrder(4)]
        public int? CpuBoostMode { get; set; }

        /// <summary>Nominal GPU power reference from a verified baseline and offsets; not an enforced limit.</summary>
        [JsonPropertyName("GpuNominalPowerWatts")]
        [JsonPropertyOrder(10)]
        public int? GpuWatts { get; set; }

        /// <summary>Apply CPU limits flag for this profile.</summary>
        [JsonPropertyOrder(0)]
        public bool ApplyCpuLimits { get; set; } = false;

        /// <summary>Apply the selected Windows CPU boost policy independently of power limits.</summary>
        public bool ApplyCpuBoost { get; set; }

        public bool ApplyCpuProcessorPolicy { get; set; }

        /// <summary>Maximum P-core frequency in MHz. Zero is unlimited; null leaves the setting unchanged.</summary>
        public int? CpuPCoreMaxFrequencyMhz { get; set; }

        /// <summary>Maximum E-core frequency in MHz. Zero is unlimited; null leaves the setting unchanged.</summary>
        public int? CpuECoreMaxFrequencyMhz { get; set; }

        /// <summary>Apply the independent ERM4 GPU offsets for this mode.</summary>
        public bool ApplyGpuLimits { get; set; }

        /// <summary>Apply the selected Windows Power Mode for this profile.</summary>
        public bool ApplyWindowsPowerMode { get; set; } = true;

        public int? GpuPowerCapWatts { get; set => field = value is >= 1 and < 5 ? 5 : value; }
    }

    public sealed class ProcessorPolicySnapshotState
    {
        public List<ProcessorPolicySnapshotEntryState> Entries { get; set; } = new();
        public bool RefreshPending { get; set; }

        public ProcessorPolicySnapshotState Clone() => new()
        {
            Entries = Entries?
                .Where(e => e is not null)
                .Select(e => e with
                {
                    Ac = e.Ac is null ? null : e.Ac with { },
                    Dc = e.Dc is null ? null : e.Dc with { }
                })
                .ToList() ?? new(),
            RefreshPending = RefreshPending
        };

        public static bool AreEqual(ProcessorPolicySnapshotState? left, ProcessorPolicySnapshotState? right)
        {
            if (ReferenceEquals(left, right))
                return true;
            if (left is null || right is null)
                return false;
            if (left.RefreshPending != right.RefreshPending)
                return false;

            var leftEntries = left.Entries ?? [];
            var rightEntries = right.Entries ?? [];
            return leftEntries.SequenceEqual(rightEntries);
        }
    }

    public sealed record ProcessorPolicySnapshotEntryState
    {
        public Guid Scheme { get; set; }
        public Guid Setting { get; set; }

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public ProcessorPolicyOwnedValueState? Ac { get; set; }

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public ProcessorPolicyOwnedValueState? Dc { get; set; }
    }

    public sealed record ProcessorPolicyOwnedValueState
    {
        public uint Original { get; set; }
        public uint Applied { get; set; }

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public uint? PriorApplied { get; set; }
    }

    public sealed class IntelEpoOverrideState
    {
        public string SourceDriverStorePath { get; set; } = string.Empty;
        public string SourceOemSha256 { get; set; } = string.Empty;
        public string GeneratedOverrideSha256 { get; set; } = string.Empty;
        public bool HadPreExistingExternalOverride { get; set; }

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public string? PreExistingExternalOverrideBase64 { get; set; }

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
        public bool PendingApply { get; set; }

        public IntelEpoOverrideState Clone() => new()
        {
            SourceDriverStorePath = SourceDriverStorePath,
            SourceOemSha256 = SourceOemSha256,
            GeneratedOverrideSha256 = GeneratedOverrideSha256,
            HadPreExistingExternalOverride = HadPreExistingExternalOverride,
            PreExistingExternalOverrideBase64 = PreExistingExternalOverrideBase64,
            PendingApply = PendingApply
        };

        public static bool AreEqual(IntelEpoOverrideState? left, IntelEpoOverrideState? right)
        {
            if (ReferenceEquals(left, right))
                return true;
            if (left is null || right is null)
                return false;

            return string.Equals(left.SourceDriverStorePath, right.SourceDriverStorePath, StringComparison.OrdinalIgnoreCase)
                && string.Equals(left.SourceOemSha256, right.SourceOemSha256, StringComparison.OrdinalIgnoreCase)
                && string.Equals(left.GeneratedOverrideSha256, right.GeneratedOverrideSha256, StringComparison.OrdinalIgnoreCase)
                && left.HadPreExistingExternalOverride == right.HadPreExistingExternalOverride
                && string.Equals(left.PreExistingExternalOverrideBase64, right.PreExistingExternalOverrideBase64, StringComparison.Ordinal)
                && left.PendingApply == right.PendingApply;
        }
    }
}
