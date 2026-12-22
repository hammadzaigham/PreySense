using System.Drawing;
using System.Text.Json;

namespace PreySense.Rgb;

public sealed record OemUsbHardwareMode(byte Id, string Name, uint Flags, int SpeedMin, int SpeedMax,
    int BrightnessMin, int BrightnessMax, int DefaultSpeed, int DefaultBrightness, int DefaultDirection, int ColorMode)
{
    public bool SupportsSpeed => (Flags & 1) != 0;
    public bool SupportsDirection => (Flags & 0x0e) != 0;
    public bool SupportsColor => (Flags & 0x40) != 0;
    public bool SupportsRandomColors => (Flags & 0x80) != 0;
}
public sealed record OemUsbFeatureStep(byte[] Report, int DelayAfterMs);

public static partial class OemUsbLightingProtocol
{
    // Only the OEM mode name is portable across families. For example 03 is Wave
    // on Acer and Sunrex, but Snake on Darfon. Use the untranslated catalog name.
    public static string EffectKey(string name) => name.ToLowerInvariant() switch
    {
        "color cycle" => "neon",
        "rain drop" => "raindrop",
        var key => key
    };

    public const byte OrdinaryWaveModeId = 0x03;
    public const byte RowWaveModeId = 0x31;
    public const byte Ph1673ColorCycleModeId = 0x08;
    private const byte OemRandomBreathingModeId = 0x02;
    private const byte Ph1673ColorCycleRawSpeed = 9;
    /// <summary>Sunrex keyboard on Predator PH16-73 (Emira_ARX). OEM WAVE selection serializes as ROWWAVE.</summary>
    public const ushort Ph1673SunrexProductId = 0x667b;

    public static IReadOnlyList<OemUsbHardwareMode> GetSupportedModes(OemUsbKeyboardFamily family, ushort productId)
    {
        _ = GetLayout(family, productId);
        return Catalog.Value.Modes[family];
    }

    /// <summary>
    /// True when PredatorSense maps logical WAVE to ROWWAVE for this USB identity
    /// (Sunrex <c>05AF:667B</c> / PH16-73 FF02 keyboard).
    /// </summary>
    public static bool UsesWaveToRowWaveTranslation(OemUsbKeyboardFamily family, ushort productId) =>
        family == OemUsbKeyboardFamily.Sunrex && productId == Ph1673SunrexProductId;

    /// <summary>Resolves a persisted/editor mode id to the wire effect id for this keyboard.</summary>
    public static byte ResolveWireModeId(OemUsbKeyboardFamily family, ushort productId, byte logicalModeId) =>
        UsesWaveToRowWaveTranslation(family, productId)
            ? logicalModeId switch
            {
                OrdinaryWaveModeId => RowWaveModeId,
                Ph1673ColorCycleModeId => OemRandomBreathingModeId,
                _ => logicalModeId
            }
            : logicalModeId;

    /// <summary>
    /// Maps a persisted effect id into the editor-facing logical id. On PH16-73 Sunrex,
    /// legacy saved ROWWAVE (<c>0x31</c>) becomes WAVE (<c>0x03</c>) so restoration matches
    /// <see cref="GetEditorModes"/> after the raw ROWWAVE catalog entry is hidden.
    /// </summary>
    public static byte NormalizeLogicalModeId(OemUsbKeyboardFamily family, ushort productId, byte savedModeId) =>
        UsesWaveToRowWaveTranslation(family, productId) && savedModeId == RowWaveModeId
            ? OrdinaryWaveModeId
            : savedModeId;

    /// <summary>
    /// Editor-facing modes: on PH16-73 Sunrex, keep the displayed name WAVE while projecting
    /// ROWWAVE capability flags, and hide the raw ROWWAVE catalog entry.
    /// </summary>
    public static IReadOnlyList<OemUsbHardwareMode> GetEditorModes(OemUsbKeyboardFamily family, ushort productId)
    {
        var catalog = GetSupportedModes(family, productId);
        if (!UsesWaveToRowWaveTranslation(family, productId))
            return catalog;

        var rowWave = catalog.Single(mode => mode.Id == RowWaveModeId);
        var projected = new List<OemUsbHardwareMode>(catalog.Count - 1);
        foreach (var mode in catalog)
        {
            if (mode.Id == RowWaveModeId)
                continue;
            if (mode.Id == OrdinaryWaveModeId)
            {
                projected.Add(mode with
                {
                    Flags = rowWave.Flags,
                    SpeedMin = rowWave.SpeedMin,
                    SpeedMax = rowWave.SpeedMax,
                    BrightnessMin = rowWave.BrightnessMin,
                    BrightnessMax = rowWave.BrightnessMax,
                    DefaultSpeed = rowWave.DefaultSpeed,
                    DefaultBrightness = rowWave.DefaultBrightness,
                    DefaultDirection = 0,
                    ColorMode = rowWave.ColorMode
                });
                continue;
            }

            if (mode.Id == Ph1673ColorCycleModeId)
            {
                // The OEM UI has Activo, not NEON. Retain the saved logical ID, but expose
                // the actual color cycle; the OEM capture proves speed 9 and random flag E0.
                projected.Add(mode with { Name = "Color Cycle", Flags = 0,
                    DefaultSpeed = Ph1673ColorCycleRawSpeed, DefaultDirection = 0 });
                continue;
            }
            projected.Add(mode);
        }

        return projected;
    }

    /// <summary>OEM mode metadata caps native brightness at 50. UI percentages map linearly into that range.</summary>
    public static byte MapBrightnessPercent(byte percent) => (byte)(Math.Min(100, (int)percent) / 2);

    /// <summary>Builds only advertised ordinary keyboard modes. Speed and direction use the OEM raw values.</summary>
    public static IReadOnlyList<OemUsbFeatureStep> BuildModeTransfer(OemUsbKeyboardFamily family, ushort productId,
        byte modeId, Color color, byte brightnessPercent, byte? speed = null, byte direction = 0, bool randomColors = false)
    {
        byte wireModeId = ResolveWireModeId(family, productId, modeId);
        bool ph1673 = UsesWaveToRowWaveTranslation(family, productId);
        if (ph1673 && modeId == 0)
            throw new NotSupportedException("PH16-73 OFF uses the direct per-key zero-brightness transfer.");
        if (ph1673 && modeId == Ph1673ColorCycleModeId)
        {
            speed = Ph1673ColorCycleRawSpeed;
            direction = 0;
            randomColors = true;
        }
        else if (wireModeId != modeId)
        {
            // ROWWAVE rejects direction and color overrides; keep saved WAVE prefs out of the wire request.
            direction = 0;
            randomColors = false;
        }

        var mode = GetSupportedModes(family, productId).SingleOrDefault(m => m.Id == wireModeId)
            ?? throw new NotSupportedException($"Mode {modeId:X2} is not a verified {family} keyboard effect.");
        var rawSpeed = speed ?? (byte)mode.DefaultSpeed;
        if (mode.SupportsSpeed && (rawSpeed < mode.SpeedMin || rawSpeed > mode.SpeedMax))
            throw new ArgumentOutOfRangeException(nameof(speed));
        if (!mode.SupportsSpeed) rawSpeed = (byte)mode.DefaultSpeed;
        if (direction > 7 || (!mode.SupportsDirection && direction != 0))
            throw new ArgumentOutOfRangeException(nameof(direction));
        if (randomColors && !mode.SupportsRandomColors)
            throw new ArgumentException("This mode has no recovered random-color capability.", nameof(randomColors));
        var brightness = MapBrightnessPercent(brightnessPercent);
        var rgb = mode.SupportsColor && !randomColors ? color : Color.Black;
        byte[] Command(params byte[] data)
        {
            if (data.Length != 7) throw new InvalidOperationException();
            var report = new byte[9];
            data.CopyTo(report, 1);
            report[8] = unchecked((byte)~data.Sum(b => b));
            return report;
        }
        byte[] Begin() => Command(0xb1, 0, 0, 0, 0, 0, 0);
        byte[] Reset() => Command(8, 2, 0, 0, 0, 0, 0);
        byte[] Rgb() => Command(0x14, 0, 0, rgb.R, rgb.G, rgb.B, 0);
        OemUsbFeatureStep Step(byte[] report, bool final = false) => new(report, final ? 0 : 15);
        if (modeId == 0)
        {
            if (family == OemUsbKeyboardFamily.Sunrex)
                return new[] { Step(Command(8, 1, 0, 0, 0, 0, 0), true) };
            return new[] { Step(Begin()), Step(Reset()), Step(Command(0x14, 0, 0, 0, 0, 0, 0)),
                Step(Command(8, family == OemUsbKeyboardFamily.Darfon ? (byte)0 : (byte)2, 1, 1, 0, 1, 0), true) };
        }
        var wireSpeed = unchecked((byte)(10 - rawSpeed));
        if (family == OemUsbKeyboardFamily.Sunrex)
        {
            var wireDirection = wireModeId == OrdinaryWaveModeId ? (byte)(direction + 1) : (byte)0;
            var modeReport = Command(8, 2, wireModeId, wireSpeed, brightness, randomColors ? (byte)0xe0 : (byte)0, wireDirection);
            return new[] { Step(Begin()), Step(Reset()), Step(modeReport), Step(Rgb(), true) };
        }
        var nativeMode = Command(8, family == OemUsbKeyboardFamily.Darfon ? (byte)0 : (byte)2,
            wireModeId, wireSpeed, brightness, 1, (byte)(direction + 1));
        return family == OemUsbKeyboardFamily.Darfon
            ? new[] { Step(Begin()), Step(Reset()), Step(Rgb()), Step(nativeMode, true) }
            : new[] { Step(Begin()), Step(Rgb()), Step(nativeMode, true) };
    }
}

public sealed partial class OemUsbLightingDevice
{
    public IReadOnlyList<OemUsbHardwareMode> GetSupportedModes() => OemUsbLightingProtocol.GetSupportedModes(Family, ProductId);
    public IReadOnlyList<OemUsbHardwareMode> GetEditorModes() => OemUsbLightingProtocol.GetEditorModes(Family, ProductId);

    public bool TryApplyMode(byte modeId, Color color, byte brightnessPercent, byte? speed = null,
        byte direction = 0, bool randomColors = false)
    {
        if (modeId == 0 && OemUsbLightingProtocol.UsesWaveToRowWaveTranslation(Family, ProductId))
            // OEM OFF is a direct per-key frame committed at brightness zero, not effect 00.
            return ApplyColors(Array.Empty<Color>(), 0);
        var steps = OemUsbLightingProtocol.BuildModeTransfer(Family, ProductId, modeId, color, brightnessPercent, speed, direction, randomColors);
        lock (_gate)
        {
            if (_disposed) { LastError = "Device is closed."; return false; }
            if (!_initialized)
            {
                if (!WriteOutput(OemUsbLightingProtocol.BuildInitializationReport())) return false;
                Thread.Sleep(2);
                _initialized = true;
            }
            foreach (var step in steps)
            {
                if (!WriteFeature(step.Report)) return false;
                if (step.DelayAfterMs != 0) Thread.Sleep(step.DelayAfterMs);
            }
            LastError = null;
            return true;
        }
    }
}
