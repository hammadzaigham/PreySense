using System;
using System.Collections.Generic;
using System.Linq;
using PreySense.Core.Configuration;
using PreySense.Core.Services;

namespace PreySense.Mode
{
    /// <summary>
    /// Manages per-mode performance profiles, loading/saving from preysense.json
    /// and applying hardware settings when modes are switched.
    /// </summary>
    public static class ProfileManager
    {
        /// <summary>Optional store override for tests; production always uses <see cref="ConfigurationService.Instance"/>.</summary>
        public static ConfigurationService? ConfigurationStore { get; set; }

        public static readonly IReadOnlyList<byte> AllModes = Array.AsReadOnly(new byte[] { 0x06, 0x00, 0x01, 0x04, 0x05 });

        public static bool IsSupportedMode(byte mode) => mode is 0 or 1 or 4 or 5 or 6;

        /// <summary>
        /// Parses the Acer WMI GetGamingMiscSetting(0x000A) bitmask byte ((output >> 8) & 0xFF)
        /// into canonical mode order (Eco, Quiet, Balanced, Performance, Turbo).
        /// </summary>
        public static IReadOnlyList<byte> ParseSupportedProfilesMask(byte mask)
        {
            var result = new List<byte>(SourceProfileModes.Length);
            foreach (byte mode in SourceProfileModes)
            {
                if ((mask & (1 << mode)) != 0)
                    result.Add(mode);
            }
            return Array.AsReadOnly(result.ToArray());
        }

        /// <summary>
        /// Distinguishes permanently unsupported modes from modes temporarily unavailable due to AC/battery power.
        /// Battery: Eco, Quiet, and Balanced (when firmware-supported).
        /// AC: all firmware-supported modes, including Eco.
        /// Performance (0x04) and Turbo (0x05) require AC power.
        /// </summary>
        public static bool IsModeAvailableForPowerSource(byte mode, PowerSourceKind powerSource)
            => IsModeAvailableForPowerSource(mode, powerSource, AllModes);

        /// <summary>
        /// Distinguishes permanently unsupported modes from modes temporarily unavailable due to AC/battery power
        /// using the hardware's supported modes.
        /// </summary>
        public static bool IsModeAvailableForPowerSource(byte mode, PowerSourceKind powerSource, IReadOnlyList<byte>? supportedModes)
        {
            if (!IsSupportedMode(mode))
                return false;

            if (supportedModes is not null && !supportedModes.Contains(mode))
                return false;

            if (powerSource == PowerSourceKind.Battery && mode is 0x04 or 0x05)
                return false;

            return true;
        }

        /// <summary>
        /// Filters firmware-supported modes to those currently available on the given power source.
        /// </summary>
        public static IReadOnlyList<byte> GetAvailableModes(IReadOnlyList<byte> supportedModes, PowerSourceKind powerSource)
        {
            if (supportedModes is null || supportedModes.Count == 0)
                return Array.Empty<byte>();

            var available = new List<byte>(supportedModes.Count);
            foreach (byte mode in SourceProfileModes)
            {
                if (IsModeAvailableForPowerSource(mode, powerSource, supportedModes))
                    available.Add(mode);
            }
            return Array.AsReadOnly(available.ToArray());
        }

        public static string[] BuildAvailableProfileNames(IReadOnlyList<byte> supportedModes, PowerSourceKind powerSource)
            => BuildProfileNames(GetAvailableModes(supportedModes, powerSource));

        /// <summary>
        /// Cycles to the next available mode in canonical order (Eco -> Quiet -> Balanced -> Performance -> Turbo -> Eco),
        /// skipping unsupported or temporarily unavailable modes.
        /// </summary>
        public static byte CycleMode(byte currentMode, IReadOnlyList<byte> availableModes)
        {
            if (availableModes is null || availableModes.Count == 0)
                return currentMode;

            int idx = -1;
            for (int i = 0; i < availableModes.Count; i++)
            {
                if (availableModes[i] == currentMode)
                {
                    idx = i;
                    break;
                }
            }

            if (idx >= 0)
                return availableModes[(idx + 1) % availableModes.Count];

            return availableModes.Contains((byte)0x01) ? (byte)0x01 : availableModes[0];
        }

        public static byte? ModeKeyToggleTarget(ModeKeyBehavior behavior) => behavior switch
        {
            ModeKeyBehavior.ToggleTurbo => 0x05,
            ModeKeyBehavior.TogglePerformance => 0x04,
            _ => null
        };

        public static byte ResolveModeKeyTarget(byte currentMode, IReadOnlyList<byte> availableModes,
            ModeKeyBehavior behavior, ref byte? previousMode)
        {
            if (ModeKeyToggleTarget(behavior) is not byte target)
            {
                previousMode = null;
                return CycleMode(currentMode, availableModes);
            }
            if (currentMode != target)
            {
                if (!availableModes.Contains(target)) return currentMode;
                previousMode = availableModes.Contains(currentMode) ? currentMode : null;
                return target;
            }
            byte? restore = previousMode;
            previousMode = null;
            if (restore is byte previous && previous != target && availableModes.Contains(previous))
                return previous;
            if (availableModes.Contains((byte)0x01)) return 0x01;
            foreach (byte mode in availableModes)
                if (mode != target) return mode;
            return currentMode;
        }

        /// <summary>
        /// Resolves a runtime fallback mode when a saved or requested mode is unsupported or unavailable on battery,
        /// without mutating persisted configuration.
        /// </summary>
        public static byte ResolveFallbackMode(byte requestedMode, IReadOnlyList<byte> supportedModes, PowerSourceKind powerSource)
        {
            var available = GetAvailableModes(supportedModes, powerSource);
            if (available.Contains(requestedMode))
                return requestedMode;

            if (available.Count == 0)
            {
                if (supportedModes is { Count: > 0 })
                    return supportedModes.Contains((byte)0x01) ? (byte)0x01 : supportedModes[0];
                return 0x01;
            }

            if (powerSource == PowerSourceKind.Battery)
            {
                if (available.Contains((byte)0x06)) return 0x06;
                if (available.Contains((byte)0x00)) return 0x00;
            }

            if (available.Contains((byte)0x01)) return 0x01;
            if (available.Contains((byte)0x00)) return 0x00;
            if (available.Contains((byte)0x06)) return 0x06;
            return available[0];
        }

        public static string[] BuildProfileNames(IReadOnlyList<byte> supportedModes)
        {
            if (supportedModes is null || supportedModes.Count == 0)
                return Array.Empty<string>();

            var names = new List<string>(supportedModes.Count);
            foreach (byte mode in SourceProfileModes)
            {
                if (supportedModes.Contains(mode))
                    names.Add(ModeToProfileName(mode));
            }
            return names.ToArray();
        }

        /// <summary>
        /// Maps a WMI power mode code to a profile name.
        /// </summary>
        public static string ModeToProfileName(byte mode)
        {
            return mode switch
            {
                0x00 => "Quiet",
                0x06 => "Eco",
                0x04 => "Performance",
                0x05 => "Turbo",
                0x01 => "Balanced",
                _ => throw new ArgumentOutOfRangeException(nameof(mode))
            };
        }

        public static readonly string[] SourceProfileNames = { "Eco", "Quiet", "Balanced", "Performance", "Turbo" };

        private static readonly byte[] SourceProfileModes = { 0x06, 0x00, 0x01, 0x04, 0x05 };

        public static int SourceProfileIndex(byte mode) => mode switch
        {
            0x06 => 0,
            0x00 => 1,
            0x01 => 2,
            0x04 => 3,
            0x05 => 4,
            _ => throw new ArgumentOutOfRangeException(nameof(mode))
        };

        public static byte SourceProfileMode(int index)
            => index >= 0 && index < SourceProfileModes.Length ? SourceProfileModes[index] : throw new ArgumentOutOfRangeException(nameof(index));

        /// <summary>Battery source-profile fallback when no dropdown selection is set.</summary>
        public static byte DefaultBatterySourceMode => 0x06;

        /// <summary>Resolves a battery source-profile index, defaulting to Eco when unset.</summary>
        public static int BatterySourceProfileIndexOrDefault(int index)
            => index >= 0 && index < SourceProfileModes.Length ? index : SourceProfileIndex(DefaultBatterySourceMode);

        /// <summary>Resolves a battery source-profile mode, defaulting to Eco when unset.</summary>
        public static byte BatterySourceProfileModeOrDefault(int index)
            => SourceProfileMode(BatterySourceProfileIndexOrDefault(index));
    }
}
