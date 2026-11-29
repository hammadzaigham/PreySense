using System;
using System.Drawing;
using CommunityToolkit.Mvvm.Input;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    internal static bool IsDynamicNeonSyncEffect(string effectTag) =>
        effectTag.StartsWith("DYN:", StringComparison.Ordinal)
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
        || _lightingEffectTag.StartsWith("DYN:", StringComparison.Ordinal);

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

    private string AverageZoneHexColor()
    {
        if (_hw is ProductionHardwareService prod)
        {
            var frame = new Color[4];
            if (prod.LightingEngine.IsRunning && prod.LightingEngine.TryCopyLastFrame(frame))
            {
                return AverageZoneHexColor(
                    $"#{frame[0].R:X2}{frame[0].G:X2}{frame[0].B:X2}",
                    $"#{frame[1].R:X2}{frame[1].G:X2}{frame[1].B:X2}",
                    $"#{frame[2].R:X2}{frame[2].G:X2}{frame[2].B:X2}",
                    $"#{frame[3].R:X2}{frame[3].G:X2}{frame[3].B:X2}");
            }
        }

        if (_pendingZonePreset is { Length: >= 4 })
        {
            return AverageZoneHexColor(
                ToRgbHex(_pendingZonePreset[0]),
                ToRgbHex(_pendingZonePreset[1]),
                ToRgbHex(_pendingZonePreset[2]),
                ToRgbHex(_pendingZonePreset[3]));
        }

        return AverageZoneHexColor(_zoneHexColors[0], _zoneHexColors[1], _zoneHexColors[2], _zoneHexColors[3]);
    }

    private void MirrorCoverFromKeyboard()
    {
        if (!IsCoverSyncWithKeyboard)
            return;
        CoverHexColor = UsesAveragedCoverColor() ? AverageZoneHexColor() : SelectedHexColor;
        CoverBrightness = RgbBrightness;
        CoverSpeed = RgbSpeed;
        CoverLightingMode = CoverModeFromKeyboardEffect();
    }

    private void UpdateCoverSyncFrameHook()
    {
        if (_hw is not ProductionHardwareService prod)
            return;

        bool shouldHook = (IsCoverSyncWithKeyboard || AnyModeKeySyncWithKeyboard())
            && _lightingEffectTag.StartsWith("DYN:", StringComparison.Ordinal);
        if (shouldHook == _coverSyncFrameHooked)
            return;

        if (shouldHook)
            prod.LightingEngine.IdleStateChanged += OnLightingEngineIdleStateChanged;
        else
            prod.LightingEngine.IdleStateChanged -= OnLightingEngineIdleStateChanged;
        _coverSyncFrameHooked = shouldHook;
    }

    private void OnLightingEngineIdleStateChanged(Color[] frame, bool idleOff)
    {
        if (_disposed || frame is not { Length: >= 4 })
            return;
        bool coverSync = IsCoverSyncWithKeyboard;
        bool modeKeySync = AnyModeKeySyncWithKeyboard();
        if (!coverSync && !modeKeySync)
            return;
        // Neon runs on the device. The engine sends initial/idle transitions only,
        // so normal animation frames perform no accessory discovery or configuration cloning.

        string hex = AverageZoneHexColor(
            $"#{frame[0].R:X2}{frame[0].G:X2}{frame[0].B:X2}",
            $"#{frame[1].R:X2}{frame[1].G:X2}{frame[1].B:X2}",
            $"#{frame[2].R:X2}{frame[2].G:X2}{frame[2].B:X2}",
            $"#{frame[3].R:X2}{frame[3].G:X2}{frame[3].B:X2}");
        string effectTag = _lightingEffectTag;
        _dispatcher.BeginInvoke(() =>
        {
            if (_disposed || _lightingEffectTag != effectTag
                || !effectTag.StartsWith("DYN:", StringComparison.Ordinal))
                return;
            if (IsCoverSyncWithKeyboard)
            {
                _isApplyingLighting = true;
                try { CoverHexColor = hex; }
                finally { _isApplyingLighting = false; }
            }
            if (IsModeKeySyncWithKeyboard)
            {
                _loadingDeviceEditor = true;
                try
                {
                    DeviceLightingColorHex = hex;
                    DeviceLightingBrightness = idleOff ? 0 : RgbBrightness;
                }
                finally { _loadingDeviceEditor = false; }
            }
            _ = QueueLighting(LightingWork.Frame);
        });
    }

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
            int clamped = Math.Clamp(m, 1, 4);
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
            CoverLightingMode = cover.Mode;
            CoverHexColor = NormalizeHex(cover.ColorHex);
            // Brightness 0 replaces the old on/off switch.
            CoverBrightness = cover.Enabled ? SnapBrightness(cover.Brightness) : 0;
            IsCoverLightingEnabled = CoverBrightness > 0;
            CoverSpeed = SnapBrightness(cover.Speed);
            IsCoverSyncWithKeyboard = cover.SyncWithKeyboard;
            CoverModeName = CoverLightingMode switch
            {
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
