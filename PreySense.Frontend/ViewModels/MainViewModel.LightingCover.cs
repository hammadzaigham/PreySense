using System;
using System.Drawing;
using CommunityToolkit.Mvvm.Input;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    internal static bool IsSoftwareEffectTag(string? effectTag) =>
        !string.IsNullOrEmpty(effectTag) && (effectTag.StartsWith("DYN:", StringComparison.Ordinal) || effectTag.StartsWith("RS:", StringComparison.Ordinal));

    internal static bool IsDynamicNeonSyncEffect(string effectTag) =>
        (IsSoftwareEffectTag(effectTag)
            && !string.Equals(effectTag, "RS:static", StringComparison.OrdinalIgnoreCase)
            && !string.Equals(effectTag, "RS:custom", StringComparison.OrdinalIgnoreCase))
        || (effectTag.StartsWith("HW:", StringComparison.Ordinal)
            && int.TryParse(effectTag.AsSpan(3), out int effect) && effect >= 2);

    internal static int SyncedCoverModeFromKeyboardEffect(string effectTag) =>
        effectTag == "HW:1" ? 2 : IsDynamicNeonSyncEffect(effectTag) ? 3 : 1;

    private int CoverModeFromKeyboardEffect() => SyncedCoverModeFromKeyboardEffect(_lightingEffectTag);

    /// <summary>
    /// Sync With Keyboard averages all four zones for Static and software effects only.
    /// Breathing, Neon, and other hardware animations use the selected keyboard color.
    /// </summary>
    private bool UsesAveragedCoverColor() =>
        _lightingEffectTag.Equals("HW:0", StringComparison.Ordinal)
        || IsSoftwareEffectTag(_lightingEffectTag);

    internal static string AverageZoneHexColor(params string[] zoneHex)
    {
        int r = 0, g = 0, b = 0, count = 0;
        foreach (string hex in zoneHex)
        {
            if (string.IsNullOrWhiteSpace(hex))
                continue;
            try
            {
                var c = ColorTranslator.FromHtml(hex);
                r += c.R;
                g += c.G;
                b += c.B;
                count++;
            }
            catch { }
        }

        if (count == 0)
            return "#00AEC7";
        return $"#{r / count:X2}{g / count:X2}{b / count:X2}";
    }

    private static string AverageZoneColors(Color c0, Color c1, Color c2, Color c3) =>
        $"#{(c0.R + c1.R + c2.R + c3.R) / 4:X2}{(c0.G + c1.G + c2.G + c3.G) / 4:X2}{(c0.B + c1.B + c2.B + c3.B) / 4:X2}";

    private string AverageZoneHexColor()
    {
        if (_hw is ProductionHardwareService prod && prod.LightingEngine.IsLoopActive)
        {
            Span<PreySense.Lighting.Rgb> cells = stackalloc PreySense.Lighting.Rgb[PreySense.Lighting.Frame.CellCount];
            prod.LightingEngine.CopyLatestFrame(cells);
            var avg = PreySense.Lighting.Engine.FrameProjection.AverageActiveColor(cells);
            return $"#{avg.R:X2}{avg.G:X2}{avg.B:X2}";
        }

        if (_pendingZonePreset is { Length: >= 4 })
            return AverageZoneColors(_pendingZonePreset[0], _pendingZonePreset[1], _pendingZonePreset[2], _pendingZonePreset[3]);

        return AverageZoneHexColor(_zoneHexColors[0], _zoneHexColors[1], _zoneHexColors[2], _zoneHexColors[3]);
    }

    private (int Mode, string ColorHex, int Brightness, int Speed) GetSyncedCoverPreviewState() =>
        (CoverModeFromKeyboardEffect(),
            UsesAveragedCoverColor() ? AverageZoneHexColor() : SelectedHexColor,
            string.Equals(_lightingEffectTag, "MODE", StringComparison.OrdinalIgnoreCase)
                || string.Equals(_lightingEffectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase)
                ? ModeLightingBrightness
                : RgbBrightness,
            RgbSpeed);

    [RelayCommand]
    public void SetCoverColor(string hexColor)
    {
        CoverHexColor = hexColor;
    }

    [RelayCommand]
    public void SetCoverMode(string modeStr)
    {
        if (int.TryParse(modeStr, out int m))
        {
            int clamped = Math.Clamp(m, 0, 4);
            CoverLightingMode = clamped;
        }
    }

    [RelayCommand]
    public void ApplyCoverPreset(string preset)
    {
        string hex = preset switch
        {
            "Predator" => "#00AEC7",
            "Fire" => "#FF0033",
            "Amber" => "#F59E0B",
            "Neon" => "#FF007F",
            "Matrix" => "#00FF66",
            "White" => "#FFFFFF",
            "Purple" => "#8B00FF",
            "Sunset" => "#FF6B00",
            "Ocean" => "#0077B6",
            "Sakura" => "#FF8FAB",
            "Toxic" => "#39FF14",
            "Lava" => "#FF4500",
            "Midnight" => "#3A0CA3",
            "Ice" => "#48CAE4",
            "Vapor" => "#FF71CE",
            _ => "#00AEC7"
        };
        SetCoverColor(hex);
    }

    public void SaveLightingSettings() => _ = QueueLighting(LightingWork.Save);

    public void LoadCoverLightingSettings(PreySenseConfig? initialConfig = null)
    {
        _isLoadingLighting = true;
        try
        {
            var cover = (initialConfig ?? ConfigurationService.Instance.GetCurrent()).Lighting.Cover;
            if (cover.Mode is > 0 and <= 4)
                _lastActiveCoverLightingMode = cover.Mode;
            bool isOff = !cover.SyncWithKeyboard && (cover.Mode == 0 || (!cover.Enabled && cover.Mode != 4));
            CoverLightingMode = isOff ? 0 : Math.Clamp(cover.Mode, 0, 4);
            CoverHexColor = NormalizeHex(cover.ColorHex);
            CoverBrightness = SnapBrightness(cover.Brightness);
            IsCoverLightingEnabled = !isOff && (CoverLightingMode == 4 || CoverBrightness > 0);
            CoverSpeed = SnapBrightness(cover.Speed);
            IsCoverSyncWithKeyboard = cover.SyncWithKeyboard;
            CoverModeName = CoverLightingMode switch
            {
                0 => "Off",
                4 => "Mode",
                2 => "Breathing",
                3 => "Neon Wave",
                _ => "Static"
            };
        }
        catch (Exception ex)
        {
            AppLogger.Log($"LoadCoverLightingSettings: {ex.Message}");
        }
        finally
        {
            _isLoadingLighting = false;
        }
    }
}
