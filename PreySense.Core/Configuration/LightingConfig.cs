using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json.Serialization;

namespace PreySense.Core.Configuration
{
    public sealed class LightingConfig
    {
        public int ModeBrightness { get; set; } = 100;
        /// <summary>Authoritative shared color overrides for Mode lighting across all devices; hex operating-mode keys.</summary>
        public Dictionary<string, string> PowerModeColors { get; set; } = new();
        public KeyboardLightingConfig Keyboard { get; set; } = new();
        public CoverLightingConfig Cover { get; set; } = new();
        public Dictionary<string, DeviceLightingConfig> Devices { get; set; } = new();

        public LightingConfig Clone() => new()
        {
            ModeBrightness = ModeBrightness,
            PowerModeColors = PowerModeColors is not null ? new Dictionary<string, string>(PowerModeColors, StringComparer.OrdinalIgnoreCase) : null!,
            Keyboard = Keyboard?.Clone()!,
            Cover = Cover?.Clone()!,
            Devices = Devices?.ToDictionary(kvp => kvp.Key, kvp => kvp.Value?.Clone()!)!
        };
    }

    /// <summary>Explicit settings for a detected device; discovery never creates profiles.</summary>
    public sealed class DeviceLightingConfig
    {
        public int Mode { get; set; } = PreySense.Rgb.ModeKeyLighting.FollowOperatingMode;
        public int Brightness { get; set; } = 100;
        public int Speed { get; set; } = 50;
        /// <summary>Exact native animation level selected in the UI; null uses the existing normalized Speed.</summary>
        public int? AnimationSpeedLevel { get; set; }
        /// <summary>Native effect direction selected from the device's advertised options.</summary>
        public int? Direction { get; set; }
        public string ColorHex { get; set; } = "#00AEC7";
        public bool IndividualColors { get; set; }
        public bool SyncLeds { get; set; }
        public bool RandomColors { get; set; }
        public Dictionary<int, string> LedColors { get; set; } = new();
        /// <summary>Deprecated per-device palette; never persisted. Use <see cref="LightingConfig.PowerModeColors"/>.</summary>
        [JsonIgnore]
        [Obsolete("Use LightingConfig.PowerModeColors and ModeKeyLighting.SharedColorFor instead.")]
        public Dictionary<string, string> PowerModeColors { get; set; } = new();
        /// <summary>When true (Mode Key / Turbo Key), follow the keyboard color and brightness.</summary>
        public bool SyncWithKeyboard { get; set; }

        public DeviceLightingConfig Clone()
        {
            var copy = (DeviceLightingConfig)MemberwiseClone();
            copy.LedColors = LedColors is not null ? new Dictionary<int, string>(LedColors) : null!;
#pragma warning disable CS0618
            copy.PowerModeColors = PowerModeColors is not null ? new Dictionary<string, string>(PowerModeColors) : null!;
#pragma warning restore CS0618
            return copy;
        }
    }

    public sealed class KeyboardLightingConfig
    {
        public int? Direction { get; set; }
        /// <summary>Deprecated per-device palette; never persisted. Use <see cref="LightingConfig.PowerModeColors"/>.</summary>
        [JsonIgnore]
        [Obsolete("Use LightingConfig.PowerModeColors and ModeKeyLighting.SharedColorFor instead.")]
        public Dictionary<string, string> PowerModeColors { get; set; } = new();
        public int Brightness { get; set; } = 100;
        public int Speed { get; set; } = 50;
        public int BacklightTimeoutSeconds { get; set; } = 30;
        public string SelectedColorHex { get; set; } = "#00AEC7";
        public int SelectedZone { get; set; } = 1;
        public bool SyncZones { get; set; } = false;
        public string Zone1ColorHex { get; set; } = "#00AEC7";
        public string Zone2ColorHex { get; set; } = "#00AEC7";
        public string Zone3ColorHex { get; set; } = "#00E5FF";
        public string Zone4ColorHex { get; set; } = "#00E5FF";
        public string EffectTag { get; set; } = "MODE";
        public string PresetTheme { get; set; } = "Mode";

        public KeyboardLightingConfig Clone()
        {
            var copy = (KeyboardLightingConfig)MemberwiseClone();
#pragma warning disable CS0618
            copy.PowerModeColors = PowerModeColors is not null ? new Dictionary<string, string>(PowerModeColors) : null!;
#pragma warning restore CS0618
            return copy;
        }
    }

    public sealed class CoverLightingConfig
    {
        public bool Enabled { get; set; } = true;
        public int Mode { get; set; } = 4;
        public string ColorHex { get; set; } = "#00AEC7";
        public int Brightness { get; set; } = 100;
        public int Speed { get; set; } = 50;
        public bool SyncWithKeyboard { get; set; } = false;

        public CoverLightingConfig Clone() => (CoverLightingConfig)MemberwiseClone();
    }
}
