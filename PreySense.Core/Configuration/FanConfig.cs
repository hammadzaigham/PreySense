using System;
using System.Linq;
using System.Text.Json.Serialization;
using PreySense.Mode;

namespace PreySense.Core.Configuration
{
    public sealed class FanConfig
    {
        [JsonPropertyOrder(1)]
        public int CustomMethod { get; set; } = (int)CustomFanControlMethod.Software;

        [JsonPropertyOrder(2)]
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public int? InterpolationMode { get; set; }

        [JsonPropertyOrder(3)]
        public int HysteresisCelsius { get; set; } = FanCurveProfile.DefaultHysteresisCelsius;

        [JsonPropertyOrder(4)]
        public int DecreaseDelaySeconds { get; set; } = FanCurveProfile.DefaultDecreaseDelaySeconds;

        [JsonPropertyOrder(5)]
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public bool? CoolBoostEnabled { get; set; }

        [JsonPropertyOrder(6)]
        public bool FirmwareLinkedTargets { get; set; }

        [JsonPropertyOrder(7)]
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public FanCalibrationConfig? Calibration { get; set; }

        [JsonPropertyOrder(8)]
        public ModeFanCurveConfig Quiet { get; set; } = ModeFanCurveConfig.CreateDefaultQuiet();
        [JsonPropertyOrder(9)]
        public ModeFanCurveConfig Eco { get; set; } = ModeFanCurveConfig.CreateDefaultEco();
        [JsonPropertyOrder(10)]
        public ModeFanCurveConfig Balanced { get; set; } = ModeFanCurveConfig.CreateDefaultBalanced();
        [JsonPropertyOrder(11)]
        public ModeFanCurveConfig Performance { get; set; } = ModeFanCurveConfig.CreateDefaultPerformance();
        [JsonPropertyOrder(12)]
        public ModeFanCurveConfig Turbo { get; set; } = ModeFanCurveConfig.CreateDefaultTurbo();

        public FanConfig Clone() => new()
        {
            CustomMethod = CustomMethod,
            InterpolationMode = InterpolationMode,
            HysteresisCelsius = HysteresisCelsius,
            DecreaseDelaySeconds = DecreaseDelaySeconds,
            CoolBoostEnabled = CoolBoostEnabled,
            FirmwareLinkedTargets = FirmwareLinkedTargets,
            Calibration = Calibration?.Clone(),
            Quiet = Quiet?.Clone()!,
            Eco = Eco?.Clone()!,
            Balanced = Balanced?.Clone()!,
            Performance = Performance?.Clone()!,
            Turbo = Turbo?.Clone()!
        };
    }

    public sealed class FanCalibrationConfig
    {
        public int? CpuMeasuredMaxRpm { get; set; }
        public int? GpuMeasuredMaxRpm { get; set; }
        public string? Model { get; set; }
        public string? BiosVersion { get; set; }
        public string? EcVersion { get; set; }
        public DateTimeOffset? MeasuredAtUtc { get; set; }

        public bool IsCompatibleWith(FanReferenceIdentity? identity)
        {
            if (identity is null)
                return false;
            if (!string.IsNullOrWhiteSpace(Model) && !string.IsNullOrWhiteSpace(identity.Model) &&
                !string.Equals(Model.Trim(), identity.Model.Trim(), StringComparison.OrdinalIgnoreCase))
                return false;
            if (!string.IsNullOrWhiteSpace(BiosVersion) && !string.IsNullOrWhiteSpace(identity.BiosVersion) &&
                !string.Equals(BiosVersion.Trim(), identity.BiosVersion.Trim(), StringComparison.OrdinalIgnoreCase))
                return false;
            if (!string.IsNullOrWhiteSpace(EcVersion) && !string.IsNullOrWhiteSpace(identity.EcVersion) &&
                !string.Equals(EcVersion.Trim(), identity.EcVersion.Trim(), StringComparison.OrdinalIgnoreCase))
                return false;
            return CpuMeasuredMaxRpm is > 0 || GpuMeasuredMaxRpm is > 0;
        }

        public FanCalibrationConfig Clone() => (FanCalibrationConfig)MemberwiseClone();
    }

    /// <summary>Persisted dynamic control point for one fan.</summary>
    public sealed class FanPointConfig
    {
        public int TempC { get; set; }
        public int BoostPercent { get; set; }

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public int? TargetRpm { get; set; }

        public FanPointConfig() { }

        public FanPointConfig(FanControlPoint point)
        {
            TempC = point.TempC;
            BoostPercent = point.BoostPercent;
            TargetRpm = point.TargetRpm;
        }

        public FanPointConfig Clone() => (FanPointConfig)MemberwiseClone();

        public FanControlPoint ToControlPoint() => new()
        {
            TempC = Math.Clamp(TempC, 1, FanStage.DisabledTripCelsius - 1),
            BoostPercent = Math.Clamp(BoostPercent, 0, 100),
            TargetRpm = TargetRpm is int rpm ? Math.Clamp(rpm, 0, ushort.MaxValue) : null
        };
    }

    public sealed class ModeFanCurveConfig
    {
        /// <summary>Fan control mode: 0 = Auto, 1 = Max, 2 = Custom.</summary>
        public int ControlMode { get; set; } = 0;

        public int LeadInCpuBoostPercent { get; set; } = 0;

        public int LeadInGpuBoostPercent { get; set; } = 0;

        public int? WmiCpuBoostPercent { get; set; }
        public int? WmiGpuBoostPercent { get; set; }
        public FanPointConfig[]? CpuPoints { get; set; }

        public FanPointConfig[]? GpuPoints { get; set; }

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public SoftwareCoolingPoint[]? SoftwareCoolingPoints { get; set; }

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public FanPointConfig[]? UnifiedNativePoints { get; set; }

        public int NativeLeadInPercent { get; set; } = 0;
        public int NativeHysteresisCelsius { get; set; } = FanCurveProfile.DefaultHysteresisCelsius;
        public int NativeTransitionCounter { get; set; } = 0xFF;
        public bool NativeFilterEnabled { get; set; } = true;

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public NativeEcStageConfig[]? NativeStages { get; set; }

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public int? NativeCustomCpuCeilingRpm { get; set; }

        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public int? NativeCustomGpuCeilingRpm { get; set; }

        public static ModeFanCurveConfig CreateDefaultQuiet() => CreateEmptyModeDefault();
        public static ModeFanCurveConfig CreateDefaultEco() => CreateEmptyModeDefault();
        public static ModeFanCurveConfig CreateDefaultBalanced() => CreateEmptyModeDefault();
        public static ModeFanCurveConfig CreateDefaultPerformance() => CreateEmptyModeDefault();
        public static ModeFanCurveConfig CreateDefaultTurbo() => CreateEmptyModeDefault();

        private static ModeFanCurveConfig CreateEmptyModeDefault() => new()
        {
            ControlMode = (int)FanControlMode.Auto
        };

        public ModeFanCurveConfig Clone() => new()
        {
            ControlMode = ControlMode,
            LeadInCpuBoostPercent = LeadInCpuBoostPercent,
            LeadInGpuBoostPercent = LeadInGpuBoostPercent,
            WmiCpuBoostPercent = WmiCpuBoostPercent,
            WmiGpuBoostPercent = WmiGpuBoostPercent,
            CpuPoints = CpuPoints?.Select(p => p?.Clone()!).ToArray(),
            GpuPoints = GpuPoints?.Select(p => p?.Clone()!).ToArray(),
            SoftwareCoolingPoints = SoftwareCoolingPoints?.Select(point => point?.Copy()!).ToArray(),
            UnifiedNativePoints = UnifiedNativePoints?.Select(p => p?.Clone()!).ToArray(),
            NativeLeadInPercent = NativeLeadInPercent,
            NativeHysteresisCelsius = NativeHysteresisCelsius,
            NativeTransitionCounter = NativeTransitionCounter,
            NativeFilterEnabled = NativeFilterEnabled,
            NativeStages = NativeStages?.Select(s => s?.Copy()!).ToArray(),
            NativeCustomCpuCeilingRpm = NativeCustomCpuCeilingRpm,
            NativeCustomGpuCeilingRpm = NativeCustomGpuCeilingRpm
        };
    }
}
