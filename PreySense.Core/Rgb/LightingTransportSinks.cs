// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Drawing;
using System.Runtime.Versioning;
using System.Security.Cryptography;
using System.Text;
using PreySense.Lighting;
using PreySense.Lighting.Engine;
using PreySense.Lighting.Layout;
using LightingRgb = PreySense.Lighting.Rgb;

namespace PreySense.Rgb;

/// <summary>
/// Thin <see cref="ILightingTransportSink"/> adapters connecting <see cref="UnifiedLightingEngine"/>
/// to PreySense's verified USB, ENEK, Acer HID, and Acer EC hardware transports.
/// </summary>
internal static class LightingSinkHelpers
{
    public static uint PackBbGgRr(LightingRgb c) => (uint)(c.R | (c.G << 8) | (c.B << 16));
    public static uint PackRrGgBb(LightingRgb c) => (uint)((c.R << 16) | (c.G << 8) | c.B);

    public static string StableId(string text) =>
        Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(text)))[..16];

    public static byte MapBuiltInToLegacyKeyboardMode(BuiltInEffect builtIn) => builtIn switch
    {
        BuiltInEffect.Static => 0,
        BuiltInEffect.Breathing => 1,
        BuiltInEffect.Neon => 2,
        BuiltInEffect.Wave => 3,
        BuiltInEffect.Ripple => 4,
        BuiltInEffect.Spot => 5,
        BuiltInEffect.Snake => 6,
        BuiltInEffect.Star => 7,
        _ => 1,
    };

    public static byte MapBuiltInToAcerHidMode(BuiltInEffect builtIn) => builtIn switch
    {
        BuiltInEffect.Static => 2,
        BuiltInEffect.Breathing => 4,
        BuiltInEffect.Neon => 5,
        BuiltInEffect.Wave => 7,
        BuiltInEffect.Ripple => 8,
        BuiltInEffect.Spot => 9,
        BuiltInEffect.Snake => 10,
        BuiltInEffect.Star => 11,
        _ => 4,
    };

    public static byte MapBuiltInToCoverLogoMode(BuiltInEffect builtIn) => builtIn switch
    {
        BuiltInEffect.Static => 1,
        BuiltInEffect.Breathing => 2,
        BuiltInEffect.Neon or BuiltInEffect.Wave => 3,
        _ => 1,
    };

    public static byte ToHidKeyboardSpeed(int speedPercent) =>
        (byte)Math.Clamp((int)Math.Round(Math.Max(speedPercent, 1) / 10.0), 1, 10);
}

/// <summary>Per-key OEM USB keyboard sink (Acer/Darfon/Sunrex) running up to 60 FPS with zero per-frame allocations.</summary>
[SupportedOSPlatform("windows")]
internal sealed class OemUsbPerKeySink : ILightingTransportSink
{
    private readonly OemUsbLightingDevice _device;
    private readonly int[] _oemToFrameCell;
    private readonly LightingRgb[] _oemBuffer;
    private readonly uint[] _packedRgb;

    public OemUsbPerKeySink(OemUsbLightingDevice device)
    {
        _device = device ?? throw new ArgumentNullException(nameof(device));
        DeviceId = "usb:" + LightingSinkHelpers.StableId(device.Id);
        var pairs = new (int OemIndex, string Name)[device.Keys.Count];
        int maxIndex = 0;
        for (int i = 0; i < device.Keys.Count; i++)
        {
            var k = device.Keys[i];
            pairs[i] = (k.Index, k.Name);
            if (k.Index > maxIndex) maxIndex = k.Index;
        }
        LedCount = maxIndex + 1;
        _oemToFrameCell = OemKeyBridge.BuildOemIndexToFrameCellMap(pairs, LedCount);
        _oemBuffer = new LightingRgb[_oemToFrameCell.Length];
        _packedRgb = new uint[_oemToFrameCell.Length];
    }

    public string DeviceId { get; }
    public LightingSinkKind Kind => LightingSinkKind.PerKeyKeyboard;
    public int LedCount { get; }
    public int MaxTargetFps => 60;
    public bool SupportsHardwareEffects => true;

    public bool ApplyFrame(ReadOnlySpan<LightingRgb> frameCells, int brightnessPercent)
    {
        OemKeyBridge.MapFrameToOemBuffer(frameCells, _oemToFrameCell, _oemBuffer);
        for (int i = 0; i < _oemBuffer.Length; i++)
            _packedRgb[i] = LightingSinkHelpers.PackRrGgBb(_oemBuffer[i]);
        return _device.ApplyPackedRgbColors(_packedRgb, (byte)Math.Clamp(brightnessPercent, 0, 100));
    }

    public bool ApplyStatic(IReadOnlyList<LightingRgb> ledColors, int brightnessPercent)
    {
        if (ledColors.Count == 0) return false;
        if (ledColors.Count == 1)
        {
            uint c = LightingSinkHelpers.PackRrGgBb(ledColors[0]);
            Array.Fill(_packedRgb, c);
        }
        else
        {
            int count = Math.Min(ledColors.Count, _packedRgb.Length);
            for (int i = 0; i < count; i++)
                _packedRgb[i] = LightingSinkHelpers.PackRrGgBb(ledColors[i]);
            if (count < _packedRgb.Length)
                Array.Clear(_packedRgb, count, _packedRgb.Length - count);
        }
        return _device.ApplyPackedRgbColors(_packedRgb, (byte)Math.Clamp(brightnessPercent, 0, 100));
    }

    public bool ApplyHardwareEffect(int modeId, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors)
    {
        byte logical = OemUsbLightingProtocol.NormalizeLogicalModeId(
            _device.Family, _device.ProductId, unchecked((byte)modeId));
        var mode = _device.GetEditorModes().FirstOrDefault(m => m.Id == logical)
            ?? _device.GetEditorModes().FirstOrDefault();
        if (mode is null) return false;

        int speed = LightingModeInfo.NativeSpeed(speedPercent, mode.SpeedMin, mode.SpeedMax);
        byte safeDirection = mode.SupportsDirection ? (byte)Math.Clamp(direction, 0, 7) : (byte)0;
        bool safeRandom = randomColors && mode.SupportsRandomColors;
        return _device.TryApplyMode(
            mode.Id,
            Color.FromArgb(color.R, color.G, color.B),
            (byte)Math.Clamp(brightnessPercent, 0, 100),
            (byte)speed,
            safeDirection,
            safeRandom);
    }

    public bool ApplyBuiltInHardwareEffect(BuiltInEffect effect, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors)
    {
        if (effect == BuiltInEffect.Static)
        {
            uint c = LightingSinkHelpers.PackRrGgBb(color);
            Array.Fill(_packedRgb, c);
            return _device.ApplyPackedRgbColors(_packedRgb, (byte)Math.Clamp(brightnessPercent, 0, 100));
        }

        string targetKeyword = effect switch
        {
            BuiltInEffect.Breathing => "breath",
            BuiltInEffect.Wave => "wave",
            BuiltInEffect.Neon => "neon",
            BuiltInEffect.Ripple => "ripple",
            BuiltInEffect.Spot => "zoom",
            BuiltInEffect.Snake => "snake",
            BuiltInEffect.Star => "twink",
            BuiltInEffect.Raindrop => "raindrop",
            BuiltInEffect.Lightning => "lightning",
            _ => "neon",
        };
        var modes = _device.GetEditorModes();
        var mode = modes.FirstOrDefault(m => m.Name.Contains(targetKeyword, StringComparison.OrdinalIgnoreCase))
            ?? modes.FirstOrDefault(m => m.Name.Contains("neon", StringComparison.OrdinalIgnoreCase)
                || m.Name.Contains("color cycle", StringComparison.OrdinalIgnoreCase))
            ?? modes.FirstOrDefault();
        if (mode is null) return false;
        return ApplyHardwareEffect(mode.Id, color, speedPercent, brightnessPercent, direction, randomColors);
    }
}

/// <summary>ENEK5130 4-zone HID keyboard sink capped at 15 FPS with zero per-frame allocations.</summary>
[SupportedOSPlatform("windows")]
internal sealed class EnekZoneKeyboardSink : ILightingTransportSink
{
    private readonly EnekRgbClient _client;
    private readonly Action<int>? _onHardwareApplied;
    private readonly LightingRgb[] _zones = new LightingRgb[4];
    private readonly uint[] _packed = new uint[4];

    public EnekZoneKeyboardSink(EnekRgbClient client, Action<int>? onHardwareApplied = null)
    {
        _client = client ?? throw new ArgumentNullException(nameof(client));
        _onHardwareApplied = onHardwareApplied;
    }

    public string DeviceId => "enek-keyboard";
    public LightingSinkKind Kind => LightingSinkKind.ZoneKeyboard;
    public int LedCount => 4;
    public int MaxTargetFps => 15;
    public bool SupportsHardwareEffects => true;

    public bool ApplyFrame(ReadOnlySpan<LightingRgb> frameCells, int brightnessPercent)
    {
        ZoneLayout.Average(frameCells, 4, _zones);
        for (int i = 0; i < 4; i++)
            _packed[i] = LightingSinkHelpers.PackBbGgRr(_zones[i]);
        return _client.SetPackedZoneColors(_packed, (byte)Math.Clamp(brightnessPercent, 0, 100));
    }

    public bool ApplyStatic(IReadOnlyList<LightingRgb> ledColors, int brightnessPercent)
    {
        if (ledColors.Count == 0) return false;
        for (int i = 0; i < 4; i++)
            _packed[i] = LightingSinkHelpers.PackBbGgRr(ledColors[i < ledColors.Count ? i : 0]);
        int bri = Math.Clamp(brightnessPercent, 0, 100);
        bool ok = _client.SetPackedZoneColors(_packed, (byte)bri);
        if (ok) _onHardwareApplied?.Invoke(bri);
        return ok;
    }

    public bool ApplyHardwareEffect(int modeId, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors)
    {
        byte legacyMode = LightingSinkHelpers.MapBuiltInToLegacyKeyboardMode((BuiltInEffect)modeId);
        int bri = Math.Clamp(brightnessPercent, 0, 100);
        if (legacyMode == 0)
        {
            uint packed = LightingSinkHelpers.PackBbGgRr(color);
            Array.Fill(_packed, packed);
            bool staticOk = _client.SetPackedZoneColors(_packed, (byte)bri);
            if (staticOk) _onHardwareApplied?.Invoke(bri);
            return staticOk;
        }
        byte speed = LightingSinkHelpers.ToHidKeyboardSpeed(speedPercent);
        byte nativeDir = AcerHidLightingProtocol.NativeDirection(Math.Clamp(direction, 0, 5));
        bool ok = _client.SetDynamicEffect(legacyMode, Color.FromArgb(color.R, color.G, color.B), (byte)bri, speed, nativeDir);
        if (ok) _onHardwareApplied?.Invoke(bri);
        return ok;
    }
}

/// <summary>Acer KYD100 HID target sink supporting 3/4-zone keyboard (0x21), lightbars (0x20..0x25), logos (0x80/0x83/0x84), and Mode/Turbo key (0x64/0x65).</summary>
[SupportedOSPlatform("windows")]
internal sealed class AcerHidTransportSink : ILightingTransportSink
{
    private readonly AcerHidLightingDevice _device;
    private readonly Action<int>? _onHardwareApplied;
    private readonly LightingRgb[] _leds;
    private readonly uint[] _packed;

    public AcerHidTransportSink(AcerHidLightingDevice device, Action<int>? onHardwareApplied = null)
    {
        _device = device ?? throw new ArgumentNullException(nameof(device));
        _onHardwareApplied = onHardwareApplied;
        LedCount = Math.Max(1, device.LedCount);
        _leds = new LightingRgb[LedCount];
        _packed = new uint[LedCount];
        Kind = device.Target switch
        {
            0x21 => LightingSinkKind.ZoneKeyboard,
            >= 0x20 and <= 0x25 => LightingSinkKind.LightBar,
            0x64 or 0x65 => LightingSinkKind.ModeKey,
            _ => LightingSinkKind.CoverLogo,
        };
        MaxTargetFps = device.Target switch
        {
            0x21 => 15,
            0x64 or 0x65 => 10,
            _ => 30,
        };
    }

    public string DeviceId => _device.Id;
    public LightingSinkKind Kind { get; }
    public int LedCount { get; }
    public int MaxTargetFps { get; }
    public bool SupportsHardwareEffects => true;

    public bool ApplyFrame(ReadOnlySpan<LightingRgb> frameCells, int brightnessPercent)
    {
        FrameProjection.ProjectToLeds(frameCells, Kind, _leds);
        for (int i = 0; i < LedCount; i++)
            _packed[i] = LightingSinkHelpers.PackBbGgRr(_leds[i]);
        _device.ApplyColors(_packed, (byte)Math.Clamp(brightnessPercent, 0, 100));
        return true;
    }

    public bool ApplyStatic(IReadOnlyList<LightingRgb> ledColors, int brightnessPercent)
    {
        if (ledColors.Count == 0) return false;
        for (int i = 0; i < LedCount; i++)
            _packed[i] = LightingSinkHelpers.PackBbGgRr(ledColors[i < ledColors.Count ? i : 0]);
        int bri = Math.Clamp(brightnessPercent, 0, 100);
        _device.ApplyColors(_packed, (byte)bri);
        if (Kind == LightingSinkKind.ZoneKeyboard) _onHardwareApplied?.Invoke(bri);
        return true;
    }

    public bool ApplyHardwareEffect(int modeId, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors)
    {
        byte hidMode = unchecked((byte)modeId);
        return ApplyResolvedHardwareEffect(hidMode, color, speedPercent, brightnessPercent, direction);
    }

    public bool ApplyBuiltInHardwareEffect(BuiltInEffect effect, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors)
    {
        byte hidMode = LightingSinkHelpers.MapBuiltInToAcerHidMode(effect);
        return ApplyResolvedHardwareEffect(hidMode, color, speedPercent, brightnessPercent, direction);
    }

    private bool ApplyResolvedHardwareEffect(byte hidMode, LightingRgb color, int speedPercent, int brightnessPercent, int direction)
    {
        if (!_device.Modes.Any(m => m.Value == hidMode))
            hidMode = _device.Modes.FirstOrDefault()?.Value ?? 2;

        int bri = Math.Clamp(brightnessPercent, 0, 100);
        if (hidMode == 2)
        {
            uint packed = LightingSinkHelpers.PackBbGgRr(color);
            Array.Fill(_packed, packed);
            _device.ApplyColors(_packed, (byte)bri);
            if (Kind == LightingSinkKind.ZoneKeyboard) _onHardwareApplied?.Invoke(bri);
            return true;
        }

        byte speed = _device.MaximumSpeed == 0
            ? (byte)0
            : (byte)LightingModeInfo.NativeSpeed(speedPercent, 1, _device.MaximumSpeed);
        byte dir = _device.HasDirectionField
            ? AcerHidLightingProtocol.NativeDirection(Math.Clamp(direction, 0, 5))
            : (byte)0;
        _device.ApplyMode(hidMode, speed, (byte)bri, dir, color.R, color.G, color.B);
        if (Kind == LightingSinkKind.ZoneKeyboard) _onHardwareApplied?.Invoke(bri);
        return true;
    }
}

/// <summary>Acer WMI EC lighting sink for 3-zone / 4-zone EC keyboards, EC lightbars, and EC base/cover logos at 10 FPS.</summary>
[SupportedOSPlatform("windows")]
internal sealed class AcerEcTransportSink : ILightingTransportSink
{
    private readonly AcerEcLightingDevice _device;
    private readonly Action<int>? _onHardwareApplied;
    private readonly LightingRgb[] _leds;
    private readonly uint[] _packed;

    public AcerEcTransportSink(AcerEcLightingDevice device, Action<int>? onHardwareApplied = null)
    {
        _device = device ?? throw new ArgumentNullException(nameof(device));
        _onHardwareApplied = onHardwareApplied;
        LedCount = Math.Max(1, device.LedCount);
        _leds = new LightingRgb[LedCount];
        _packed = new uint[LedCount];
        Kind = device.IsKeyboard
            ? LightingSinkKind.ZoneKeyboard
            : device.IsLogo
                ? LightingSinkKind.CoverLogo
                : LightingSinkKind.LightBar;
    }

    public string DeviceId => _device.Id;
    public LightingSinkKind Kind { get; }
    public int LedCount { get; }
    public int MaxTargetFps => 10;
    public bool SupportsHardwareEffects => true;

    public bool ApplyFrame(ReadOnlySpan<LightingRgb> frameCells, int brightnessPercent)
    {
        FrameProjection.ProjectToLeds(frameCells, Kind, _leds);
        for (int i = 0; i < LedCount; i++)
            _packed[i] = LightingSinkHelpers.PackBbGgRr(_leds[i]);
        _device.ApplyFrameColors(_packed, (byte)Math.Clamp(brightnessPercent, 0, 100));
        return true;
    }

    public bool ApplyStatic(IReadOnlyList<LightingRgb> ledColors, int brightnessPercent)
    {
        if (ledColors.Count == 0) return false;
        for (int i = 0; i < LedCount; i++)
            _packed[i] = LightingSinkHelpers.PackBbGgRr(ledColors[i < ledColors.Count ? i : 0]);
        int bri = Math.Clamp(brightnessPercent, 0, 100);
        _device.ApplyColors(_packed, (byte)bri);
        if (Kind == LightingSinkKind.ZoneKeyboard) _onHardwareApplied?.Invoke(bri);
        return true;
    }

    public bool ApplyHardwareEffect(int modeId, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors) =>
        ApplyBuiltInHardwareEffect((BuiltInEffect)modeId, color, speedPercent, brightnessPercent, direction, randomColors);

    public bool ApplyBuiltInHardwareEffect(BuiltInEffect effect, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors)
    {
        int bri = Math.Clamp(brightnessPercent, 0, 100);
        if (_device.IsLogo)
        {
            if (effect == BuiltInEffect.Static)
            {
                _packed[0] = LightingSinkHelpers.PackBbGgRr(color);
                _device.ApplyColors(_packed, (byte)bri);
                return true;
            }
            byte logoMode = effect == BuiltInEffect.Breathing ? (byte)3 : (byte)4;
            byte logoSpeed = (byte)Math.Clamp((int)Math.Round(Math.Max(speedPercent, 1) / 10.0), 1, 9);
            _device.ApplyMode(logoMode, logoSpeed, (byte)bri, 0, color.R, color.G, color.B);
            return true;
        }

        byte ecMode = LightingSinkHelpers.MapBuiltInToLegacyKeyboardMode(effect);
        if (ecMode == 0)
        {
            uint packed = LightingSinkHelpers.PackBbGgRr(color);
            Array.Fill(_packed, packed);
            _device.ApplyColors(_packed, (byte)bri);
            if (Kind == LightingSinkKind.ZoneKeyboard) _onHardwareApplied?.Invoke(bri);
            return true;
        }
        byte speed = (byte)Math.Clamp((int)Math.Round(Math.Max(speedPercent, 1) / 10.0), 1, 9);
        byte dir = AcerHidLightingProtocol.NativeDirection(Math.Clamp(direction, 0, 5));
        _device.ApplyMode(ecMode, speed, (byte)bri, dir, color.R, color.G, color.B);
        if (Kind == LightingSinkKind.ZoneKeyboard) _onHardwareApplied?.Invoke(bri);
        return true;
    }
}

/// <summary>Darfon USB Cover Logo (<c>0D62:BA51</c>) sink supporting 30 FPS software sync and hardware effects.</summary>
[SupportedOSPlatform("windows")]
internal sealed class DarfonCoverLogoSink : ILightingTransportSink
{
    private readonly DarfonCoverLogoDevice _device;
    private readonly LightingRgb[] _leds = new LightingRgb[DarfonCoverLogoProtocol.SegmentCount];
    private readonly uint[] _packed = new uint[DarfonCoverLogoProtocol.SegmentCount];

    public DarfonCoverLogoSink(DarfonCoverLogoDevice device)
    {
        _device = device ?? throw new ArgumentNullException(nameof(device));
        DeviceId = "usb:" + LightingSinkHelpers.StableId(device.Id);
    }

    public string DeviceId { get; }
    public LightingSinkKind Kind => LightingSinkKind.CoverLogo;
    public int LedCount => DarfonCoverLogoProtocol.SegmentCount;
    public int MaxTargetFps => 30;
    public bool SupportsHardwareEffects => true;

    public bool ApplyFrame(ReadOnlySpan<LightingRgb> frameCells, int brightnessPercent)
    {
        FrameProjection.ProjectToLeds(frameCells, Kind, _leds);
        for (int i = 0; i < _leds.Length; i++)
            _packed[i] = LightingSinkHelpers.PackBbGgRr(_leds[i]);
        return _device.ApplyPackedBbGgRrColors(_packed, (byte)Math.Clamp(brightnessPercent, 0, 100), forceHeader: false);
    }

    public bool ApplyStatic(IReadOnlyList<LightingRgb> ledColors, int brightnessPercent)
    {
        if (ledColors.Count == 0) return false;
        for (int i = 0; i < _packed.Length; i++)
            _packed[i] = LightingSinkHelpers.PackBbGgRr(ledColors[i < ledColors.Count ? i : 0]);
        return _device.ApplyPackedBbGgRrColors(_packed, (byte)Math.Clamp(brightnessPercent, 0, 100), forceHeader: true);
    }

    public bool ApplyHardwareEffect(int modeId, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors)
    {
        int bri = Math.Clamp(brightnessPercent, 0, 100);
        byte darfonMode = modeId switch
        {
            DarfonCoverLogoProtocol.ModeStatic => DarfonCoverLogoProtocol.ModeStatic,
            DarfonCoverLogoProtocol.ModeWave => DarfonCoverLogoProtocol.ModeWave,
            _ => DarfonCoverLogoProtocol.ModeNeon
        };
        return _device.ApplyMode(darfonMode, (byte)bri, color.R, color.G, color.B);
    }

    public bool ApplyBuiltInHardwareEffect(BuiltInEffect effect, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors)
    {
        byte darfonMode = effect switch
        {
            BuiltInEffect.Static => DarfonCoverLogoProtocol.ModeStatic,
            BuiltInEffect.Wave => DarfonCoverLogoProtocol.ModeWave,
            _ => DarfonCoverLogoProtocol.ModeNeon
        };
        return ApplyHardwareEffect(darfonMode, color, speedPercent, brightnessPercent, direction, randomColors);
    }
}

/// <summary>Fallback Cover Logo sink when target 0x83 is controlled via <see cref="EnekRgbClient.SetLogoLighting"/>.</summary>
[SupportedOSPlatform("windows")]
internal sealed class EnekCoverLogoSink : ILightingTransportSink
{
    private readonly EnekRgbClient _client;
    private readonly LightingRgb[] _single = new LightingRgb[1];

    public EnekCoverLogoSink(EnekRgbClient client)
    {
        _client = client ?? throw new ArgumentNullException(nameof(client));
    }

    public string DeviceId => "legacy-cover-logo";
    public LightingSinkKind Kind => LightingSinkKind.CoverLogo;
    public int LedCount => 1;
    public int MaxTargetFps => 15;
    public bool SupportsHardwareEffects => true;

    public bool ApplyFrame(ReadOnlySpan<LightingRgb> frameCells, int brightnessPercent)
    {
        FrameProjection.ProjectToLeds(frameCells, Kind, _single);
        var c = _single[0];
        int bri = Math.Clamp(brightnessPercent, 0, 100);
        return _client.SetLogoLighting(bri == 0 ? 0 : 1, Color.FromArgb(c.R, c.G, c.B), (byte)bri, 1);
    }

    public bool ApplyStatic(IReadOnlyList<LightingRgb> ledColors, int brightnessPercent)
    {
        if (ledColors.Count == 0) return false;
        var c = ledColors[0];
        int bri = Math.Clamp(brightnessPercent, 0, 100);
        return _client.SetLogoLighting(bri == 0 ? 0 : 1, Color.FromArgb(c.R, c.G, c.B), (byte)bri, 1);
    }

    public bool ApplyHardwareEffect(int modeId, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors)
    {
        int bri = Math.Clamp(brightnessPercent, 0, 100);
        int logoMode = Math.Clamp(modeId, 0, 3);
        byte speed = (byte)Math.Clamp((int)Math.Round(Math.Max(speedPercent, 1) / 20.0), 1, 5);
        return _client.SetLogoLighting(bri == 0 ? 0 : logoMode, Color.FromArgb(color.R, color.G, color.B), (byte)bri, speed);
    }

    public bool ApplyBuiltInHardwareEffect(BuiltInEffect effect, LightingRgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors)
    {
        int bri = Math.Clamp(brightnessPercent, 0, 100);
        int logoMode = LightingSinkHelpers.MapBuiltInToCoverLogoMode(effect);
        byte speed = (byte)Math.Clamp((int)Math.Round(Math.Max(speedPercent, 1) / 20.0), 1, 5);
        return _client.SetLogoLighting(bri == 0 ? 0 : logoMode, Color.FromArgb(color.R, color.G, color.B), (byte)bri, speed);
    }
}
