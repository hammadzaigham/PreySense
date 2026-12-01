using System.Text.Json;
using System.Text.Json.Nodes;

namespace PreySense.Core.Configuration;

/// <summary>
/// Direct normalization of publicly released configuration documents into SchemaVersion 3.
/// Supported upgrade baseline: public v3.1.6 (SchemaVersion 2) and earlier SchemaVersion 1 files.
/// No intermediate schema models or chained migration classes.
/// </summary>
public static class ConfigurationMigrations
{
    public static JsonObject MigrateToCurrent(JsonObject root, int fromVersion, int targetVersion)
    {
        if (fromVersion > targetVersion)
            throw new InvalidDataException(
                $"Configuration SchemaVersion {fromVersion} is newer than this build ({targetVersion}).");
        if (fromVersion == targetVersion)
            return root;
        if (fromVersion < 1 || targetVersion != PreySenseConfig.CurrentSchemaVersion)
            throw new InvalidDataException(
                $"No migration from SchemaVersion {fromVersion} to {targetVersion}.");

        NormalizeLegacyFields(root);
        root["SchemaVersion"] = PreySenseConfig.CurrentSchemaVersion;
        return root;
    }

    /// <summary>
    /// Applies all released-field renames and drops obsolete payloads in one pass.
    /// Does not remap built-in theme selections (no Dark→Charcoal).
    /// SteamGridDB plaintext→DPAPI sealing runs in ConfigurationService after deserialize.
    /// </summary>
    private static void NormalizeLegacyFields(JsonObject root)
    {
        if (root["General"] is JsonObject general)
        {
            general.Remove("AcerServicesDebloated");
            general.Remove("CustomTheme");
            if (general["LightTheme"] is JsonValue light)
            {
                if (general["Theme"] is null)
                {
                    bool isLight = light.GetValueKind() == JsonValueKind.True
                        || (light.TryGetValue<bool>(out bool b) && b);
                    general["Theme"] = isLight ? "Light" : "Dark";
                }
                general.Remove("LightTheme");
            }
        }

        if (root["Battery"] is JsonObject battery)
            battery.Remove("BatteryEnergySaver");

        if (root["Overlay"] is JsonObject overlay)
        {
            Rename(overlay, "BackgroundAlphaPercent", "BackgroundOpacityPercent");
            Rename(overlay, "TextAlphaPercent", "TextOpacityPercent");
            if (overlay["Theme"] is JsonValue overlayTheme &&
                overlayTheme.TryGetValue(out string? theme) &&
                (string.Equals(theme, "Custom", StringComparison.OrdinalIgnoreCase) ||
                 string.Equals(theme, "AMOLED", StringComparison.OrdinalIgnoreCase)))
            {
                overlay["Theme"] = "Dark";
            }

            overlay.Remove("CustomTheme");
        }

        if (root["Tuning"] is JsonObject tuning)
        {
            foreach (string mode in new[] { "Quiet", "Eco", "Balanced", "Performance", "Turbo" })
            {
                if (tuning[mode] is not JsonObject profile) continue;
                Rename(profile, "TauSeconds", "CpuTurboTimeLimitSeconds");
                Rename(profile, "GpuWatts", "GpuNominalPowerWatts");
                profile.Remove("GpuDeltaWatts");
                profile.Remove("GpuRuntimeLimitWatts");
                profile.Remove("GpuDynamicBoostWatts");
                profile.Remove("PlatformPowerOffsetWatts");
                profile.Remove("ApplyFanCurve");
            }

            if (tuning["FactoryDefaults"] is JsonObject factory)
            {
                foreach (var property in factory.ToList())
                {
                    if (property.Value is not JsonObject profile) continue;
                    Rename(profile, "TauSeconds", "CpuTurboTimeLimitSeconds");
                    Rename(profile, "GpuWatts", "GpuNominalPowerWatts");
                }
            }

            tuning.Remove("ApplyProchotOffset");
            tuning.Remove("ProchotOffsetCelsius");
            tuning.Remove("FactoryProchotOffsetCelsius");
            tuning.Remove("FactoryProchotOffsetLocked");
            tuning.Remove("FactoryTjMaxCelsius");
            tuning.Remove("CpuBoostMode");
        }
    }

    private static void Rename(JsonObject obj, string from, string to)
    {
        if (obj[to] is not null || obj[from] is null) return;
        obj[to] = obj[from]?.DeepClone();
        obj.Remove(from);
    }
}
