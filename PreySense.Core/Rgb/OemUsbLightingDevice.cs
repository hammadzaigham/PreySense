using System.Drawing;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using Microsoft.Win32.SafeHandles;

namespace PreySense.Rgb;

/// <summary>Direct HID transport for recovered OEM keyboard products and vendor usages.</summary>
[SupportedOSPlatform("windows")]
public sealed partial class OemUsbLightingDevice : IDisposable
{
    private const ushort AcerVendorId = 0x04f2;
    private readonly object _gate = new();
    private readonly SafeFileHandle _handle;
    private readonly byte[] _frameBuffer = new byte[512];
    private readonly byte[] _outputReportBuffer = new byte[65];
    private readonly byte[] _featureReportBuffer = new byte[9];
    private Mutex? _acerMutex;
    private AcerMutexReleaser? _acerMutexReleaser;
    private long _nextAcerMutexLookupTicks;
    private bool _acerMutexInaccessible;
    private bool _initialized;
    private bool _disposed;
    public string Id { get; }
    public string Name { get; }
    public OemUsbKeyboardFamily Family { get; }
    public ushort ProductId { get; }
    public IReadOnlyList<OemUsbKey> Keys { get; }
    public string? LastError { get; private set; }

    private OemUsbLightingDevice(string path, SafeFileHandle handle, OemUsbKeyboardFamily family, ushort productId)
    {
        Id = path;
        _handle = handle;
        Family = family;
        ProductId = productId;
        Name = $"{family} USB keyboard ({productId:X4})";
        Keys = OemUsbLightingProtocol.GetKeys(family, productId);
    }

    /// <summary>Reads identity and capabilities only. Discovery does not send reports.</summary>
    public static IReadOnlyList<OemUsbLightingDevice> Discover() =>
        Discover(EnekRgbClient.EnumerateAllHidPaths().Distinct(StringComparer.OrdinalIgnoreCase).ToArray());

    internal static IReadOnlyList<OemUsbLightingDevice> Discover(IReadOnlyList<string> hidPaths)
    {
        var devices = new List<OemUsbLightingDevice>();
        bool? hasDarfonBa51Keyboard = null;
        foreach (var path in hidPaths)
        {
            // Bound probing to paths with vendor identities recovered from OEM status exports.
            if (!path.Contains("vid_04f2", StringComparison.OrdinalIgnoreCase) &&
                !path.Contains("vid_0d62", StringComparison.OrdinalIgnoreCase) &&
                !path.Contains("vid_05af", StringComparison.OrdinalIgnoreCase)) continue;
            SafeFileHandle? handle = null;
            try
            {
                handle = CreateFile(path, 0xc0000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
                if (handle.IsInvalid) continue;
                var attributes = new HidAttributes { Size = Marshal.SizeOf<HidAttributes>() };
                if (!HidD_GetAttributes(handle, ref attributes)) continue;
                OemUsbKeyboardFamily family;
                ushort expectedPage;
                switch (attributes.VendorId)
                {
                    case 0x04f2: family = OemUsbKeyboardFamily.Acer; expectedPage = 0xff02; break;
                    case 0x0d62: family = OemUsbKeyboardFamily.Darfon; expectedPage = 0xff01; break;
                    case 0x05af: family = OemUsbKeyboardFamily.Sunrex; expectedPage = 0xff02; break;
                    default: continue;
                }
                if (family == OemUsbKeyboardFamily.Darfon && attributes.ProductId == DarfonCoverLogoProtocol.ProductId)
                {
                    hasDarfonBa51Keyboard ??= HasHidKeyboardCollectionForDevice(hidPaths, "vid_0d62&pid_ba51");
                    if (!hasDarfonBa51Keyboard.Value)
                        continue; // Handled by DarfonCoverLogoDevice as the 3-segment Cover Logo.
                }
                if (!OemUsbLightingProtocol.IsKnownProduct(family, attributes.ProductId)) continue;
                if (!HidD_GetPreparsedData(handle, out var preparsed)) continue;
                HidCaps caps;
                try
                {
                    if (HidP_GetCaps(preparsed, out caps) != 0x00110000) continue;
                }
                finally { HidD_FreePreparsedData(preparsed); }
                if (caps.UsagePage != expectedPage ||
                    caps.OutputReportByteLength != 65 ||
                    caps.FeatureReportByteLength != 9)
                    continue;
                // PH16-73 Sunrex WAVE→ROWWAVE is qualified to FF02:0001 only. Do not require
                // Usage 0x0001 for Acer/Darfon/other Sunrex products without matching descriptors.
                if (family == OemUsbKeyboardFamily.Sunrex &&
                    attributes.ProductId == OemUsbLightingProtocol.Ph1673SunrexProductId &&
                    caps.Usage != 0x0001)
                    continue;
                devices.Add(new OemUsbLightingDevice(path, handle, family, attributes.ProductId));
                handle = null; // Ownership transferred.
            }
            catch (Exception ex) when (ex is System.IO.IOException or UnauthorizedAccessException or ExternalException)
            { /* A removed/busy interface is not an available keyboard. */ }
            finally { handle?.Dispose(); }
        }
        return devices.AsReadOnly();
    }

    internal static bool HasHidKeyboardCollectionForDevice(IEnumerable<string> hidPaths, string vidPidFragment)
    {
        foreach (string path in hidPaths)
        {
            if (!path.Contains(vidPidFragment, StringComparison.OrdinalIgnoreCase))
                continue;
            try
            {
                using var handle = CreateFile(path, 0, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
                if (handle.IsInvalid || !HidD_GetPreparsedData(handle, out var preparsed))
                    continue;
                try
                {
                    if (HidP_GetCaps(preparsed, out var caps) == 0x00110000
                        && caps.UsagePage == 0x0001
                        && caps.Usage == 0x0006)
                    {
                        return true;
                    }
                }
                finally { HidD_FreePreparsedData(preparsed); }
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or ExternalException)
            {
            }
        }
        return false;
    }

    public bool TryReadBrightness(out int brightness)
    {
        brightness = 0;
        if (Family != OemUsbKeyboardFamily.Acer) return false;
        lock (_gate)
        {
            if (_disposed) return false;
            try
            {
                if (!TryAcquireAcerMutex(out var acerMutex)) return false;
                using var _ = acerMutex;
                byte[] query = [0x00, 0x88, 0, 0, 0, 0, 0, 0, 0x77];
                if (!HidD_SetFeature(_handle, query, query.Length)) return false;
                byte[] response = new byte[9];
                if (!HidD_GetFeature(_handle, response, response.Length)) return false;
                if (response[1] != 0x88) return false;
                int sum = 0;
                for (int i = 1; i <= 7; i++) sum += response[i];
                if ((byte)((0xFF - sum) & 0xFF) != response[8]) return false;
                brightness = Math.Clamp(response[5] * 2, 0, 100);
                return true;
            }
            catch { return false; }
        }
    }

    public bool ApplyColors(IReadOnlyList<Color> colors, byte brightness)
    {
        ArgumentNullException.ThrowIfNull(colors);
        lock (_gate)
        {
            if (_disposed) { LastError = "Device is closed."; return false; }
            int frameLength = OemUsbLightingProtocol.FillStaticFrame(Family, ProductId, colors, _frameBuffer);
            return WriteFrameLocked(frameLength, brightness);
        }
    }

    internal bool ApplyPackedRgbColors(ReadOnlySpan<uint> packedRgbColors, byte brightness)
    {
        lock (_gate)
        {
            if (_disposed) { LastError = "Device is closed."; return false; }
            int frameLength = OemUsbLightingProtocol.FillStaticFrame(Family, ProductId, packedRgbColors, _frameBuffer);
            return WriteFrameLocked(frameLength, brightness);
        }
    }

    private bool WriteFrameLocked(int frameLength, byte brightness)
    {
        // Shared OEM Direct mode stores brightness at offset 0x44 and copies it into the commit report.
        var level = OemUsbLightingProtocol.MapBrightnessPercent(brightness);
        if (!TryAcquireAcerMutex(out var acerMutex)) return false;
        using var _ = acerMutex;
        if (!_initialized)
        {
            if (!WriteOutput(OemUsbLightingProtocol.InitializationReportSpan)) return false;
            Thread.Sleep(2);
            _initialized = true;
        }
        OemUsbLightingProtocol.WriteBeginFeatureReport(_featureReportBuffer);
        if (!WriteFeature(_featureReportBuffer)) return false;
        for (int offset = 0; offset < frameLength; offset += 64)
        {
            int count = Math.Min(64, frameLength - offset);
            Array.Clear(_outputReportBuffer, 0, _outputReportBuffer.Length);
            Buffer.BlockCopy(_frameBuffer, offset, _outputReportBuffer, 1, count);
            if (!WriteOutputPrepared(_outputReportBuffer)) return false;
        }
        OemUsbLightingProtocol.WriteCommitFeatureReport((byte)level, _featureReportBuffer);
        if (!WriteFeature(_featureReportBuffer)) return false;
        LastError = null;
        return true;
    }

    private bool TryAcquireAcerMutex(out IDisposable? releaser)
    {
        releaser = null;
        if (Family != OemUsbKeyboardFamily.Acer) return true;
        try
        {
            if (_acerMutex is null && !_acerMutexInaccessible)
            {
                long now = Environment.TickCount64;
                if (now >= _nextAcerMutexLookupTicks)
                {
                    _nextAcerMutexLookupTicks = now + 2000;
                    if (!Mutex.TryOpenExisting($"Global\\ECHIDFeatureVID_{AcerVendorId:X4}&PID_{ProductId:X4}", out _acerMutex))
                        _acerMutex = null;
                }
            }
            if (_acerMutex is null) return true;
            try
            {
                if (_acerMutex.WaitOne(500))
                {
                    releaser = _acerMutexReleaser ??= new AcerMutexReleaser(_acerMutex);
                    return true;
                }
                LastError = "Acer USB lighting mutex busy.";
                return false;
            }
            catch (AbandonedMutexException)
            {
                releaser = _acerMutexReleaser ??= new AcerMutexReleaser(_acerMutex);
                return true;
            }
            catch (ObjectDisposedException)
            {
                _acerMutex = null;
                _acerMutexReleaser = null;
                return true;
            }
        }
        catch (UnauthorizedAccessException)
        {
            _acerMutexInaccessible = true;
            _acerMutex?.Dispose();
            _acerMutex = null;
            _acerMutexReleaser = null;
            return true;
        }
        catch (WaitHandleCannotBeOpenedException)
        {
            _acerMutex?.Dispose();
            _acerMutex = null;
            _acerMutexReleaser = null;
            return true;
        }
    }

    private sealed class AcerMutexReleaser(Mutex mutex) : IDisposable
    {
        public void Dispose()
        {
            try { mutex.ReleaseMutex(); }
            catch (Exception ex) when (ex is ApplicationException or ObjectDisposedException) { }
        }
    }

    private bool WriteOutput(ReadOnlySpan<byte> report)
    {
        Array.Clear(_outputReportBuffer, 0, _outputReportBuffer.Length); // hidapi pads short writes to OutputReportByteLength.
        report.CopyTo(_outputReportBuffer);
        return WriteOutputPrepared(_outputReportBuffer);
    }

    private bool WriteOutputPrepared(byte[] padded)
    {
        if (WriteFile(_handle, padded, padded.Length, out var written, IntPtr.Zero) && written == padded.Length) return true;
        LastError = $"USB output report failed (Win32 {Marshal.GetLastWin32Error()}).";
        return false;
    }
    private bool WriteFeature(byte[] report)
    {
        if (HidD_SetFeature(_handle, report, report.Length)) return true;
        LastError = $"USB feature report failed (Win32 {Marshal.GetLastWin32Error()}).";
        return false;
    }
    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed) return;
            _disposed = true;
            _acerMutex?.Dispose();
            _acerMutex = null;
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
    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool WriteFile(SafeFileHandle handle, byte[] buffer, int length, out int written, IntPtr overlapped);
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
    [DllImport("hid.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool HidD_GetFeature(SafeFileHandle handle, [Out] byte[] report, int length);
}
