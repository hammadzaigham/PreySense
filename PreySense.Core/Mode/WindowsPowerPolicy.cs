using System.Text.Json.Serialization;
using PreySense.Core.Configuration;

namespace PreySense.Mode
{
    /// <summary>Windows 11 power mode (Settings > System > Power > Power mode) applied with a PreySense mode.</summary>
    [JsonConverter(typeof(JsonStringEnumConverter<WindowsPowerMode>))]
    public enum WindowsPowerMode
    {
        /// <summary>Best power efficiency.</summary>
        Efficiency,
        Balanced,
        /// <summary>Best performance.</summary>
        Performance,
        /// <summary>Leave whatever Windows has.</summary>
        Unchanged
    }

    /// <summary>
    /// Maps Acer performance modes to the Windows power mode PreySense applies on every mode switch. Each mode can
    /// override the default in its tuning settings (<c>WindowsPowerMode</c>); null keeps the default below.
    /// </summary>
    public static class WindowsPowerPolicy
    {
        public const int OverlayEfficiency = 0;
        public const int OverlayBalanced = 1;
        public const int OverlayPerformance = 2;

        public static int OverlaySchemeForMode(byte acerMode)
        {
            return acerMode switch
            {
                0x00 or 0x06 => OverlayEfficiency,
                0x04 or 0x05 => OverlayPerformance,
                0x01 => OverlayBalanced,
                _ => throw new ArgumentOutOfRangeException(nameof(acerMode))
            };
        }

        public static bool IsKnownMode(byte acerMode) => acerMode is 0x00 or 0x01 or 0x04 or 0x05 or 0x06;

        /// <summary>The default: Quiet and Eco save power, Balanced balances, Performance and Turbo go all out.</summary>
        public static WindowsPowerMode DefaultFor(byte acerMode) => OverlaySchemeForMode(acerMode) switch
        {
            OverlayEfficiency => WindowsPowerMode.Efficiency,
            OverlayPerformance => WindowsPowerMode.Performance,
            _ => WindowsPowerMode.Balanced
        };

        public static ModeTuningConfig? SettingsFor(TuningConfig tuning, byte acerMode) => acerMode switch
        {
            0x00 => tuning.Quiet,
            0x06 => tuning.Eco,
            0x01 => tuning.Balanced,
            0x04 => tuning.Performance,
            0x05 => tuning.Turbo,
            _ => null
        };

        /// <summary>What to apply for a mode: Unchanged when disabled or unknown; otherwise its saved choice or default.</summary>
        public static WindowsPowerMode Resolve(TuningConfig tuning, byte acerMode)
        {
            if (!IsKnownMode(acerMode))
                return WindowsPowerMode.Unchanged;

            var settings = SettingsFor(tuning, acerMode);
            if (settings is { ApplyWindowsPowerMode: false })
                return WindowsPowerMode.Unchanged;

            return settings?.WindowsPowerMode ?? DefaultFor(acerMode);
        }
    }
}
