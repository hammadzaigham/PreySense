using System;

namespace PreySense.Core.Driver
{
    public class CpuPowerLimitConfiguration
    {
        private const double RaplTimeUnitSeconds = 1.0 / 1024.0;
        public const int InfiniteTauSliderValue = 449;
        public const byte InfiniteTauEncodedValue = 0x7F;
        public const int FactoryTauSeconds = 56;

        // Equal slider notches. 56 stays between 32 and 64 so the factory window is exact.
        // The notch after 256 is infinity.
        public static readonly int[] TauSliderSteps =
        [
            0, 1, 2, 4, 8, 16, 32, FactoryTauSeconds, 64, 128, 256, InfiniteTauSliderValue
        ];

        public static int TauSliderMaximum => TauSliderSteps.Length - 1;

        public static int SnapTauSelection(int seconds)
        {
            if (seconds >= InfiniteTauSliderValue || seconds > 256)
                return InfiniteTauSliderValue;

            int best = TauSliderSteps[0];
            int bestDistance = int.MaxValue;
            foreach (int step in TauSliderSteps)
            {
                if (step >= InfiniteTauSliderValue)
                    continue;
                int distance = Math.Abs(step - seconds);
                if (distance < bestDistance)
                {
                    bestDistance = distance;
                    best = step;
                }
            }
            return best;
        }

        public static int TauStepIndex(int seconds)
        {
            int snapped = SnapTauSelection(seconds);
            for (int i = 0; i < TauSliderSteps.Length; i++)
            {
                if (TauSliderSteps[i] == snapped)
                    return i;
            }
            return 0;
        }

        public static int TauSecondsForIndex(int index) =>
            TauSliderSteps[Math.Clamp(index, 0, TauSliderSteps.Length - 1)];

        public static string FormatTauSelection(int sliderValue) =>
            sliderValue <= 0 ? "Off"
            : sliderValue >= InfiniteTauSliderValue ? "∞"
            : $"{sliderValue} s";

        public static byte EncodeTauSeconds(int seconds)
        {
            // "Off" (0) is the shortest stored RAPL window — never write encoded 0 (no-op).
            if (seconds <= 0)
                return 0x01;

            double target = Math.Clamp(seconds, 1, 65535);
            byte best = 0;
            double bestError = double.MaxValue;
            for (int fraction = 0; fraction < 4; fraction++)
            {
                for (int exponent = 0; exponent < 32; exponent++)
                {
                    double candidate = Math.Pow(2, exponent) * (1.0 + fraction / 4.0) * RaplTimeUnitSeconds;
                    double error = Math.Abs(candidate - target);
                    if (error < bestError)
                    {
                        bestError = error;
                        best = (byte)((fraction << 5) | exponent);
                    }
                }
            }
            return best;
        }

        public static double DecodeTauSeconds(byte encoded)
        {
            int exponent = encoded & 0x1F;
            int fraction = (encoded >> 5) & 0x03;
            return Math.Round(Math.Pow(2, exponent) * (1.0 + fraction / 4.0) * RaplTimeUnitSeconds, 2);
        }

        // Factory AC Hardware Constants from PHN16S-71 ERM4 EC Table (0xFE8004A0)
        // Quiet:    55W / 140W
        // Eco:      45W / 50W
        // Balanced: 65W / 140W
        // Perf:     75W / 140W
        // Turbo:    85W / 140W
        // Tau:      0x6F (56 s). RAPL window = 2^Y * (1 + F/4) / 1024.
        public const int FactoryQuietPl1 = 55;
        public const int FactoryQuietPl2 = 140;
        // Acer Eco M5 profile, verified by forcing a firmware profile reload and
        // reading the firmware CPU power table on the verified hardware.
        public const int FactoryEcoPl1 = 45;
        public const int FactoryEcoPl2 = 50;

        public const int FactoryBalancedPl1 = 65;
        public const int FactoryBalancedPl2 = 140;

        public const int FactoryPerformancePl1 = 75;
        public const int FactoryPerformancePl2 = 140;

        public const int FactoryTurboPl1 = 85;
        public const int FactoryTurboPl2 = 140;

        public const int MaxPowerLimitWatts = 300;
        public const int MinPowerLimitWatts = 5;

        /// <summary>Clamps PL1 within PreySense's supported configuration envelope.</summary>
        public static int ClampPl1Watts(int pl1Watts) =>
            Math.Clamp(pl1Watts, MinPowerLimitWatts, MaxPowerLimitWatts);

        /// <summary>Clamps PL2 to the envelope only (low-level). Prefer <see cref="ClampPl2ForConfiguration"/> for app policy.</summary>
        public static int ClampPl2Watts(int pl2Watts) =>
            Math.Clamp(pl2Watts, MinPowerLimitWatts, MaxPowerLimitWatts);

        /// <summary>
        /// Normal application policy: PL2 is at least PL1 after both are clamped to the envelope.
        /// Low-level RAPL registers remain independently writable; this is configuration policy only.
        /// </summary>
        public static int ClampPl2ForConfiguration(int pl1Watts, int pl2Watts)
        {
            int pl1 = ClampPl1Watts(pl1Watts);
            return Math.Clamp(pl2Watts, pl1, MaxPowerLimitWatts);
        }
    }
}
