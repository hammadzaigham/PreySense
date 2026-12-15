using System.Drawing;
using System.IO;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;
using PreySense.Lighting;
using PreySense.Lighting.Layout;
using PreySense.Lighting.Profiles;
using PreySense.Rgb;
using EngineRgb = PreySense.Lighting.Rgb;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    [Flags]
    internal enum LightingWork { None = 0, Keyboard = 1, Cover = 2, Save = 4, Brightness = 8, Frame = 16, Timeout = 32 }
    internal sealed record LightingRequest(KeyboardLightingConfig Keyboard, CoverLightingConfig Cover, LightingWork Work,
        int? SavedKeyboardBrightness = null);

    internal static LightingRequest MergeLightingRequests(LightingRequest pending, LightingRequest latest)
    {
        // Animation samples are transient: they must never replace or inherit a settings save.
        if (latest.Work == LightingWork.Frame && pending.Work != LightingWork.Frame) return pending;
        if (pending.Work == LightingWork.Frame && latest.Work != LightingWork.Frame) return latest;
        return latest with { Work = pending.Work | latest.Work };
    }
    private readonly LatestBackgroundWorker<LightingRequest> _lightingWorker;

    // Only the dispatcher captures mutable editor state; the worker owns these copies.
    private LightingRequest CaptureLighting(LightingWork work)
    {
        _isApplyingLighting = true;
        try
        {
            string selected = SelectedHexColor;
            string z1 = _zoneHexColors[0], z2 = _zoneHexColors[1], z3 = _zoneHexColors[2], z4 = _zoneHexColors[3];
            int brightness = RgbBrightness;
            bool isSoftware = IsSoftwareEffectTag(_lightingEffectTag);
            bool idleOff = isSoftware && _hw is ProductionHardwareService prod && prod.LightingEngine.IsIdleDimmed;

            if (work.HasFlag(LightingWork.Frame) && isSoftware)
            {
                string live = AverageZoneHexColor();
                selected = z1 = z2 = z3 = z4 = live;
            }
            if (idleOff)
                brightness = 0;

            Dictionary<string, string>? paintedKeys = null;
            if (string.Equals(_lightingEffectTag, "RS:custom", StringComparison.OrdinalIgnoreCase))
            {
                paintedKeys = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                foreach (var k in KeyMap.Keys)
                {
                    var c = Effects.Painted[k.Cell];
                    if (c != EngineRgb.Black)
                        paintedKeys[k.Label] = c.ToString();
                }
            }

            return new(new()
            {
                Brightness = brightness, Speed = RgbSpeed, BacklightTimeoutSeconds = KbdTimeoutSeconds,
                SelectedColorHex = selected, SelectedZone = SelectedRgbZone, SyncZones = IsRgbSyncZonesEnabled,
                Zone1ColorHex = z1, Zone2ColorHex = z2, Zone3ColorHex = z3, Zone4ColorHex = z4,
                ZoneBrightness = _zoneBrightnessLevels is not null ? (int[])_zoneBrightnessLevels.Clone() : null,
                ZoneBaseColors = _zoneBaseHexColors is not null ? (string[])_zoneBaseHexColors.Clone() : null,
                EffectTag = _lightingEffectTag, PresetTheme = _selectedZonePreset,
                Direction = HasKeyboardLightingDirection ? KeyboardLightingDirection : _keyboardLightingDirection,
                SecondaryColorHex = SecondaryHexColor,
                ThirdColorHex = ThirdHexColor,
                FourthColorHex = FourthHexColor,
                UseFourColors = UseFourLightingColors,
                AutoColor = IsLightingAutoColor,
                OverlayEffectId = LightingOverlayEffectId,
                AnimationName = Effects.Animation.Animation?.Name ?? LightingAnimationName,
                PaintedKeys = paintedKeys,
            }, new()
            {
                Enabled = CoverLightingMode != 0 && (CoverLightingMode == 4 || CoverBrightness > 0), Mode = CoverLightingMode, ColorHex = CoverHexColor,
                Brightness = CoverBrightness, Speed = CoverSpeed, SyncWithKeyboard = IsCoverSyncWithKeyboard
            }, work, SavedKeyboardBrightness: RgbBrightness);
        }
        finally { _isApplyingLighting = false; }
    }

    private Task QueueLighting(LightingWork work)
    {
        if (_disposed) return Task.CompletedTask;
        if (!_dispatcher.CheckAccess())
            return _dispatcher.InvokeAsync(() => QueueLighting(work)).Task.Unwrap();
        return _lightingWorker.Submit(CaptureLighting(work));
    }

    private static IEffect? ResolveSoftwareEffectForTag(string effectTag, bool isZoneKeyboard)
    {
        if (string.IsNullOrWhiteSpace(effectTag)) return null;
        if (effectTag.StartsWith("RS:", StringComparison.Ordinal))
            return Effects.Find(effectTag[3..]);
        if (effectTag.StartsWith("DYN:", StringComparison.Ordinal))
            return Effects.Find(LightingEditorViewModel.LegacyDynToEffectId(effectTag[4..], isZoneKeyboard));
        return null;
    }

    private static EngineRgb ToEngineRgb(Color c) => new(c.R, c.G, c.B);

    internal void ApplyLightingRequest(LightingRequest request)
    {
        if (_disposed) return;
        var keyboard = request.Keyboard;
        var cover = request.Cover;
        var color = ParseColorOrDefault(keyboard.SelectedColorHex);
        var color2 = ParseColorOrDefault(keyboard.SecondaryColorHex);
        bool keyboardMode = keyboard.EffectTag.Equals("MODE", StringComparison.OrdinalIgnoreCase)
            || keyboard.EffectTag.Equals("HW:Mode", StringComparison.OrdinalIgnoreCase);
        var sharedLighting = ConfigurationService.Instance.GetCurrent().Lighting;
        byte brightness = (byte)Math.Clamp(keyboardMode ? sharedLighting.ModeBrightness : keyboard.Brightness, 0, 100);
        bool fullKeyboard = request.Work.HasFlag(LightingWork.Keyboard);
        bool brightnessOnly = request.Work.HasFlag(LightingWork.Brightness);
        bool isZoneKeyboard = !IsPerKeyKeyboard;
        var softwareEffect = !keyboardMode ? ResolveSoftwareEffectForTag(keyboard.EffectTag, isZoneKeyboard) : null;
        bool engineDrivesContinuous = false;

        if (fullKeyboard)
        {
            if (keyboardMode)
            {
                if (_hw is ProductionHardwareService prodMode)
                    prodMode.LightingEngine.Stop();
                // Resolve on every apply; stale static colors cannot replace Mode.
                var (z1, z2, z3, z4) = ModeKeyLighting.GetZoneColors(ActivePowerMode, sharedLighting.PowerModeColors);
                _hw.SetRgbAllZones(
                    ParseColorOrDefault(z1), ParseColorOrDefault(z2),
                    ParseColorOrDefault(z3), ParseColorOrDefault(z4), brightness);
            }
            else if (softwareEffect is not null)
            {
                if (_hw is ProductionHardwareService prod)
                {
                    var engine = prod.LightingEngine;
                    _hw.NoteKeyboardBrightness(brightness);
                    engine.IdleTimeoutSeconds = keyboard.BacklightTimeoutSeconds;
                    double speedMultiplier = Math.Clamp(0.2 + (Math.Clamp(keyboard.Speed, 0, 100) / 100.0) * 2.8, 0.1, 4.0);
                    int zoneCount = KeyboardZoneCount;

                    if (softwareEffect == Effects.Animation
                        && !string.IsNullOrWhiteSpace(keyboard.AnimationName)
                        && Effects.Animation.Animation is null)
                    {
                        string animFolder = Path.Combine(
                            Path.GetDirectoryName(ConfigurationService.Instance.ConfigPath) ?? AppContext.BaseDirectory,
                            "lighting", "animations");
                        if (AnimationStore.Load(keyboard.AnimationName, animFolder) is { } loadedAnim)
                            Effects.Animation.Show(loadedAnim.Compile(), fromStart: true);
                    }

                    engine.UpdateSettings(s =>
                    {
                        s.Color = ToEngineRgb(color);
                        s.Color2 = softwareEffect is RippleEffect ? ToEngineRgb(color) : ToEngineRgb(color2);
                        s.Color3 = ToEngineRgb(ParseColorOrDefault(keyboard.ThirdColorHex));
                        s.Color4 = ToEngineRgb(ParseColorOrDefault(keyboard.FourthColorHex));
                        s.UseFourColors = keyboard.UseFourColors;
                        s.Speed = speedMultiplier;
                        s.AutoColor = keyboard.AutoColor;
                        s.ZoneCount = zoneCount;
                    });
                    engine.BrightnessPercent = brightness;
                    engine.Overlay = !string.IsNullOrWhiteSpace(keyboard.OverlayEffectId)
                        && Effects.Find(keyboard.OverlayEffectId) is { WorksAsOverlay: true } ov
                            ? ov
                            : null;
                    engine.Effect = softwareEffect;
                    prod.SyncAuxiliarySinkConfigs(sharedLighting);
                    PreySense.Helpers.KeyboardActivity.NoteActivity();
                    engine.WakeFromInput();
                    engine.Start();
                    engineDrivesContinuous = engine.IsContinuousEffectSelected;
                }
            }
            else
            {
                if (_hw is ProductionHardwareService prodHw)
                    prodHw.LightingEngine.Stop();

                if (keyboard.EffectTag.StartsWith("HW:", StringComparison.Ordinal) &&
                    int.TryParse(keyboard.EffectTag.AsSpan(3), out int mode) && mode != 0)
                {
                    _hw.SetRgbHardwareEffect(mode, color.R, color.G, color.B, brightness, ToHidKeyboardSpeed(keyboard.Speed),
                        mode is 3 or 4 && keyboard.Direction is int direction ? AcerHidLightingProtocol.NativeDirection(direction) : (byte)1);
                }
                else
                {
                    _hw.SetRgbAllZones(
                        ParseColorOrDefault(keyboard.Zone1ColorHex), ParseColorOrDefault(keyboard.Zone2ColorHex),
                        ParseColorOrDefault(keyboard.Zone3ColorHex), ParseColorOrDefault(keyboard.Zone4ColorHex), brightness);
                }
            }
        }
        else if (brightnessOnly && _hw is ProductionHardwareService prod)
        {
            // Fn brightness already changed firmware; only update the cached/software-effect state.
            prod.Wmi.NoteBrightness(brightness);
            if (prod.LightingEngine.IsRunning)
            {
                prod.LightingEngine.BrightnessPercent = brightness;
                engineDrivesContinuous = prod.LightingEngine.IsContinuousEffectSelected;
                if (brightness > 0 && engineDrivesContinuous)
                {
                    PreySense.Helpers.KeyboardActivity.NoteActivity();
                    prod.LightingEngine.WakeFromInput();
                }
            }
        }

        if (_hw is ProductionHardwareService prodState && !engineDrivesContinuous)
            engineDrivesContinuous = prodState.LightingEngine.IsContinuousEffectSelected;

        bool dynFrame = request.Work.HasFlag(LightingWork.Frame) && softwareEffect is not null;
        bool explicitCoverWrite = request.Work.HasFlag(LightingWork.Cover);
        bool coverWrite = explicitCoverWrite
            || ((fullKeyboard || brightnessOnly) && cover.SyncWithKeyboard && !engineDrivesContinuous);
        bool coverFrameWrite = dynFrame && cover.SyncWithKeyboard && !engineDrivesContinuous;
        bool wroteCover = (coverWrite || coverFrameWrite) && _hw.IsCoverLightingAvailable;
        if (wroteCover)
        {
            bool syncKeyboardMode = cover.SyncWithKeyboard && keyboardMode;
            bool modeCover = syncKeyboardMode || (!cover.SyncWithKeyboard && cover.Mode == 4);
            bool coverEnabled = cover.SyncWithKeyboard
                ? (syncKeyboardMode ? sharedLighting.ModeBrightness > 0 : brightness > 0)
                : (modeCover ? sharedLighting.ModeBrightness > 0 : (cover.Mode != 0 && cover.Enabled));
            int mode = !coverEnabled ? 0 : cover.SyncWithKeyboard
                ? SyncedCoverModeFromKeyboardEffect(keyboard.EffectTag)
                : cover.Mode == 4 ? 1 : cover.Mode;
            var coverColor = modeCover
                ? ParseColorOrDefault(ModeKeyLighting.SharedColorFor(sharedLighting.PowerModeColors, ActivePowerMode))
                : cover.SyncWithKeyboard
                    ? ParseColorOrDefault(ModeKeyColorFromKeyboardConfig(keyboard))
                    : ParseColorOrDefault(cover.ColorHex);
            _hw.SetCoverLogoLighting(mode, coverColor,
                (byte)Math.Clamp(modeCover ? sharedLighting.ModeBrightness
                    : cover.SyncWithKeyboard ? brightness : cover.Brightness, 0, 100),
                ToHidLogoSpeed(cover.SyncWithKeyboard ? keyboard.Speed : cover.Speed), coverEnabled);
        }

        bool wroteModeKey = !engineDrivesContinuous
            && (fullKeyboard || brightnessOnly || dynFrame)
            && AnyModeKeySyncWithKeyboard()
            && ApplySyncedModeKeyDevices(keyboard);

        if (request.Work.HasFlag(LightingWork.Timeout)
            || ((fullKeyboard || (explicitCoverWrite && wroteCover) || (brightnessOnly && (wroteCover || wroteModeKey)))
                && !engineDrivesContinuous))
        {
            TryApplyLightingTimeout(keyboard.BacklightTimeoutSeconds);
        }

        if (request.Work.HasFlag(LightingWork.Save))
        {
            var brightnessTargets = brightnessOnly
                && _hw is IExtendedLightingHardware lighting
                    ? lighting.DiscoverLightingDevices().Where(d => d.Kind == "Keyboard").Select(d => d.Id).ToArray()
                    : Array.Empty<string>();
            ConfigurationService.Instance.Update(config =>
            {
                // Idle dimming affects hardware output, never the user's saved brightness.
                if (request.SavedKeyboardBrightness is int savedBrightness)
                    keyboard.Brightness = savedBrightness;
                config.Lighting.Keyboard = keyboard;
                config.Lighting.Cover = cover;
                foreach (string id in brightnessTargets)
                    if (config.Lighting.Devices.TryGetValue(id, out var saved)) saved.Brightness = keyboard.Brightness;
            });
        }
    }

    private void TryApplyLightingTimeout(int seconds)
    {
        try { _hw.SetKbdBacklightTimeoutSeconds(seconds); }
        catch (Exception ex) { AppLogger.Log($"Keyboard lighting timeout could not be applied: {ex.Message}"); }
    }
}
