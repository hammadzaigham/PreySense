// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using Microsoft.Win32.SafeHandles;

namespace PreySense.Rgb;

/// <summary>
/// Pure HID feature-report packet builders for the Darfon USB Cover Logo (<c>0D62:BA51</c>,
/// Usage Page <c>0xFF01</c>, 3 segments), verified against <c>DarfonUSBController.dll</c> and
/// live PH16-72 / PH18-72 descriptors and captures.
/// </summary>
public static class DarfonCoverLogoProtocol
{
    public const ushort VendorId = 0x0D62;
    public const ushort ProductId = 0xBA51;
    public const ushort UsagePage = 0xFF01;
    public const int FeatureReportLength = 9;
    public const int SegmentCount = 3;

    public const byte ModeStatic = 1;
    public const byte ModeWave = 3;
    public const byte ModeNeon = 5;

    public static void WriteChecksummedReport(Span<byte> report, byte b0, byte b1, byte b2, byte b3, byte b4, byte b5, byte b6)
    {
        if (report.Length < FeatureReportLength)
            throw new ArgumentException("Darfon feature report requires 9 bytes.", nameof(report));
        report[0] = 0x00;
        report[1] = b0;
        report[2] = b1;
        report[3] = b2;
        report[4] = b3;
        report[5] = b4;
        report[6] = b5;
        report[7] = b6;
        int sum = b0 + b1 + b2 + b3 + b4 + b5 + b6;
        report[8] = unchecked((byte)(0xFF - (sum & 0xFF)));
    }

    public static void WriteBrightnessReport(Span<byte> report, byte brightness)
    {
        byte clamped = Math.Clamp(brightness, (byte)0, (byte)100);
        WriteChecksummedReport(report, 0x08, 0x01, 0x01, 0x05, clamped, 0x01, 0x00);
    }

    public static void WriteSegmentColorReport(Span<byte> report, byte oneBasedSegment, byte red, byte green, byte blue)
    {
        if (oneBasedSegment is < 1 or > SegmentCount)
            throw new ArgumentOutOfRangeException(nameof(oneBasedSegment));
        WriteChecksummedReport(report, 0x14, 0x01, oneBasedSegment, red, green, blue, 0x03);
    }

    public static void WriteModeReports(byte mode, byte brightness, Span<byte> firstReport, Span<byte> secondReport)
    {
        byte clamped = Math.Clamp(brightness, (byte)0, (byte)100);
        switch (mode)
        {
            case ModeWave:
                WriteChecksummedReport(firstReport, 0x14, 0x03, 0x00, 0x00, 0x00, 0x00, 0x02);
                WriteChecksummedReport(secondReport, 0x08, 0x00, 0x03, 0x05, clamped, 0x08, 0x04);
                break;
            case ModeNeon:
                WriteChecksummedReport(firstReport, 0x14, 0x05, 0x00, 0x00, 0xAE, 0xC7, 0x02);
                WriteChecksummedReport(secondReport, 0x08, 0x00, 0x05, 0x05, clamped, 0x00, 0x02);
                break;
            default:
                throw new ArgumentOutOfRangeException(nameof(mode), "Unsupported Darfon cover logo hardware mode.");
        }
    }
}

/// <summary>Direct HID transport for the 3-segment Darfon USB Cover Logo (<c>0D62:BA51</c>).</summary>
[SupportedOSPlatform("windows")]
public sealed partial class DarfonCoverLogoDevice : IDisposable
{
    private readonly object _gate = new();
    private readonly SafeFileHandle _handle;
    private readonly byte[] _reportBuffer = new byte[DarfonCoverLogoProtocol.FeatureReportLength];
    private readonly byte[] _secondaryBuffer = new byte[DarfonCoverLogoProtocol.FeatureReportLength];
    private bool _staticHeaderSynced;
    private byte _lastStaticBrightness;
    private bool _disposed;

    public string Id { get; }
    public string Name => "Cover Logo";
    public int LedCount => DarfonCoverLogoProtocol.SegmentCount;
    public string? LastError { get; private set; }

    private DarfonCoverLogoDevice(string path, SafeFileHandle handle)
    {
        Id = path;
        _handle = handle;
    }

    public static IReadOnlyList<DarfonCoverLogoDevice> Discover() =>
        Discover(EnekRgbClient.EnumerateAllHidPaths().Distinct(StringComparer.OrdinalIgnoreCase).ToArray());

    internal static IReadOnlyList<DarfonCoverLogoDevice> Discover(IReadOnlyList<string> hidPaths)
    {
        var devices = new List<DarfonCoverLogoDevice>();
        if (OemUsbLightingDevice.HasHidKeyboardCollectionForDevice(hidPaths, "vid_0d62&pid_ba51"))
            return devices.AsReadOnly();

        foreach (string path in hidPaths)
        {
            if (!path.Contains("vid_0d62", StringComparison.OrdinalIgnoreCase)
                || !path.Contains("pid_ba51", StringComparison.OrdinalIgnoreCase))
            {
                continue;
            }

            SafeFileHandle? handle = null;
            try
            {
                handle = OpenFeatureHandle(path);
                if (handle is null || handle.IsInvalid) continue;
                var attributes = new HidAttributes { Size = Marshal.SizeOf<HidAttributes>() };
                if (!HidD_GetAttributes(handle, ref attributes)) continue;
                if (attributes.VendorId != DarfonCoverLogoProtocol.VendorId
                    || attributes.ProductId != DarfonCoverLogoProtocol.ProductId)
                {
                    continue;
                }

                if (!HidD_GetPreparsedData(handle, out IntPtr preparsed)) continue;
                HidCaps caps;
                try
                {
                    if (HidP_GetCaps(preparsed, out caps) != 0x00110000) continue;
                }
                finally { HidD_FreePreparsedData(preparsed); }

                if (caps.UsagePage != DarfonCoverLogoProtocol.UsagePage
                    || caps.FeatureReportByteLength != DarfonCoverLogoProtocol.FeatureReportLength)
                {
                    continue;
                }

                devices.Add(new DarfonCoverLogoDevice(path, handle));
                handle = null;
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or ExternalException)
            {
            }
            finally { handle?.Dispose(); }
        }

        return devices.AsReadOnly();
    }

    private static SafeFileHandle? OpenFeatureHandle(string path)
    {
        var handle = CreateFile(path, 0xC0000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
        if (!handle.IsInvalid) return handle;
        handle.Dispose();
        handle = CreateFile(path, 0x40000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
        if (!handle.IsInvalid) return handle;
        handle.Dispose();
        handle = CreateFile(path, 0, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
        if (!handle.IsInvalid) return handle;
        handle.Dispose();
        return null;
    }

    internal bool ApplyPackedBbGgRrColors(ReadOnlySpan<uint> colors, byte brightness, bool forceHeader = true)
    {
        if (colors.Length == 0) return false;
        lock (_gate)
        {
            if (_disposed) { LastError = "Device is closed."; return false; }
            byte clamped = Math.Clamp(brightness, (byte)0, (byte)100);
            if (forceHeader || !_staticHeaderSynced || _lastStaticBrightness != clamped)
            {
                DarfonCoverLogoProtocol.WriteBrightnessReport(_reportBuffer, clamped);
                if (!WriteFeature(_reportBuffer))
                {
                    _staticHeaderSynced = false;
                    return false;
                }
                _staticHeaderSynced = true;
                _lastStaticBrightness = clamped;
            }

            for (int i = 0; i < DarfonCoverLogoProtocol.SegmentCount; i++)
            {
                uint packed = colors[i < colors.Length ? i : 0];
                byte r = (byte)packed;
                byte g = (byte)(packed >> 8);
                byte b = (byte)(packed >> 16);
                if (clamped == 0)
                {
                    r = 0;
                    g = 0;
                    b = 0;
                }
                DarfonCoverLogoProtocol.WriteSegmentColorReport(_reportBuffer, (byte)(i + 1), r, g, b);
                if (!WriteFeature(_reportBuffer))
                {
                    _staticHeaderSynced = false;
                    return false;
                }
            }

            LastError = null;
            return true;
        }
    }

    public bool ApplyUniformColor(byte red, byte green, byte blue, byte brightness, bool forceHeader = true)
    {
        uint packed = (uint)(red | (green << 8) | (blue << 16));
        Span<uint> segments = stackalloc uint[DarfonCoverLogoProtocol.SegmentCount];
        segments.Fill(packed);
        return ApplyPackedBbGgRrColors(segments, brightness, forceHeader);
    }

    public bool ApplyMode(byte mode, byte brightness, byte red = 0, byte green = 0, byte blue = 0)
    {
        if (mode == DarfonCoverLogoProtocol.ModeStatic)
            return ApplyUniformColor(red, green, blue, brightness, forceHeader: true);

        lock (_gate)
        {
            if (_disposed) { LastError = "Device is closed."; return false; }
            _staticHeaderSynced = false;
            DarfonCoverLogoProtocol.WriteModeReports(mode, brightness, _reportBuffer, _secondaryBuffer);
            if (!WriteFeature(_reportBuffer) || !WriteFeature(_secondaryBuffer))
                return false;
            LastError = null;
            return true;
        }
    }

    public bool ApplyOff() => ApplyUniformColor(0, 0, 0, 0, forceHeader: true);

    internal void ResetSessionState()
    {
        lock (_gate)
        {
            _staticHeaderSynced = false;
        }
    }

    private bool WriteFeature(byte[] report)
    {
        if (HidD_SetFeature(_handle, report, report.Length)) return true;
        LastError = $"Darfon USB cover logo feature report failed (Win32 {Marshal.GetLastWin32Error()}).";
        return false;
    }

    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed) return;
            _disposed = true;
            _handle.Dispose();
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct HidAttributes { public int Size; public ushort VendorId, ProductId, VersionNumber; }

    [StructLayout(LayoutKind.Sequential)]
    private struct HidCaps
    {
        public ushort Usage, UsagePage, InputReportByteLength, OutputReportByteLength, FeatureReportByteLength;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 17)] public ushort[] Reserved;
        public ushort NumberLinkCollectionNodes, NumberInputButtonCaps, NumberInputValueCaps, NumberInputDataIndices;
        public ushort NumberOutputButtonCaps, NumberOutputValueCaps, NumberOutputDataIndices;
        public ushort NumberFeatureButtonCaps, NumberFeatureValueCaps, NumberFeatureDataIndices;
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeFileHandle CreateFile(string path, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
    [DllImport("hid.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool HidD_GetAttributes(SafeFileHandle handle, ref HidAttributes attributes);
    [DllImport("hid.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool HidD_GetPreparsedData(SafeFileHandle handle, out IntPtr data);
    [DllImport("hid.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool HidD_FreePreparsedData(IntPtr data);
    [DllImport("hid.dll")]
    private static extern int HidP_GetCaps(IntPtr data, out HidCaps caps);
    [DllImport("hid.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool HidD_SetFeature(SafeFileHandle handle, byte[] report, int length);
}
