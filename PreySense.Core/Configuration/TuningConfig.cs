using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json.Serialization;

namespace PreySense.Core.Configuration
{
    public sealed class TuningConfig : IJsonOnDeserialized
    {
        /// <summary>Preserves unrecognized settings when a newer file is edited by this build.</summary>
        [JsonExtensionData]
        public Dictionary<string, System.Text.Json.JsonElement>? AdditionalSettings { get; set; }

        void IJsonOnDeserialized.OnDeserialized()
        {
            if (AdditionalSettings is null) return;
            foreach (string key in AdditionalSettings.Keys.ToArray())
            {
                if (key.Equals("ApplyProchotOffset", StringComparison.OrdinalIgnoreCase)
                    || key.Equals("ProchotOffsetCelsius", StringComparison.OrdinalIgnoreCase)
                    || key.Equals("FactoryProchotOffsetCelsius", StringComparison.OrdinalIgnoreCase)
                    || key.Equals("FactoryProchotOffsetLocked", StringComparison.OrdinalIgnoreCase)
                    || key.Equals("FactoryTjMaxCelsius", StringComparison.OrdinalIgnoreCase))
                    AdditionalSettings.Remove(key);
            }
        }

        /// <summary>Master toggle: Enable CPU Power Limit Control across all performance modes.</summary>
        [JsonPropertyOrder(2)]
        public bool EnableCpuPowerLimitControl { get; set; } = true;

        /// <summary>Master toggle: Enable GPU Power Limit Control across all performance modes.</summary>
        [JsonPropertyOrder(3)]
        public bool EnableGpuPowerLimitControl { get; set; } = true;

        /// <summary>Apply each selected mode's CPU boost policy on every mode change.</summary>
        public bool EnableCpuBoostTuningControl { get; set; } = true;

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

        /// <summary>
        /// True when all five modes have valid CPU factory limits. GPU ERM4 fields may be
        /// </summary>
        [JsonIgnore]
        public bool HasFactoryDefaults => new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" }
            .All(name => FactoryDefaults != null && FactoryDefaults.TryGetValue(name, out var profile)
                && profile != null && HasValidFactoryCpu(profile));

        [JsonIgnore]
        public bool HasFactoryGpuProfiles => Erm4GpuProfilesSupported != false && HasFactoryDefaults && FactoryDefaults.Values.All(p => p.GpuWatts is > 0);

        private static bool HasValidFactoryCpu(ModeTuningConfig profile) =>
            profile.CpuPl1Watts is >= 5 and <= 300
            && profile.CpuPl2Watts is >= 5 and <= 300 && profile.CpuPl2Watts >= profile.CpuPl1Watts
            && profile.TauSeconds is >= 0 and <= 449;

        [JsonIgnore]
        public bool HasFactoryStaticCpuLimits =>
            FactoryStaticCpuPl1Watts is >= 5 and <= 300
            && FactoryStaticCpuPl2Watts is >= 5 and <= 300
            && FactoryStaticCpuPl2Watts >= FactoryStaticCpuPl1Watts;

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
            EnableCpuPowerLimitControl = EnableCpuPowerLimitControl,
            EnableGpuPowerLimitControl = EnableGpuPowerLimitControl,
            EnableCpuBoostTuningControl = EnableCpuBoostTuningControl,
            GpuBasePowerWatts = GpuBasePowerWatts,
            Erm4GpuProfilesSupported = Erm4GpuProfilesSupported,
            FactoryStaticCpuPl1Watts = FactoryStaticCpuPl1Watts,
            FactoryStaticCpuPl2Watts = FactoryStaticCpuPl2Watts,
            FactoryDefaults = FactoryDefaults?.ToDictionary(kvp => kvp.Key, kvp => kvp.Value?.Clone()!)!,
            AdapterPowerLimitWatts = AdapterPowerLimitWatts,
            Quiet = Quiet?.Clone()!,
            Eco = Eco?.Clone()!,
            Balanced = Balanced?.Clone()!,
            Performance = Performance?.Clone()!,
            Turbo = Turbo?.Clone()!
        };
    }

    public sealed class ModeTuningConfig : IJsonOnDeserialized
    {
        /// <summary>Preserves unrecognized settings when a newer file is edited by this build.</summary>
        [JsonExtensionData]
        public Dictionary<string, System.Text.Json.JsonElement>? AdditionalSettings { get; set; }

        void IJsonOnDeserialized.OnDeserialized()
        {
            if (AdditionalSettings is null) return;
            foreach (string key in AdditionalSettings.Keys.ToArray())
            {
                if (key.Equals("GpuRuntimeLimitWatts", StringComparison.OrdinalIgnoreCase)
                    || key.Equals("GpuDeltaWatts", StringComparison.OrdinalIgnoreCase)
                    || key.Equals("GpuDynamicBoostWatts", StringComparison.OrdinalIgnoreCase)
                    || key.Equals("PlatformPowerOffsetWatts", StringComparison.OrdinalIgnoreCase))
                    AdditionalSettings.Remove(key);
            }
        }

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

        /// <summary>Apply the independent ERM4 GPU offsets for this mode.</summary>
        public bool ApplyGpuLimits { get; set; }

        public int? GpuPowerCapWatts { get; set => field = value is >= 1 and < 5 ? 5 : value; }
    }
}
