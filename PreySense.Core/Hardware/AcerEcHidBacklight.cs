using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;
using Microsoft.Win32.SafeHandles;

namespace PreySense.Core.Hardware;

/// <summary>
/// Keyboard backlight auto-off through the Acer EC HID command channel, the way Acer's own
/// services do it (<c>acer::KYD100::EcHID::SetDeviceStatus</c> in AcerHardwareService and
/// AcerLightingService). The EC owns the countdown, so only the built-in keyboard wakes it.
/// <para>
/// Feature report 0xA0 on the <c>1025174B</c> collection with usage page 0xFF05, 64-byte payload:
/// <c>00 A0 | 0A 00 (command) | 01 set / 02 get | 02 (keyboard backlight) | enable u16 | brightness u16 | seconds u16</c>.
/// The reply starts with <c>00 E0</c> on success; a get reply carries enable, brightness and seconds at 6, 8 and 10.
/// </para>
/// On ENE-lit keyboards (e.g. PHN16-73) the EC only arms the countdown after this command, so Acer's
/// lighting service re-sends it after every keyboard lighting write. Storing the timeout through
/// APGe 0x88402 alone is not enough there.
/// </summary>
public sealed class AcerEcHidBacklight : IDisposable
{
    internal const byte ReportId = 0xA0;
    internal const int PayloadLength = 64;
    private const string EcHardwareId = "1025174B";
    private const ushort CommandUsagePage = 0xFF05;
    private const ushort Command = 0x000A;
    private const byte OperationSet = 0x01;
    private const byte OperationGet = 0x02;
    private const byte KeyboardBacklightDevice = 0x02;
    private const ushort SuccessCode = 0xE000;
    private static readonly long RetryBackoffTicks = Stopwatch.Frequency * 5;

    private readonly object _lock = new();
    private SafeFileHandle? _handle;
    private int _featureLength;
    private long _nextProbeTicks;
    private bool _loggedMissing;
    private bool _disposed;

    public readonly record struct Status(bool Enabled, int Brightness, int TimeoutSeconds);

    internal static byte[] BuildSetPayload(int brightness, int timeoutSeconds)
    {
        var payload = BuildHeader(OperationSet);
        WriteUInt16(payload, 6, 1);
        WriteUInt16(payload, 8, Math.Clamp(brightness, 0, 100));
        WriteUInt16(payload, 10, Math.Clamp(timeoutSeconds, 0, ushort.MaxValue));
        return payload;
    }

    internal static byte[] BuildGetPayload() => BuildHeader(OperationGet);

    private static byte[] BuildHeader(byte operation)
    {
        var payload = new byte[PayloadLength];
        payload[1] = 0xA0;
        WriteUInt16(payload, 2, Command);
        payload[4] = operation;
        payload[5] = KeyboardBacklightDevice;
        return payload;
    }

    /// <summary>Reply acknowledges the backlight command (set replies leave the data bytes at 0xFF).</summary>
    internal static bool IsAcknowledged(ReadOnlySpan<byte> reply) =>
        reply.Length >= 4 && ReadUInt16(reply, 0) == SuccessCode && ReadUInt16(reply, 2) == Command;

    internal static bool TryParseStatus(ReadOnlySpan<byte> reply, out Status status)
    {
        status = default;
        if (reply.Length < 12 || !IsAcknowledged(reply) || reply[5] != KeyboardBacklightDevice) return false;
        status = new Status(ReadUInt16(reply, 6) != 0, ReadUInt16(reply, 8), ReadUInt16(reply, 10));
        return true;
    }

    private static void WriteUInt16(byte[] buffer, int offset, int value)
    {
        buffer[offset] = (byte)value;
        buffer[offset + 1] = (byte)(value >> 8);
    }

    private static ushort ReadUInt16(ReadOnlySpan<byte> buffer, int offset) =>
        (ushort)(buffer[offset] | buffer[offset + 1] << 8);

    public bool IsAvailable
    {
        get { lock (_lock) return EnsureOpen(); }
    }

    /// <summary>Sets brightness and auto-off seconds (0 keeps the backlight on) and arms the EC countdown.</summary>
    public bool TrySet(int brightness, int timeoutSeconds)
    {
        lock (_lock)
        {
            var reply = Transact(BuildSetPayload(brightness, timeoutSeconds));
            if (reply != null && IsAcknowledged(reply)) return true;
            if (reply != null)
                AppLogger.Error($"EC HID keyboard backlight set failed: reply {Convert.ToHexString(reply, 0, 12)}.");
            return false;
        }
    }

    public bool TryGet(out Status status)
    {
        lock (_lock)
        {
            var reply = Transact(BuildGetPayload());
            status = default;
            return reply != null && TryParseStatus(reply, out status);
        }
    }

    private byte[]? Transact(byte[] payload)
    {
        if (!EnsureOpen()) return null;
        var report = new byte[_featureLength];
        report[0] = ReportId;
        payload.AsSpan(0, Math.Min(payload.Length, report.Length - 1)).CopyTo(report.AsSpan(1));
        if (!HidD_SetFeature(_handle!, report, report.Length))
        {
            Fail($"EC HID keyboard backlight write failed (Win32 {Marshal.GetLastWin32Error()}).");
            return null;
        }
        // AcerHardwareService waits 20 ms before reading the reply.
        Thread.Sleep(20);
        Array.Clear(report);
        report[0] = ReportId;
        if (!HidD_GetFeature(_handle!, report, report.Length))
        {
            Fail($"EC HID keyboard backlight read failed (Win32 {Marshal.GetLastWin32Error()}).");
            return null;
        }
        return report.AsSpan(1).ToArray();
    }

    private void Fail(string message)
    {
        AppLogger.Error(message);
        _handle?.Dispose();
        _handle = null;
        _nextProbeTicks = Stopwatch.GetTimestamp() + RetryBackoffTicks;
    }

    private bool EnsureOpen()
    {
        if (_disposed) return false;
        if (_handle is { IsInvalid: false }) return true;
        long now = Stopwatch.GetTimestamp();
        if (now < _nextProbeTicks) return false;
        _nextProbeTicks = now + RetryBackoffTicks;

        foreach (string path in EnekRgbClient.EnumerateAllHidPaths())
        {
            if (path.IndexOf(EcHardwareId, StringComparison.OrdinalIgnoreCase) < 0
                || HidModeKeyWatcher.IsWindowsExclusiveHidPath(path)) continue;
            var handle = CreateFile(path, 0xC0000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
            if (handle.IsInvalid) { handle.Dispose(); continue; }
            if (TryGetCommandFeatureLength(handle, out int length))
            {
                _handle = handle;
                _featureLength = length;
                _loggedMissing = false;
                return true;
            }
            handle.Dispose();
        }

        if (!_loggedMissing)
        {
            _loggedMissing = true;
            AppLogger.Log("EC HID keyboard backlight channel not found; using the WMI timeout only.");
        }
        return false;
    }

    private static bool TryGetCommandFeatureLength(SafeFileHandle handle, out int length)
    {
        length = 0;
        if (!HidD_GetPreparsedData(handle, out IntPtr preparsed)) return false;
        try
        {
            if (HidP_GetCaps(preparsed, out var caps) != HidpStatusSuccess) return false;
            if (caps.UsagePage != CommandUsagePage || caps.FeatureReportByteLength < PayloadLength + 1) return false;
            length = caps.FeatureReportByteLength;
            return true;
        }
        finally { HidD_FreePreparsedData(preparsed); }
    }

    public void Dispose()
    {
        lock (_lock)
        {
            _disposed = true;
            _handle?.Dispose();
            _handle = null;
        }
    }

    private const int HidpStatusSuccess = 0x00110000;

    [StructLayout(LayoutKind.Sequential)]
    private struct HidpCaps
    {
        public ushort Usage;
        public ushort UsagePage;
        public ushort InputReportByteLength;
        public ushort OutputReportByteLength;
        public ushort FeatureReportByteLength;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 17)] public ushort[] Reserved;
        public ushort NumberLinkCollectionNodes;
        public ushort NumberInputButtonCaps;
        public ushort NumberInputValueCaps;
        public ushort NumberInputDataIndices;
        public ushort NumberOutputButtonCaps;
        public ushort NumberOutputValueCaps;
        public ushort NumberOutputDataIndices;
        public ushort NumberFeatureButtonCaps;
        public ushort NumberFeatureValueCaps;
        public ushort NumberFeatureDataIndices;
    }

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_SetFeature(SafeFileHandle device, byte[] buffer, int length);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_GetFeature(SafeFileHandle device, byte[] buffer, int length);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_GetPreparsedData(SafeFileHandle device, out IntPtr preparsedData);

    [DllImport("hid.dll")]
    private static extern bool HidD_FreePreparsedData(IntPtr preparsedData);

    [DllImport("hid.dll")]
    private static extern int HidP_GetCaps(IntPtr preparsedData, out HidpCaps capabilities);

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern SafeFileHandle CreateFile(string fileName, uint access, uint share, IntPtr security,
        uint creation, uint flags, IntPtr template);
}
