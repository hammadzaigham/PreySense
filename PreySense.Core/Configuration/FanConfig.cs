using System;
using System.Linq;
using System.Text.Json.Serialization;
using PreySense.Mode;

namespace PreySense.Core.Configuration
{
    public sealed class FanConfig
    {
        [JsonPropertyOrder(1)]
        public bool UseSlider { get; set; }

        [JsonPropertyOrder(2)]
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public bool? CoolBoostEnabled { get; set; }

        [JsonPropertyOrder(3)]
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
        public FanCalibrationConfig? Calibration { get; set; }

        [JsonPropertyOrder(4)]
        public ModeFanCurveConfig Quiet { get; set; } = ModeFanCurveConfig.CreateDefaultQuiet();
        [JsonPropertyOrder(5)]
        public ModeFanCurveConfig Eco { get; set; } = ModeFanCurveConfig.CreateDefaultEco();
        [JsonPropertyOrder(6)]
        public ModeFanCurveConfig Balanced { get; set; } = ModeFanCurveConfig.CreateDefaultBalanced();
        [JsonPropertyOrder(7)]
        public ModeFanCurveConfig Performance { get; set; } = ModeFanCurveConfig.CreateDefaultPerformance();
        [JsonPropertyOrder(8)]
        public ModeFanCurveConfig Turbo { get; set; } = ModeFanCurveConfig.CreateDefaultTurbo();

        public FanConfig Clone() => new()
        {
            UseSlider = UseSlider,
            CoolBoostEnabled = CoolBoostEnabled,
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

    /// <summary>Persisted fan stage: separate CPU/GPU trip °C and boost percentages.</summary>
    public sealed class FanStageConfig
    {
        public int? CpuTempC { get; set; }
        public int? GpuTempC { get; set; }
        public int? CpuBoostPercent { get; set; }
        public int? GpuBoostPercent { get; set; }

        public FanStageConfig() { }

        public FanStageConfig Clone() => (FanStageConfig)MemberwiseClone();

        public FanStageConfig(FanStage stage)
        {
            CpuTempC = stage.CpuRiseC;
            GpuTempC = stage.GpuRiseC;
            CpuBoostPercent = stage.CpuBoostPercent;
            GpuBoostPercent = stage.GpuBoostPercent;
        }

        public FanStage ToFanStage()
        {
            var stage = new FanStage
            {
                CpuRiseC = CpuTempC ?? FanStage.DisabledTripCelsius,
                GpuRiseC = GpuTempC ?? FanStage.DisabledTripCelsius,
                CpuBoostPercent = Math.Clamp(CpuBoostPercent ?? 0, 0, 100),
                GpuBoostPercent = Math.Clamp(GpuBoostPercent ?? 0, 0, 100)
            };
            stage.Normalize();
            return stage;
        }
    }

    /// <summary>Persisted dynamic control point for one fan.</summary>
    public sealed class FanPointConfig
    {
        public int TempC { get; set; }
        public int BoostPercent { get; set; }

        public FanPointConfig() { }

        public FanPointConfig(FanControlPoint point)
        {
            TempC = point.TempC;
            BoostPercent = point.BoostPercent;
        }

        public FanPointConfig Clone() => (FanPointConfig)MemberwiseClone();

        public FanControlPoint ToControlPoint() => new()
        {
            TempC = Math.Clamp(TempC, 1, FanStage.DisabledTripCelsius - 1),
            BoostPercent = Math.Clamp(BoostPercent, 0, 100)
        };
    }

    public sealed class ModeFanCurveConfig
    {
        /// <summary>Fan control mode: 0 = Auto, 1 = Max, 2 = Custom.</summary>
        public int ControlMode { get; set; } = 0;

        /// <summary>Custom curve evaluation: 0 = Stepped (legacy), 1 = Linear (continuous).</summary>
        public int InterpolationMode { get; set; } = (int)FanCurveInterpolationMode.Linear;

        /// <summary>Cooling hysteresis in °C applied when reducing custom fan requests (0–10°C).</summary>
        public int HysteresisCelsius { get; set; } = FanCurveProfile.DefaultHysteresisCelsius;

        /// <summary>Delay in seconds before applying decreased custom fan requests (0–30s; 0 = Off).</summary>
        public int DecreaseDelaySeconds { get; set; } = FanCurveProfile.DefaultDecreaseDelaySeconds;

        public int ManualCpuBoostPercent { get; set; } = 0;

        public int ManualGpuBoostPercent { get; set; } = 0;

        public FanPointConfig[]? CpuPoints { get; set; }

        public FanPointConfig[]? GpuPoints { get; set; }

        private FanStageConfig[]? _stages;

        /// <summary>Reachable stages, including the terminal plateau; unused EC slots are omitted.</summary>
        public FanStageConfig[]? Stages
        {
            get => _stages;
            set
            {
                if (value is not { Length: > 0 }) { _stages = value; return; }
                int count = Math.Min(value.Length, FanCurveProfile.StageCount);
                for (int i = 0; i < count - 1; i++)
                {
                    var stage = value[i]?.ToFanStage();
                    if (stage is not null && !stage.HasActiveRise(false) && !stage.HasActiveRise(true))
                    {
                        count = i + 1;
                        break;
                    }
                }
                _stages = value.Length == count ? value : value[..count];
            }
        }

        public static ModeFanCurveConfig CreateDefaultQuiet() => FromProfile(FanCurveProfile.CreateDefault(0));
        public static ModeFanCurveConfig CreateDefaultEco() => FromProfile(FanCurveProfile.CreateDefault(6));
        public static ModeFanCurveConfig CreateDefaultBalanced() => FromProfile(FanCurveProfile.CreateDefault(1));
        public static ModeFanCurveConfig CreateDefaultPerformance() => FromProfile(FanCurveProfile.CreateDefault(4));
        public static ModeFanCurveConfig CreateDefaultTurbo() => FromProfile(FanCurveProfile.CreateDefault(5));

        private static ModeFanCurveConfig FromProfile(FanCurveProfile profile) => new()
        {
            ControlMode = (int)profile.ControlMode,
            InterpolationMode = (int)profile.InterpolationMode,
            HysteresisCelsius = profile.HysteresisCelsius,
            DecreaseDelaySeconds = profile.DecreaseDelaySeconds,
            ManualCpuBoostPercent = profile.ManualCpuBoostPercent,
            ManualGpuBoostPercent = profile.ManualGpuBoostPercent,
            CpuPoints = profile.CpuPoints.Select(p => new FanPointConfig(p)).ToArray(),
            GpuPoints = profile.GpuPoints.Select(p => new FanPointConfig(p)).ToArray(),
            Stages = profile.Stages.Select(s => new FanStageConfig(s)).ToArray()
        };

        public ModeFanCurveConfig Clone() => new()
        {
            ControlMode = ControlMode,
            InterpolationMode = InterpolationMode,
            HysteresisCelsius = HysteresisCelsius,
            DecreaseDelaySeconds = DecreaseDelaySeconds,
            ManualCpuBoostPercent = ManualCpuBoostPercent,
            ManualGpuBoostPercent = ManualGpuBoostPercent,
            CpuPoints = CpuPoints?.Select(p => p?.Clone()!).ToArray(),
            GpuPoints = GpuPoints?.Select(p => p?.Clone()!).ToArray(),
            _stages = _stages?.Select(s => s?.Clone()!).ToArray()
        };
    }
}
