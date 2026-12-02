using System.Text.Json;
using System.Text.Json.Nodes;

namespace PreySense.Core.Configuration;

/// <summary>
/// Direct normalization of publicly released configuration documents into SchemaVersion 4.
/// Supported upgrade baseline: public v3.1.6 (SchemaVersion 2), v3.2.0 (SchemaVersion 3), and earlier SchemaVersion 1 files.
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
        if (fromVersion < 4 && root["Tuning"] is JsonObject tuning &&
            tuning["AdapterPowerLimitWatts"] is JsonValue adapterVal &&
            adapterVal.TryGetValue<int>(out int watts) && watts == 330)
        {
            // Previous ACTP table mapped 330 W to 0x0A (140 W); reset so upgrading never silently increases power limits.
            tuning["AdapterPowerLimitWatts"] = null;
        }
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

        if (root["Fans"] is JsonObject fans)
            NormalizeFans(fans);

        if (root["Lighting"] is JsonObject lighting)
            NormalizeLighting(lighting);

        if (root["Games"] is JsonObject games)
            NormalizeGames(games);
    }

    public static bool NeedsLightingNormalization(JsonElement root)
    {
        if (!root.TryGetProperty("Lighting", out var lighting) || lighting.ValueKind != JsonValueKind.Object)
            return false;
        if (lighting.TryGetProperty("ModeColors", out _))
            return true;
        if (lighting.TryGetProperty("Keyboard", out var keyboard) && keyboard.ValueKind == JsonValueKind.Object
            && (keyboard.TryGetProperty("PowerModeColors", out _) || keyboard.TryGetProperty("ModeColors", out _)))
            return true;
        if (lighting.TryGetProperty("Devices", out var devices) && devices.ValueKind == JsonValueKind.Object)
        {
            foreach (var device in devices.EnumerateObject())
            {
                if (device.Value.ValueKind == JsonValueKind.Object
                    && (device.Value.TryGetProperty("PowerModeColors", out _) || device.Value.TryGetProperty("ModeColors", out _)))
                    return true;
            }
        }
        return false;
    }

    public static void NormalizeLighting(JsonObject lighting)
    {
        var merged = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);

        void MergePalette(JsonObject? palette)
        {
            if (palette is null) return;
            foreach (var pair in palette)
            {
                if (string.IsNullOrWhiteSpace(pair.Key)) continue;
                if (!byte.TryParse(pair.Key.Trim(), System.Globalization.NumberStyles.HexNumber,
                        System.Globalization.CultureInfo.InvariantCulture, out byte mode))
                    continue;
                if (!Rgb.ModeKeyLighting.DefaultPowerModeColors.ContainsKey(mode))
                    continue;
                string key = Rgb.ModeKeyLighting.Key(mode);
                if (merged.ContainsKey(key))
                    continue;
                if (pair.Value is not JsonValue val || !val.TryGetValue(out string? rawHex) || string.IsNullOrWhiteSpace(rawHex))
                    continue;
                string trimmed = rawHex.Trim();
                if (trimmed.Length == 6 && trimmed[0] != '#')
                    trimmed = "#" + trimmed;
                if (trimmed.Length != 7 || trimmed[0] != '#'
                    || !uint.TryParse(trimmed.AsSpan(1), System.Globalization.NumberStyles.AllowHexSpecifier,
                        System.Globalization.CultureInfo.InvariantCulture, out _))
                    continue;
                merged[key] = trimmed.ToUpperInvariant();
            }
        }

        // 1. Existing global palette has highest priority.
        MergePalette(lighting["PowerModeColors"] as JsonObject);
        MergePalette(lighting["ModeColors"] as JsonObject);

        // 2. Legacy Keyboard section palette.
        if (lighting["Keyboard"] is JsonObject keyboard)
        {
            MergePalette(keyboard["PowerModeColors"] as JsonObject);
            MergePalette(keyboard["ModeColors"] as JsonObject);
            keyboard.Remove("PowerModeColors");
            keyboard.Remove("ModeColors");
        }

        // 3. Per-device palettes: prefer keyboard devices first, then other devices deterministically by ID.
        if (lighting["Devices"] is JsonObject devices)
        {
            static bool IsKeyboardDeviceId(string id) =>
                id.Contains("keyboard", StringComparison.OrdinalIgnoreCase)
                || id.Equals("kbd", StringComparison.OrdinalIgnoreCase)
                || id.StartsWith("usb:", StringComparison.OrdinalIgnoreCase);

            var orderedEntries = devices
                .Where(kvp => kvp.Value is JsonObject)
                .OrderBy(kvp => IsKeyboardDeviceId(kvp.Key) ? 0 : 1)
                .ThenBy(kvp => kvp.Key, StringComparer.OrdinalIgnoreCase)
                .ToList();

            foreach (var entry in orderedEntries)
            {
                var deviceObj = (JsonObject)entry.Value!;
                MergePalette(deviceObj["PowerModeColors"] as JsonObject);
                MergePalette(deviceObj["ModeColors"] as JsonObject);
                deviceObj.Remove("PowerModeColors");
                deviceObj.Remove("ModeColors");
            }
        }

        lighting.Remove("ModeColors");
        var normalized = Rgb.ModeKeyLighting.OnlyCustomOverrides(merged);
        var target = new JsonObject();
        foreach (var slot in Rgb.ModeKeyLighting.Slots)
        {
            string key = Rgb.ModeKeyLighting.Key(slot.PowerMode);
            if (normalized.TryGetValue(key, out string? color))
                target[key] = color;
        }
        lighting["PowerModeColors"] = target;
    }

    private static void NormalizeGames(JsonObject games)
    {
        if (games["Profiles"] is not JsonArray profiles)
            return;

        foreach (var node in profiles)
        {
            if (node is not JsonObject profile)
                continue;

            profile.Remove("CachedLandscapeArtworkPath");
            if (profile["ApplyFanOverride"] is null)
            {
                int? fanMode = TryGetInt(profile, "FanMode");
                // Preserve explicit Max (1) or Custom (2) selections; avoid accidental Auto (0) overrides from historical defaults.
                profile["ApplyFanOverride"] = fanMode is 1 or 2;
            }
        }
    }

    private static void NormalizeFans(JsonObject fans)
    {
        fans.Remove("UseSlider");
        int legacyCpuMax = TryGetInt(fans, "CpuMaxRpm") is > 0 and var cm ? cm : 6400;
        int legacyGpuMax = TryGetInt(fans, "GpuMaxRpm") is > 0 and var gm ? gm : 6400;
        fans.Remove("CpuMaxRpm");
        fans.Remove("GpuMaxRpm");

        // Prefer Balanced, then other modes when hoisting legacy per-mode fan settings to global Fans.
        string[] modeOrder = ["Balanced", "Quiet", "Eco", "Performance", "Turbo"];
        foreach (string mode in modeOrder)
        {
            if (fans[mode] is not JsonObject modeObj) continue;

            modeObj.Remove("UseSlider");
            modeObj.Remove("ManualCpuDutyPercent");
            modeObj.Remove("ManualGpuDutyPercent");
            modeObj.Remove("ManualCpuBoostPercent");
            modeObj.Remove("ManualGpuBoostPercent");

            if (fans["CustomMethod"] is null && TryGetInt(modeObj, "CustomMethod") is int cmVal)
                fans["CustomMethod"] = cmVal;
            if (fans["HysteresisCelsius"] is null && TryGetInt(modeObj, "HysteresisCelsius") is int hystVal)
                fans["HysteresisCelsius"] = Math.Clamp(hystVal, 0, Mode.FanCurveProfile.MaxHysteresisCelsius);
            if (fans["DecreaseDelaySeconds"] is null && TryGetInt(modeObj, "DecreaseDelaySeconds") is int delayVal)
                fans["DecreaseDelaySeconds"] = Math.Clamp(delayVal, 0, Mode.FanCurveProfile.MaxDecreaseDelaySeconds);

            modeObj.Remove("CustomMethod");
            modeObj.Remove("HysteresisCelsius");
            modeObj.Remove("DecreaseDelaySeconds");

            if (modeObj["Stages"] is JsonArray stages)
            {
                foreach (var node in stages)
                {
                    if (node is not JsonObject stage) continue;

                    if (stage["CpuTempC"] is null)
                    {
                        int rise = TryGetInt(stage, "CpuRiseC") ?? 0;
                        stage["CpuTempC"] = rise != 0 ? rise : 127;
                    }
                    if (stage["GpuTempC"] is null)
                    {
                        int rise = TryGetInt(stage, "GpuRiseC") ?? 0;
                        stage["GpuTempC"] = rise != 0 ? rise : 127;
                    }
                    stage.Remove("CpuRiseC");
                    stage.Remove("CpuFallC");
                    stage.Remove("GpuRiseC");
                    stage.Remove("GpuFallC");

                    if (stage["CpuBoostPercent"] is null)
                    {
                        int? boost = TryGetInt(stage, "CpuDutyPercent") ?? TryGetInt(stage, "DutyPercent");
                        if (!boost.HasValue && TryGetInt(stage, "CpuTargetRpm") is int targetRpm)
                            boost = RpmToPercent(targetRpm, legacyCpuMax);
                        stage["CpuBoostPercent"] = Math.Clamp(boost ?? 0, 0, 100);
                    }
                    if (stage["GpuBoostPercent"] is null)
                    {
                        int? boost = TryGetInt(stage, "GpuDutyPercent") ?? TryGetInt(stage, "DutyPercent");
                        if (!boost.HasValue && TryGetInt(stage, "GpuTargetRpm") is int targetRpm)
                            boost = RpmToPercent(targetRpm, legacyGpuMax);
                        stage["GpuBoostPercent"] = Math.Clamp(boost ?? 0, 0, 100);
                    }
                    stage.Remove("CpuDutyPercent");
                    stage.Remove("GpuDutyPercent");
                    stage.Remove("DutyPercent");
                    stage.Remove("CpuTargetRpm");
                    stage.Remove("GpuTargetRpm");
                }
            }

            // Software curves always use Linear interpolation; migrate legacy Stepped (0) to Linear (1) while preserving points.
            fans["InterpolationMode"] = (int)Mode.FanCurveProfile.SoftwareInterpolationMode;
            modeObj.Remove("InterpolationMode");

            // Product policy: Software and Firmware editable curves are both 10 points,
            // and Software curves start with a permanent 0 RPM anchor at index 0.
            EnsureSoftwareZeroRpmAnchorInJson(modeObj, "CpuPoints");
            EnsureSoftwareZeroRpmAnchorInJson(modeObj, "GpuPoints");
            ReducePointArrayIfNeeded(modeObj, "CpuPoints", Mode.FanCurveProfile.MaxSoftwareControlPointsPerFan);
            ReducePointArrayIfNeeded(modeObj, "GpuPoints", Mode.FanCurveProfile.MaxSoftwareControlPointsPerFan);
            ReducePointArrayIfNeeded(modeObj, "UnifiedNativePoints", Mode.FanCurveProfile.MaxFirmwareUserStages);
        }
    }

    private static void EnsureSoftwareZeroRpmAnchorInJson(JsonObject modeObj, string key)
    {
        if (modeObj[key] is not JsonArray arr || arr.Count == 0 || arr[0] is not JsonObject first)
            return;

        int boost = TryGetInt(first, "BoostPercent") ?? 0;
        int? targetRpm = TryGetInt(first, "TargetRpm");
        bool isZeroAnchor = boost == 0 && (targetRpm is null || targetRpm == 0);
        if (isZeroAnchor)
            return;

        int firstTemp = Math.Clamp(TryGetInt(first, "TempC") ?? 50, 1, Mode.FanStage.DisabledTripCelsius - 1);
        if (firstTemp > 1)
        {
            var anchor = new JsonObject
            {
                ["TempC"] = firstTemp - 1,
                ["BoostPercent"] = 0
            };
            if (targetRpm.HasValue)
                anchor["TargetRpm"] = 0;
            arr.Insert(0, anchor);
        }
        else
        {
            first["BoostPercent"] = 0;
            if (targetRpm.HasValue)
                first["TargetRpm"] = 0;
        }
    }

    private static void ReducePointArrayIfNeeded(JsonObject modeObj, string key, int maxCount)
    {
        if (modeObj[key] is not JsonArray arr || arr.Count <= maxCount)
            return;
        int[] indices = Mode.FanCurveProfile.SelectDeterministicIndices(arr.Count, maxCount);
        var reduced = new JsonArray();
        foreach (int idx in indices)
        {
            if (arr[idx] is { } item)
                reduced.Add(item.DeepClone());
        }
        modeObj[key] = reduced;
    }

    private static int? TryGetInt(JsonObject obj, string key) =>
        obj[key] is JsonValue val && val.TryGetValue<int>(out int num) ? num : null;

    private static int RpmToPercent(int rpm, int maxRpm) => maxRpm <= 0 ? 0 :
        Math.Clamp((int)Math.Round(Math.Clamp(rpm, 0, maxRpm) * 100.0 / maxRpm, MidpointRounding.AwayFromZero), 0, 100);

    private static void Rename(JsonObject obj, string from, string to)
    {
        if (obj[to] is not null || obj[from] is null) return;
        obj[to] = obj[from]?.DeepClone();
        obj.Remove(from);
    }
}
