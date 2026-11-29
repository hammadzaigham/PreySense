using System;
using System.Linq;
using System.Text.Json.Serialization;
using PreySense.Mode;

namespace PreySense.Core.Configuration
{
    public sealed class FanConfig
    {
        /// <summary>CPU fan RPM corresponding to 100% duty; configurable per laptop.</summary>
        [JsonPropertyOrder(7)]
        public bool UseSlider { get; set; }

        public int CpuMaxRpm { get; set; } = 6400;

        /// <summary>GPU fan RPM corresponding to 100% duty; configurable per laptop.</summary>
        [JsonPropertyOrder(8)]
        public int GpuMaxRpm { get; set; } = 6400;

        [JsonPropertyOrder(2)]
        public ModeFanCurveConfig Quiet { get; set; } = ModeFanCurveConfig.CreateDefaultQuiet();
        [JsonPropertyOrder(3)]
        public ModeFanCurveConfig Eco { get; set; } = ModeFanCurveConfig.CreateDefaultEco();
        [JsonPropertyOrder(4)]
        public ModeFanCurveConfig Balanced { get; set; } = ModeFanCurveConfig.CreateDefaultBalanced();
        [JsonPropertyOrder(5)]
        public ModeFanCurveConfig Performance { get; set; } = ModeFanCurveConfig.CreateDefaultPerformance();
        [JsonPropertyOrder(6)]
        public ModeFanCurveConfig Turbo { get; set; } = ModeFanCurveConfig.CreateDefaultTurbo();

        public FanConfig Clone() => new()
        {
            UseSlider = UseSlider,
            CpuMaxRpm = CpuMaxRpm,
            GpuMaxRpm = GpuMaxRpm,
            Quiet = Quiet?.Clone()!,
            Eco = Eco?.Clone()!,
            Balanced = Balanced?.Clone()!,
            Performance = Performance?.Clone()!,
            Turbo = Turbo?.Clone()!
        };
    }

    /// <summary>Persisted fan stage: separate CPU/GPU trip °C and duties. No fall/RPM fields.</summary>
    public sealed class FanStageConfig
    {
        public int? CpuTempC { get; set; }
        public int? GpuTempC { get; set; }
        public int? CpuDutyPercent { get; set; }
        public int? GpuDutyPercent { get; set; }

        // Legacy fields — read for migration only; omitted when writing defaults (0).
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
        public int? DutyPercent { get; set; }
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
        public int CpuRiseC { get; set; }
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
        public int CpuFallC { get; set; }
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
        public int GpuRiseC { get; set; }
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
        public int GpuFallC { get; set; }
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
        public int CpuTargetRpm { get; set; }
        [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingDefault)]
        public int GpuTargetRpm { get; set; }

        public FanStageConfig() { }

        public FanStageConfig Clone() => (FanStageConfig)MemberwiseClone();

        public FanStageConfig(FanStage stage)
        {
            CpuTempC = stage.CpuRiseC;
            GpuTempC = stage.GpuRiseC;
            CpuDutyPercent = stage.CpuDutyPercent;
            GpuDutyPercent = stage.GpuDutyPercent;
        }

        public FanStage ToFanStage(int cpuMaxRpm = FanStage.CpuMaxRpm, int gpuMaxRpm = FanStage.GpuMaxRpm)
        {
            cpuMaxRpm = Math.Clamp(cpuMaxRpm, 1, ushort.MaxValue);
            gpuMaxRpm = Math.Clamp(gpuMaxRpm, 1, ushort.MaxValue);
            int cpuTemp = CpuTempC ?? (CpuRiseC != 0 ? CpuRiseC : FanStage.DisabledTripCelsius);
            int gpuTemp = GpuTempC ?? (GpuRiseC != 0 ? GpuRiseC : FanStage.DisabledTripCelsius);
            int cpuDuty = CpuDutyPercent
                ?? DutyPercent
                ?? FanStage.RpmToDuty(CpuTargetRpm, cpuMaxRpm);
            int gpuDuty = GpuDutyPercent
                ?? DutyPercent
                ?? FanStage.RpmToDuty(GpuTargetRpm, gpuMaxRpm);

            var stage = new FanStage
            {
                CpuRiseC = cpuTemp, GpuRiseC = gpuTemp,
                CpuMaximumRpm = cpuMaxRpm, GpuMaximumRpm = gpuMaxRpm
            };
            stage.SetDuty(gpu: false, cpuDuty);
            stage.SetDuty(gpu: true, gpuDuty);
            stage.Normalize();
            return stage;
        }
    }

    public sealed class ModeFanCurveConfig
    {
        /// <summary>Fan control mode: 0 = Auto, 1 = Max, 2 = Custom.</summary>
        public int ControlMode { get; set; } = 0;

        public bool UseSlider { get; set; }

        public int ManualCpuDutyPercent { get; set; } = 0;

        public int ManualGpuDutyPercent { get; set; } = 0;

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
            UseSlider = profile.UseSlider,
            ManualCpuDutyPercent = profile.ManualCpuDutyPercent,
            ManualGpuDutyPercent = profile.ManualGpuDutyPercent,
            Stages = profile.Stages.Select(s => new FanStageConfig(s)).ToArray()
        };

        public ModeFanCurveConfig Clone() => new()
        {
            ControlMode = ControlMode,
            UseSlider = UseSlider,
            ManualCpuDutyPercent = ManualCpuDutyPercent,
            ManualGpuDutyPercent = ManualGpuDutyPercent,
            _stages = _stages?.Select(s => s?.Clone()!).ToArray()
        };
    }
}
