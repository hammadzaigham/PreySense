using System;

namespace PreySense.GameBar.Models
{
    public enum PerformanceMode
    {
        Eco = 0,
        Quiet = 1,
        Balanced = 2,
        Performance = 3,
        Turbo = 4
    }

    public enum FanMode
    {
        Auto = 0,
        Max = 1,
        Custom = 2
    }

    public sealed class TuningSnapshot
    {
        public static readonly int[] TauSteps = new int[]
        {
            0, 1, 2, 4, 8, 16, 32, 56, 64, 128, 256, 449
        };

        public static readonly string[] CpuBoostPolicies = new string[]
        {
            "Disabled",
            "Enabled",
            "Aggressive",
            "Efficient Enabled",
            "Efficient Aggressive",
            "Aggressive At Guaranteed",
            "Efficient Aggressive At Guaranteed"
        };

        public const int MinPowerWatts = 5;
        public const int MaxCpuPowerWatts = 300;
        public const int MaxGpuPowerWatts = 175;
        public const int PowerStepWatts = 5;
        public const int FactoryTauIndex = 7; // 56 s

        public PerformanceMode Mode { get; set; }
        public bool CpuBoostEnabled { get; set; }
        public int CpuBoostPolicyIndex { get; set; }
        public int CpuPl1Watts { get; set; }
        public int CpuPl2Watts { get; set; }
        public int CpuTauIndex { get; set; }
        public int GpuPowerLimitWatts { get; set; }
        public FanMode FanMode { get; set; }
        public int CustomCpuFanPercent { get; set; }
        public int CustomGpuFanPercent { get; set; }
        public bool ShowPerformanceOverlay { get; set; }

        public TuningSnapshot Clone()
        {
            return new TuningSnapshot
            {
                Mode = Mode,
                CpuBoostEnabled = CpuBoostEnabled,
                CpuBoostPolicyIndex = CpuBoostPolicyIndex,
                CpuPl1Watts = CpuPl1Watts,
                CpuPl2Watts = CpuPl2Watts,
                CpuTauIndex = CpuTauIndex,
                GpuPowerLimitWatts = GpuPowerLimitWatts,
                FanMode = FanMode,
                CustomCpuFanPercent = CustomCpuFanPercent,
                CustomGpuFanPercent = CustomGpuFanPercent,
                ShowPerformanceOverlay = ShowPerformanceOverlay
            };
        }

        public bool MatchesTuning(TuningSnapshot other)
        {
            if (other == null)
            {
                return false;
            }

            return Mode == other.Mode
                && CpuBoostEnabled == other.CpuBoostEnabled
                && CpuBoostPolicyIndex == other.CpuBoostPolicyIndex
                && CpuPl1Watts == other.CpuPl1Watts
                && CpuPl2Watts == other.CpuPl2Watts
                && CpuTauIndex == other.CpuTauIndex
                && GpuPowerLimitWatts == other.GpuPowerLimitWatts
                && FanMode == other.FanMode
                && CustomCpuFanPercent == other.CustomCpuFanPercent
                && CustomGpuFanPercent == other.CustomGpuFanPercent
                && ShowPerformanceOverlay == other.ShowPerformanceOverlay;
        }

        public static string FormatTau(int index)
        {
            if (index < 0 || index >= TauSteps.Length)
            {
                return "56 s";
            }

            int seconds = TauSteps[index];
            if (seconds <= 0)
            {
                return "Off";
            }

            if (seconds >= 449)
            {
                return "\u221E";
            }

            return seconds + " s";
        }

        public static TuningSnapshot CreateModeDefault(PerformanceMode mode)
        {
            switch (mode)
            {
                case PerformanceMode.Eco:
                    return new TuningSnapshot
                    {
                        Mode = PerformanceMode.Eco,
                        CpuBoostEnabled = false,
                        CpuBoostPolicyIndex = 0, // Disabled
                        CpuPl1Watts = 45,
                        CpuPl2Watts = 50,
                        CpuTauIndex = FactoryTauIndex,
                        GpuPowerLimitWatts = 60,
                        FanMode = FanMode.Auto,
                        CustomCpuFanPercent = 35,
                        CustomGpuFanPercent = 35,
                        ShowPerformanceOverlay = false
                    };

                case PerformanceMode.Quiet:
                    return new TuningSnapshot
                    {
                        Mode = PerformanceMode.Quiet,
                        CpuBoostEnabled = true,
                        CpuBoostPolicyIndex = 3, // Efficient Enabled
                        CpuPl1Watts = 55,
                        CpuPl2Watts = 140,
                        CpuTauIndex = FactoryTauIndex,
                        GpuPowerLimitWatts = 85,
                        FanMode = FanMode.Auto,
                        CustomCpuFanPercent = 45,
                        CustomGpuFanPercent = 45,
                        ShowPerformanceOverlay = false
                    };

                case PerformanceMode.Performance:
                    return new TuningSnapshot
                    {
                        Mode = PerformanceMode.Performance,
                        CpuBoostEnabled = true,
                        CpuBoostPolicyIndex = 2, // Aggressive
                        CpuPl1Watts = 75,
                        CpuPl2Watts = 140,
                        CpuTauIndex = FactoryTauIndex,
                        GpuPowerLimitWatts = 140,
                        FanMode = FanMode.Auto,
                        CustomCpuFanPercent = 70,
                        CustomGpuFanPercent = 70,
                        ShowPerformanceOverlay = false
                    };

                case PerformanceMode.Turbo:
                    return new TuningSnapshot
                    {
                        Mode = PerformanceMode.Turbo,
                        CpuBoostEnabled = true,
                        CpuBoostPolicyIndex = 6, // Efficient Aggressive At Guaranteed
                        CpuPl1Watts = 85,
                        CpuPl2Watts = 140,
                        CpuTauIndex = FactoryTauIndex,
                        GpuPowerLimitWatts = 175,
                        FanMode = FanMode.Max,
                        CustomCpuFanPercent = 100,
                        CustomGpuFanPercent = 100,
                        ShowPerformanceOverlay = false
                    };

                case PerformanceMode.Balanced:
                default:
                    return new TuningSnapshot
                    {
                        Mode = PerformanceMode.Balanced,
                        CpuBoostEnabled = true,
                        CpuBoostPolicyIndex = 4, // Efficient Aggressive
                        CpuPl1Watts = 65,
                        CpuPl2Watts = 140,
                        CpuTauIndex = FactoryTauIndex,
                        GpuPowerLimitWatts = 115,
                        FanMode = FanMode.Auto,
                        CustomCpuFanPercent = 55,
                        CustomGpuFanPercent = 55,
                        ShowPerformanceOverlay = false
                    };
            }
        }
    }
}
