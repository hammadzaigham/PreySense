using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace PreySense.Core.Configuration
{
    [JsonConverter(typeof(OverlayThemeJsonConverter))]
    public enum OverlayTheme
    {
        MatchApplication,
        Dark,
        Light,
        Grey,
        Predator,
        Cyberpunk,
        Terminal,
        Nord,
        Mocha,
        Amber,
        Ice,
        Minimal
    }

    public sealed class OverlayThemeJsonConverter : JsonConverter<OverlayTheme>
    {
        public override OverlayTheme Read(ref Utf8JsonReader reader, Type typeToConvert, JsonSerializerOptions options)
        {
            if (reader.TokenType == JsonTokenType.Number && reader.TryGetInt32(out int numeric))
                return Enum.IsDefined((OverlayTheme)numeric) ? (OverlayTheme)numeric : OverlayTheme.Dark;

            string? raw = reader.GetString();
            if (string.IsNullOrWhiteSpace(raw) ||
                raw.Equals("Custom", StringComparison.OrdinalIgnoreCase) ||
                raw.Equals("AMOLED", StringComparison.OrdinalIgnoreCase))
                return OverlayTheme.Dark;
            return Enum.TryParse<OverlayTheme>(raw, ignoreCase: true, out var parsed) ? parsed : OverlayTheme.Dark;
        }

        public override void Write(Utf8JsonWriter writer, OverlayTheme value, JsonSerializerOptions options) =>
            writer.WriteStringValue(value.ToString());
    }

    [JsonConverter(typeof(JsonStringEnumConverter<OverlayOrientation>))]
    public enum OverlayOrientation
    {
        Horizontal = 0,
        Vertical = 1
    }

    public sealed class OverlayConfig
    {
        public const int MaxMetricSlots = OverlayMetricCoupling.MaxSlots;

        public OverlayTheme Theme { get; set; } = OverlayTheme.MatchApplication;

        [JsonIgnore]
        public int EffectiveBackgroundAlphaPercent =>
            Theme == OverlayTheme.Minimal ? 0 : BackgroundAlphaPercent;

        /// <summary>Apply an appearance preset without changing metrics, layout, or polling.</summary>
        public void ApplyTheme(OverlayTheme theme)
        {
            if (!Enum.IsDefined(theme)) throw new ArgumentOutOfRangeException(nameof(theme));
            Theme = theme;
            if (theme is not (OverlayTheme.Dark or OverlayTheme.Light or OverlayTheme.Grey))
                return;
            BackgroundColorHex = theme switch
            {
                OverlayTheme.Light => "#F5F5F7",
                OverlayTheme.Grey => "#161616",
                _ => "#000000"
            };
            CpuTextColorHex = GpuTextColorHex = theme == OverlayTheme.Light ? "#17191C" : "#F5F5F7";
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
        /// <summary>Corner radius in base overlay pixels, scaled with ScalePercent.</summary>
        public int CornerRadiusPixels { get; set; } = 6;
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

        /// <summary>Overlay layout orientation (Horizontal bar or Vertical stack).</summary>
        public OverlayOrientation Orientation { get; set; } = OverlayOrientation.Horizontal;

        /// <summary>Number of coupled metric columns (each shows CPU + GPU for one metric).</summary>
        public int Columns { get; set; } = 6;

        /// <summary>Always 2 for the CPU/GPU device bands after coupled slots are expanded.</summary>
        public int Rows { get; set; } = 2;

        /// <summary>Show CPU/GPU device headers (vertical header row / horizontal row prefixes).</summary>
        public bool ShowHeaders { get; set; } = true;

        /// <summary>Show metric labels in vertical orientation.</summary>
        public bool ShowLabels { get; set; } = true;

        /// <summary>Show CPU metric band (row/column) in the overlay.</summary>
        public bool ShowCpuMetrics { get; set; } = true;

        /// <summary>Show GPU metric band (row/column) in the overlay.</summary>
        public bool ShowGpuMetrics { get; set; } = true;

        /// <summary>Restore the default device bands if FPS and both device bands are disabled.</summary>
        public void EnsureDeviceMetricsVisible()
        {
            if (!ShowFps && !ShowCpuMetrics && !ShowGpuMetrics)
            {
                ShowCpuMetrics = true;
                ShowGpuMetrics = true;
            }
        }

        /// <summary>
        /// Gap between metric entries and CPU/GPU headers in base overlay pixels (0-24).
        /// Horizontal orientation uses this as horizontal spacing; vertical uses it as vertical spacing.
        /// </summary>
        public int EntryGapPixels { get; set; } = 6;

        /// <summary>Coupled metric slots (one metric family per entry; CPU and GPU values pair together).</summary>
        public List<OverlaySlotConfig> Slots { get; set; } = CreateDefaultSlots();

        public static List<OverlaySlotConfig> CreateDefaultSlots() => new()
        {
            new() { Row = 0, Column = 0, CpuMetric = "Usage", GpuMetric = "Usage" },
            new() { Row = 0, Column = 1, CpuMetric = "Temperature", GpuMetric = "Temperature" },
            new() { Row = 0, Column = 2, CpuMetric = "Effective Clock", GpuMetric = "Clock" },
            new() { Row = 0, Column = 3, CpuMetric = "Voltage", GpuMetric = "Voltage" },
            new() { Row = 0, Column = 4, CpuMetric = "Power", GpuMetric = "Power" },
            new() { Row = 0, Column = 5, CpuMetric = "Fan Speed", GpuMetric = "Fan Speed" },
        };

        public OverlayConfig Clone()
        {
            var copy = (OverlayConfig)MemberwiseClone();
            copy.Slots = Slots?.Select(s => s?.Clone()!).ToList()!;
            return copy;
        }

        public void NormalizeCoupledSlots()
        {
            Slots = OverlayMetricCoupling.NormalizeToCoupled(Slots);
            Columns = Math.Clamp(Slots.Count, 1, MaxMetricSlots);
            Rows = 2;
        }
    }

    public sealed class OverlaySlotConfig
    {
        /// <summary>Zero-based grid row index (coupled slots stay on row 0).</summary>
        public int? Row { get; set; }

        /// <summary>Zero-based metric column index.</summary>
        public int? Column { get; set; }

        /// <summary>CPU sensor key for this coupled metric (or 'None').</summary>
        public string CpuMetric { get; set; } = "None";

        /// <summary>GPU sensor key for this coupled metric (or 'None').</summary>
        public string GpuMetric { get; set; } = "None";

        public bool ShowGraph { get; set; }

        public OverlaySlotConfig Clone() => (OverlaySlotConfig)MemberwiseClone();
    }
}
