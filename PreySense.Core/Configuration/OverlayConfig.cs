using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json.Serialization;

namespace PreySense.Core.Configuration
{
    [JsonConverter(typeof(JsonStringEnumConverter<OverlayTheme>))]
    public enum OverlayTheme
    {
        Dark = 0,
        White = 1
    }

    public sealed class OverlayConfig
    {
        public OverlayTheme Theme { get; set; } = OverlayTheme.Dark;

        /// <summary>Apply an appearance preset without changing metrics, layout, or polling.</summary>
        public void ApplyTheme(OverlayTheme theme)
        {
            if (!Enum.IsDefined(theme)) throw new ArgumentOutOfRangeException(nameof(theme));
            Theme = theme;
            BackgroundColorHex = theme == OverlayTheme.Dark ? "#000000" : "#F5F5F7";
            CpuTextColorHex = GpuTextColorHex = theme == OverlayTheme.Dark ? "#F5F5F7" : "#17191C";
            BackgroundAlphaPercent = 100;
            TextAlphaPercent = 100;
            CpuGraphColorHex = "#2C7CB4";
            GpuGraphColorHex = theme == OverlayTheme.Dark ? "#3AAA54" : "#218739";
            ShowBackgroundShading = false;
        }

        /// <summary>Master toggle for hardware overlay.</summary>
        public bool Enabled { get; set; } = false;

        /// <summary>Display FPS counter in overlay.</summary>
        public bool ShowFps { get; set; } = true;

        /// <summary>HUD scale percent (50-200%).</summary>
        public int ScalePercent { get; set; } = 100;

        /// <summary>Background opacity percent (0-100%).</summary>
        [JsonPropertyName("BackgroundOpacityPercent")]
        public int BackgroundAlphaPercent { get; set; } = 100;

        /// <summary>Text opacity percent (0-100%).</summary>
        [JsonPropertyName("TextOpacityPercent")]
        public int TextAlphaPercent { get; set; } = 100;

        // Advanced appearance settings are intentionally JSON-only.
        // Defaults match OverlayTheme.Dark (ApplyTheme) so a fresh config is consistent.
        public string BackgroundColorHex { get; set; } = "#000000";
        public string CpuTextColorHex { get; set; } = "#F5F5F7";
        public string GpuTextColorHex { get; set; } = "#F5F5F7";
        public string CpuGraphColorHex { get; set; } = "#2C7CB4";
        public string GpuGraphColorHex { get; set; } = "#3AAA54";
        /// <summary>Corner radius in base overlay pixels, scaled with ScalePercent.</summary>
        public int CornerRadiusPixels { get; set; } = 6;
        /// <summary>Graph stroke width in screen pixels.</summary>
        public float GraphLineWidthPixels { get; set; } = 1.5f;
        public bool ShowBackgroundShading { get; set; } = false;

        /// <summary>Horizontal position preset ('Left', 'Center', 'Right').</summary>
        public string PositionHorizontal { get; set; } = "Left";

        /// <summary>Vertical position preset ('Top', 'Center', 'Bottom').</summary>
        public string PositionVertical { get; set; } = "Top";

        /// <summary>Corner anchor index (-1 if unset).</summary>
        public int Anchor { get; set; } = -1;

        /// <summary>Pixel X offset from screen edge.</summary>
        public int OffsetX { get; set; } = 10;

        /// <summary>Pixel Y offset from screen edge.</summary>
        public int OffsetY { get; set; } = 10;

        /// <summary>Dynamic collection of overlay metric slots.</summary>
        public List<OverlaySlotConfig> Slots { get; set; } = CreateDefaultSlots();

        public static List<OverlaySlotConfig> CreateDefaultSlots() => new()
        {
            new() { CpuMetric = "Usage", GpuMetric = "Usage", ShowGraph = false },
            new() { CpuMetric = "Temperature", GpuMetric = "Temperature", ShowGraph = false },
            new() { CpuMetric = "Effective Clock", GpuMetric = "Clock", ShowGraph = false },
            new() { CpuMetric = "Voltage", GpuMetric = "Voltage", ShowGraph = false },
            new() { CpuMetric = "Power", GpuMetric = "Power", ShowGraph = true },
            new() { CpuMetric = "Memory", GpuMetric = "Memory", ShowGraph = false },
            new() { CpuMetric = "Memory Speed", GpuMetric = "Memory Speed", ShowGraph = false }
        };

        public OverlayConfig Clone()
        {
            var copy = (OverlayConfig)MemberwiseClone();
            copy.Slots = Slots?.Select(s => s?.Clone()!).ToList()!;
            return copy;
        }
    }

    public sealed class OverlaySlotConfig
    {
        /// <summary>Metric key displayed for CPU row (or 'None').</summary>
        public string CpuMetric { get; set; } = "None";

        /// <summary>Metric key displayed for GPU row (or 'None').</summary>
        public string GpuMetric { get; set; } = "None";

        /// <summary>Whether graph visualization is enabled for this slot.</summary>
        public bool ShowGraph { get; set; } = false;

        public OverlaySlotConfig Clone() => (OverlaySlotConfig)MemberwiseClone();
    }
}
