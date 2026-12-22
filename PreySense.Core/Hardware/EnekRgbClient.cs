using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using Microsoft.Win32.SafeHandles;
using PreySense.Core.Hardware;

namespace PreySense
{
    /// <summary>
    /// Direct Win32 HID client for the ENEK5130 RGB Keyboard controller (HID\ENEK5130).
    /// Used in modern Acer Predator and Nitro laptops (e.g. Helios Neo 16S, PHN16-72, PHN16S-71, Macan_ARX)
    /// to provide 100% standalone, zero-dependency, kernel-level 4-zone RGB and hardware animation control
    /// without relying on AcerServiceSvc or AcerLightingService.
    /// </summary>
    [SupportedOSPlatform("windows")]
    public sealed class EnekRgbClient : IDisposable
    {
        private const byte ReportId = 0xA4;
        private const byte AttributeReportId = 0xA1;
        private const ushort ExpectedUsagePage = 0xFF5A;
        private const byte TargetKeyboard = 0x21;
        private const byte TargetCoverLogo = 0x83;
        private const int ExpectedReportLength = 11;

        internal sealed record EnekCollectionCandidate(
            string Path,
            ushort UsagePage,
            int FeatureReportByteLength,
            bool HasReportA4,
            IReadOnlySet<byte>? AdvertisedTargets);

        internal sealed record EnekTargetSelection(
            EnekCollectionCandidate? Keyboard,
            EnekCollectionCandidate? CoverLogo)
        {
            public bool HasAny => Keyboard is not null || CoverLogo is not null;
        }

        // ENEK5130 hardware effect IDs (confirmed reverse-engineered)
        private const byte EffectStatic = 0x02;
        private const byte EffectBreathing = 0x04;
        private const byte EffectNeon = 0x05;
        private const byte EffectWave = 0x07;
        private const byte EffectShifting = 0x08;
        private const byte EffectZoom = 0x09;
        private const byte EffectMeteor = 0x0A;
        private const byte EffectTwinkling = 0x0B;

        private static readonly byte[] ZoneMasks = { 0x01, 0x02, 0x04, 0x08 };

        private readonly object _lock = PreySense.Rgb.AcerLightingTransportGate.Sync;
        private readonly byte[] _featureBuffer = new byte[ExpectedReportLength];
        private readonly Func<byte, byte, byte, byte, byte, bool> _sendStaticZone;
        private SafeFileHandle? _keyboardHandle;
        private SafeFileHandle? _logoHandle;
        private bool _handlesShared;
        private IReadOnlySet<byte>? _keyboardTargets;
        private IReadOnlySet<byte>? _logoTargets;
        private volatile bool _isDisposed;
        private long _nextEnumerateTicks;
        private volatile bool _forceEnumerate;
        private bool _loggedMissing;
        private static readonly long EnumerateBackoffTicks = Stopwatch.Frequency; // 1s

        public bool IsAvailable
        {
            get
            {
                lock (_lock)
                {
                    if (_isDisposed) return false;
                    return EnsureDeviceOpen();
                }
            }
        }

        public bool IsKeyboardAvailable
        {
            get
            {
                lock (_lock)
                {
                    if (_isDisposed) return false;
                    return EnsureDeviceOpen(requireKeyboard: true) && HasValidHandle(_keyboardHandle);
                }
            }
        }

        public bool IsLogoAvailable
        {
            get
            {
                lock (_lock)
                {
                    if (_isDisposed) return false;
                    return EnsureDeviceOpen(requireLogo: true) && HasValidHandle(_logoHandle);
                }
            }
        }

        public EnekRgbClient()
        {
            _sendStaticZone = SendStaticZone;
            HidArrivalHub.Arrived += OnHidArrived;
        }

        private void OnHidArrived()
        {
            if (_isDisposed) return;
            _forceEnumerate = true;
            System.Threading.Interlocked.Exchange(ref _nextEnumerateTicks, 0);
        }

        #region Device Connection Management

        private static bool HasValidHandle(SafeFileHandle? handle) =>
            handle is not null && !handle.IsInvalid && !handle.IsClosed;

        private static SafeFileHandle? OpenHidPath(string path, out int lastError)
        {
            var handle = CreateFile(
                path,
                0xC0000000, // GENERIC_READ | GENERIC_WRITE
                3,          // FILE_SHARE_READ | FILE_SHARE_WRITE
                IntPtr.Zero,
                3,          // OPEN_EXISTING
                0,
                IntPtr.Zero);

            if (handle.IsInvalid)
            {
                handle.Dispose();
                handle = CreateFile(path, 0x40000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero); // GENERIC_WRITE
            }

            if (!handle.IsInvalid)
            {
                lastError = 0;
                return handle;
            }

            lastError = Marshal.GetLastWin32Error();
            handle.Dispose();
            return null;
        }

        private bool EnsureDeviceOpen(bool requireKeyboard = false, bool requireLogo = false)
        {
            if (_isDisposed) return false;
            bool needKb = !HasValidHandle(_keyboardHandle) && (requireKeyboard || (!requireLogo && !HasValidHandle(_logoHandle)));
            bool needLogo = !HasValidHandle(_logoHandle) && (requireLogo || (!requireKeyboard && !HasValidHandle(_keyboardHandle)));
            if (!needKb && !needLogo)
                return true;

            long now = Stopwatch.GetTimestamp();
            if (!_forceEnumerate && now < _nextEnumerateTicks)
                return HasValidHandle(_keyboardHandle) || HasValidHandle(_logoHandle);
            _forceEnumerate = false;

            try
            {
                EnekTargetSelection selection = FindCompatibleEnekDevices();
                if (!selection.HasAny)
                {
                    _nextEnumerateTicks = now + EnumerateBackoffTicks;
                    if (!_loggedMissing && !HasValidHandle(_keyboardHandle) && !HasValidHandle(_logoHandle))
                    {
                        _loggedMissing = true;
                        AppLogger.Log("EnekRgbClient: no compatible ENEK5130 FF5A/0xA4 keyboard/logo HID collection detected.");
                    }
                    return HasValidHandle(_keyboardHandle) || HasValidHandle(_logoHandle);
                }

                SafeFileHandle? kbHandle = null;
                SafeFileHandle? logoHandle = null;
                bool shared = false;
                int lastError = 0;

                if (!HasValidHandle(_keyboardHandle) && !HasValidHandle(_logoHandle) &&
                    selection.Keyboard is not null &&
                    selection.CoverLogo is not null &&
                    string.Equals(selection.Keyboard.Path, selection.CoverLogo.Path, StringComparison.OrdinalIgnoreCase))
                {
                    kbHandle = OpenHidPath(selection.Keyboard.Path, out lastError);
                    logoHandle = kbHandle;
                    shared = kbHandle is not null;
                }
                else
                {
                    if (!HasValidHandle(_keyboardHandle) && selection.Keyboard is not null)
                        kbHandle = OpenHidPath(selection.Keyboard.Path, out lastError);
                    if (!HasValidHandle(_logoHandle) && selection.CoverLogo is not null)
                        logoHandle = OpenHidPath(selection.CoverLogo.Path, out lastError);
                }

                if (HasValidHandle(kbHandle) || HasValidHandle(logoHandle))
                {
                    if (HasValidHandle(kbHandle))
                    {
                        _keyboardHandle = kbHandle;
                        _keyboardTargets = selection.Keyboard?.AdvertisedTargets;
                    }
                    if (HasValidHandle(logoHandle))
                    {
                        _logoHandle = logoHandle;
                        _logoTargets = selection.CoverLogo?.AdvertisedTargets;
                    }
                    _handlesShared = shared || ReferenceEquals(_keyboardHandle, _logoHandle);
                    _loggedMissing = false;
                    _nextEnumerateTicks = 0;
                    AppLogger.Log($"EnekRgbClient: connected to ENEK5130 HID lighting collection(s) (UsagePage=0x{ExpectedUsagePage:X4}, FeatLen={ExpectedReportLength}, Keyboard={HasValidHandle(_keyboardHandle)}, Logo={HasValidHandle(_logoHandle)}, Shared={_handlesShared}).");
                    return true;
                }

                _nextEnumerateTicks = now + EnumerateBackoffTicks;
                if (HasValidHandle(_keyboardHandle) || HasValidHandle(_logoHandle))
                    return true;
                AppLogger.Log($"EnekRgbClient: failed to open ENEK5130 handle (Win32 error {lastError}).");
            }
            catch (Exception ex)
            {
                _nextEnumerateTicks = now + EnumerateBackoffTicks;
                if (HasValidHandle(_keyboardHandle) || HasValidHandle(_logoHandle))
                    return true;
                AppLogger.Log($"EnekRgbClient.EnsureDeviceOpen error: {ex.Message}");
            }

            return false;
        }

        private void CloseHandle()
        {
            try
            {
                _keyboardHandle?.Dispose();
            }
            catch { }
            if (!_handlesShared)
            {
                try
                {
                    _logoHandle?.Dispose();
                }
                catch { }
            }
            _keyboardHandle = null;
            _logoHandle = null;
            _handlesShared = false;
            _keyboardTargets = null;
            _logoTargets = null;
            _forceEnumerate = true;
            _nextEnumerateTicks = 0;
        }

        /// <summary>Closes cached HID handles under the transport gate so the next write reopens fresh handles (e.g., after sleep/resume).</summary>
        public void ForceReconnect()
        {
            lock (_lock)
            {
                if (_isDisposed) return;
                CloseHandle();
            }
        }

        #endregion

        #region Public RGB Operations

        /// <summary>
        /// Sets the 4 individual keyboard zone colors (0x00BBGGRR packed colors, zero-allocation hot path).
        /// </summary>
        internal bool SetPackedZoneColors(ReadOnlySpan<uint> packedColors, byte brightness = 100)
        {
            if (packedColors.Length < 4) return false;

            lock (_lock)
            {
                if (!EnsureDeviceOpen(requireKeyboard: true) || !HasValidHandle(_keyboardHandle)) return false;

                byte b = Math.Clamp(brightness, (byte)0, (byte)100);
                if (b == 0)
                    return TurnOffBacklight();

                uint first = packedColors[0] & 0x00FFFFFFu;
                bool uniform = true;
                for (int i = 1; i < 4; i++)
                    uniform &= (packedColors[i] & 0x00FFFFFFu) == first;
                if (uniform)
                    return SendStaticZone(b, (byte)first, (byte)(first >> 8), (byte)(first >> 16), 0x0F);

                for (int i = 0; i < 4; i++)
                {
                    uint c = packedColors[i];
                    if (!SendStaticZone(b, (byte)c, (byte)(c >> 8), (byte)(c >> 16), ZoneMasks[i]))
                        return false;
                }
                return true;
            }
        }

        /// <summary>
        /// Sets the 4 individual keyboard zone colors (100% standalone via direct HID feature report).
        /// </summary>
        public bool SetZoneColors(Color[] zoneColors, byte brightness = 100)
        {
            if (zoneColors == null || zoneColors.Length < 4) return false;

            lock (_lock)
            {
                if (!EnsureDeviceOpen(requireKeyboard: true) || !HasValidHandle(_keyboardHandle)) return false;

                byte b = Math.Clamp(brightness, (byte)0, (byte)100);

                // If brightness is 0, turn off all zones immediately
                if (b == 0)
                {
                    return TurnOffBacklight();
                }

                return WriteStaticZones(zoneColors, b, _sendStaticZone);
            }
        }

        private bool SendStaticZone(byte brightness, byte r, byte g, byte b, byte mask)
        {
            // Callers already ran EnsureDeviceOpen; skip mid-frame SetupDi re-enumeration if a prior zone closed the handle.
            if (!HasValidHandle(_keyboardHandle))
                return false;
            return SendFeatureReport(EffectStatic, brightness, 0, 0, r, g, b, mask);
        }

        internal static bool WriteStaticZones(ReadOnlySpan<Color> colors, byte brightness,
            Func<byte, byte, byte, byte, byte, bool> send)
        {
            if (colors.Length < 4) return false;
            Color first = colors[0];
            bool uniform = true;
            for (int i = 1; i < 4; i++)
                uniform &= colors[i].R == first.R && colors[i].G == first.G && colors[i].B == first.B;
            // 0x0F is the documented all-zones mask; preserve individual masks for mixed colors.
            if (uniform) return send(brightness, first.R, first.G, first.B, 0x0F);
            bool succeeded = true;
            for (int i = 0; i < 4; i++)
                if (!send(brightness, colors[i].R, colors[i].G, colors[i].B, ZoneMasks[i])) succeeded = false;
            return succeeded;
        }

        /// <summary>
        /// Sets a native hardware-animated lighting effect on the keyboard (Breathing, Neon, Wave, Shifting, Zoom, Meteor, Twinkling).
        /// </summary>
        public bool SetDynamicEffect(int mode, Color color, byte brightness, byte speed, byte direction)
        {
            lock (_lock)
            {
                if (!EnsureDeviceOpen(requireKeyboard: true) || !HasValidHandle(_keyboardHandle)) return false;

                byte b = Math.Clamp(brightness, (byte)0, (byte)100);
                if (b == 0 || mode == 0)
                {
                    if (mode == 0 && b > 0)
                        return SendStaticZone(b, color.R, color.G, color.B, 0x0F);
                    return TurnOffBacklight();
                }

                // Map PreySense mode index (0..7) to ENEK5130 hardware effect opcode
                byte effectOpcode = mode switch
                {
                    1 => EffectBreathing, // 0x04
                    2 => EffectNeon,      // 0x05
                    3 => EffectWave,      // 0x07
                    4 => EffectShifting,  // 0x08, recovered OEM Shifting opcode
                    5 => EffectZoom,      // 0x09
                    6 => EffectMeteor,    // 0x0A (Snake/Meteor)
                    7 => EffectTwinkling, // 0x0B
                    _ => EffectWave
                };

                byte hidSpeed = (byte)Math.Clamp((int)speed, 1, 10);
                // KYD directions are native values 1..6; do not collapse all choices to 1.
                byte hidDir = direction <= 6 ? direction : throw new ArgumentOutOfRangeException(nameof(direction));

                return SendFeatureReport(effectOpcode, b, hidSpeed, hidDir, color.R, color.G, color.B, 0x0F);
            }
        }

        /// <summary>
        /// Instantly disables keyboard backlight by sending zero brightness.
        /// </summary>
        public bool TurnOffBacklight()
        {
            lock (_lock)
            {
                if (!EnsureDeviceOpen(requireKeyboard: true) || !HasValidHandle(_keyboardHandle)) return false;
                return SendFeatureReport(TargetKeyboard, EffectStatic, 0, 0, 0, 0, 0, 0, 0x0F);
            }
        }

        /// <summary>
        /// Lid cover logo on ENEK5130 target 0x83. Keyboard is 0x21 on the same
        /// HID device (or a separate compatible FF5A/0xA4 collection); 1025174B report 0xA0
        /// is the shared EC channel and must not be used for logo writes.
        /// </summary>
        public bool SetLogoLighting(int mode, Color color, byte brightness, byte speed)
        {
            lock (_lock)
            {
                if (!EnsureDeviceOpen(requireLogo: true) || !HasValidHandle(_logoHandle)) return false;

                byte b = Math.Clamp(brightness, (byte)0, (byte)100);
                if (b == 0 || mode == 0)
                {
                    return SendFeatureReport(TargetCoverLogo, 0x01, 0, 0, 0, 0, 0, 0, 0x01);
                }

                byte effect = mode switch
                {
                    2 => EffectBreathing,
                    3 => EffectNeon,
                    _ => EffectStatic
                };
                byte hidSpeed = (byte)Math.Clamp((int)speed, 1, 5);
                return SendFeatureReport(TargetCoverLogo, effect, b, hidSpeed, 0, color.R, color.G, color.B, 0x01);
            }
        }

        private bool SendFeatureReport(byte effect, byte brightness, byte speed, byte direction, byte r, byte g, byte b, byte zoneMask)
            => SendFeatureReport(TargetKeyboard, effect, brightness, speed, direction, r, g, b, zoneMask);

        private bool SendFeatureReport(byte target, byte effect, byte brightness, byte speed, byte direction, byte r, byte g, byte b, byte zoneMask)
        {
            if (!EnsureDeviceOpen(requireKeyboard: target != TargetCoverLogo, requireLogo: target == TargetCoverLogo))
                return false;

            SafeFileHandle? handle = target == TargetCoverLogo ? _logoHandle : _keyboardHandle;
            IReadOnlySet<byte>? targets = target == TargetCoverLogo ? _logoTargets : _keyboardTargets;
            if (!HasValidHandle(handle) || !IsTargetSupported(targets, target))
                return false;

            byte[] packet = _featureBuffer;
            packet[0] = ReportId;
            packet[1] = target;
            packet[2] = effect;
            packet[3] = brightness;
            packet[4] = speed;
            packet[5] = direction;
            packet[6] = r;
            packet[7] = g;
            packet[8] = b;
            packet[9] = zoneMask;
            packet[10] = 0x00;

            try
            {
                bool success = HidD_SetFeature(handle!, packet, packet.Length);
                if (!success)
                {
                    int err = Marshal.GetLastWin32Error();
                    CloseHandle();
                    AppLogger.Error($"EnekRgbClient: HidD_SetFeature failed with Win32 error {err}.");
                }
                return success;
            }
            catch (Exception ex)
            {
                AppLogger.Log($"EnekRgbClient.SendFeatureReport error: {ex.Message}");
                CloseHandle();
                return false;
            }
        }

        #endregion

        #region Win32 Device Enumeration & P/Invoke

        public static List<string> EnumerateAllHidPaths()
        {
            var result = new List<string>();
            try
            {
                HidD_GetHidGuid(out Guid hidGuid);
                IntPtr hDevInfo = SetupDiGetClassDevs(ref hidGuid, IntPtr.Zero, IntPtr.Zero, 0x12);
                if (hDevInfo == (IntPtr)(-1)) return result;

                try
                {
                    var did = new SP_DEVICE_INTERFACE_DATA { cbSize = (uint)Marshal.SizeOf<SP_DEVICE_INTERFACE_DATA>() };
                    uint index = 0;
                    while (SetupDiEnumDeviceInterfaces(hDevInfo, IntPtr.Zero, ref hidGuid, index++, ref did))
                    {
                        SetupDiGetDeviceInterfaceDetail(hDevInfo, ref did, IntPtr.Zero, 0, out uint reqSize, IntPtr.Zero);
                        if (reqSize <= 4) continue;

                        IntPtr pDetail = Marshal.AllocHGlobal((int)reqSize);
                        try
                        {
                            Marshal.WriteInt32(pDetail, IntPtr.Size == 8 ? 8 : 6);
                            if (SetupDiGetDeviceInterfaceDetail(hDevInfo, ref did, pDetail, reqSize, out _, IntPtr.Zero))
                            {
                                IntPtr pPath = (IntPtr)((long)pDetail + 4);
                                string? path = Marshal.PtrToStringAuto(pPath);
                                if (!string.IsNullOrEmpty(path))
                                {
                                    result.Add(path);
                                }
                            }
                        }
                        finally
                        {
                            Marshal.FreeHGlobal(pDetail);
                        }
                    }
                }
                finally
                {
                    SetupDiDestroyDeviceInfoList(hDevInfo);
                }
            }
            catch (Exception ex)
            {
                AppLogger.Log($"EnekRgbClient.EnumerateAllHidPaths error: {ex.Message}");
            }
            return result;
        }

        internal static bool IsTargetSupported(IReadOnlySet<byte>? advertisedTargets, byte target)
        {
            if (advertisedTargets is null || advertisedTargets.Count == 0)
                return true;
            return advertisedTargets.Contains(target);
        }

        internal static EnekCollectionCandidate? SelectCompatibleCollection(IEnumerable<EnekCollectionCandidate> candidates)
        {
            var selected = SelectTargetCollections(candidates);
            return selected.Keyboard ?? selected.CoverLogo;
        }

        internal static EnekTargetSelection SelectTargetCollections(IEnumerable<EnekCollectionCandidate> candidates)
        {
            EnekCollectionCandidate? keyboard = null;
            EnekCollectionCandidate? logo = null;
            EnekCollectionCandidate? fallbackKeyboard = null;
            EnekCollectionCandidate? fallbackLogo = null;

            foreach (var candidate in candidates)
            {
                if (candidate.UsagePage != ExpectedUsagePage)
                    continue;
                if (candidate.FeatureReportByteLength != ExpectedReportLength)
                    continue;
                if (!candidate.HasReportA4)
                    continue;

                bool unadvertised = candidate.AdvertisedTargets is null || candidate.AdvertisedTargets.Count == 0;
                if (unadvertised)
                {
                    fallbackKeyboard ??= candidate;
                    fallbackLogo ??= candidate;
                    continue;
                }

                if (keyboard is null && candidate.AdvertisedTargets!.Contains(TargetKeyboard))
                    keyboard = candidate;
                if (logo is null && candidate.AdvertisedTargets!.Contains(TargetCoverLogo))
                    logo = candidate;

                if (keyboard is not null && logo is not null)
                    break;
            }

            return new EnekTargetSelection(keyboard ?? fallbackKeyboard, logo ?? fallbackLogo);
        }

        internal static void DetectFeatureReports(
            ReadOnlySpan<byte> valueCaps,
            int valueCapsCount,
            ReadOnlySpan<byte> buttonCaps,
            int buttonCapsCount,
            out bool hasA1,
            out bool hasA4)
        {
            hasA1 = false;
            hasA4 = false;
            ScanFeatureCapEntries(valueCaps, valueCapsCount, ref hasA1, ref hasA4);
            ScanFeatureCapEntries(buttonCaps, buttonCapsCount, ref hasA1, ref hasA4);
        }

        private static void ScanFeatureCapEntries(ReadOnlySpan<byte> capBytes, int count, ref bool hasA1, ref bool hasA4)
        {
            const int capSize = 72;
            int maxEntries = Math.Min(count, capBytes.Length / capSize);
            for (int i = 0; i < maxEntries; i++)
            {
                int offset = i * capSize;
                if (BitConverter.ToUInt16(capBytes.Slice(offset, 2)) != ExpectedUsagePage)
                    continue;
                byte reportId = capBytes[offset + 2];
                if (reportId == AttributeReportId) hasA1 = true;
                else if (reportId == ReportId) hasA4 = true;
            }
        }

        private static EnekTargetSelection FindCompatibleEnekDevices()
        {
            var candidates = new List<EnekCollectionCandidate>();
            foreach (string path in EnumerateAllHidPaths())
            {
                if (!path.Contains("ENEK5130", StringComparison.OrdinalIgnoreCase))
                    continue;

                try
                {
                    using var handle = CreateFile(path, 0, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
                    if (handle.IsInvalid || !HidD_GetPreparsedData(handle, out IntPtr pp))
                        continue;

                    try
                    {
                        var caps = new byte[64];
                        if (HidP_GetCaps(pp, caps) < 0)
                            continue;

                        ushort usagePage = BitConverter.ToUInt16(caps, 2);
                        int featureLength = BitConverter.ToUInt16(caps, 8);
                        ushort buttonCapsCount = BitConverter.ToUInt16(caps, 58);
                        ushort valueCapsCount = BitConverter.ToUInt16(caps, 60);

                        byte[] valueCaps = Array.Empty<byte>();
                        int readValueCaps = 0;
                        if (valueCapsCount is > 0 and <= 256)
                        {
                            ushort count = valueCapsCount;
                            valueCaps = new byte[count * 72];
                            if (HidP_GetValueCaps(2, valueCaps, ref count, pp) >= 0)
                                readValueCaps = count;
                        }

                        byte[] buttonCaps = Array.Empty<byte>();
                        int readButtonCaps = 0;
                        if (buttonCapsCount is > 0 and <= 256)
                        {
                            ushort count = buttonCapsCount;
                            buttonCaps = new byte[count * 72];
                            if (HidP_GetButtonCaps(2, buttonCaps, ref count, pp) >= 0)
                                readButtonCaps = count;
                        }

                        DetectFeatureReports(valueCaps, readValueCaps, buttonCaps, readButtonCaps, out bool hasA1, out bool hasA4);

                        IReadOnlySet<byte>? advertisedTargets = null;
                        if (usagePage == ExpectedUsagePage && featureLength >= 2 && featureLength <= 4096 && hasA1)
                        {
                            var attrReport = new byte[featureLength];
                            attrReport[0] = AttributeReportId;
                            if (HidD_GetFeature(handle, attrReport, attrReport.Length))
                            {
                                advertisedTargets = PreySense.Rgb.AcerHidLightingCapabilities.ParseAttributeReport(attrReport);
                            }
                        }

                        candidates.Add(new EnekCollectionCandidate(path, usagePage, featureLength, hasA4, advertisedTargets));
                    }
                    finally
                    {
                        HidD_FreePreparsedData(pp);
                    }
                }
                catch
                {
                    // Skip unreadable collections.
                }
            }

            return SelectTargetCollections(candidates);
        }

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Auto)]
        private static extern SafeFileHandle CreateFile(
            string lpFileName, uint dwDesiredAccess, uint dwShareMode,
            IntPtr lpSecurityAttributes, uint dwCreationDisposition, uint dwFlagsAndAttributes, IntPtr hTemplateFile);

        [DllImport("hid.dll", SetLastError = true)]
        private static extern bool HidD_SetFeature(SafeFileHandle HidDeviceObject, byte[] lpReportBuffer, int ReportBufferLength);

        [DllImport("hid.dll", SetLastError = true)]
        private static extern bool HidD_GetFeature(SafeFileHandle HidDeviceObject, [In, Out] byte[] lpReportBuffer, int ReportBufferLength);

        [DllImport("hid.dll", SetLastError = true)]
        private static extern bool HidD_GetPreparsedData(SafeFileHandle HidDeviceObject, out IntPtr PreparsedData);

        [DllImport("hid.dll", SetLastError = true)]
        private static extern bool HidD_FreePreparsedData(IntPtr PreparsedData);

        [DllImport("hid.dll", SetLastError = true)]
        private static extern int HidP_GetCaps(IntPtr PreparsedData, [Out] byte[] Capabilities);

        [DllImport("hid.dll", SetLastError = true)]
        private static extern int HidP_GetValueCaps(int ReportType, [Out] byte[] ValueCaps, ref ushort ValueCapsLength, IntPtr PreparsedData);

        [DllImport("hid.dll", SetLastError = true)]
        private static extern int HidP_GetButtonCaps(int ReportType, [Out] byte[] ButtonCaps, ref ushort ButtonCapsLength, IntPtr PreparsedData);

        [DllImport("hid.dll", SetLastError = true)]
        private static extern void HidD_GetHidGuid(out Guid HidGuid);

        [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Auto)]
        private static extern IntPtr SetupDiGetClassDevs(ref Guid ClassGuid, IntPtr Enumerator, IntPtr hwndParent, uint Flags);

        [DllImport("setupapi.dll", SetLastError = true)]
        private static extern bool SetupDiEnumDeviceInterfaces(IntPtr DeviceInfoSet, IntPtr DeviceInfoData, ref Guid InterfaceClassGuid, uint MemberIndex, ref SP_DEVICE_INTERFACE_DATA DeviceInterfaceData);

        [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Auto)]
        private static extern bool SetupDiGetDeviceInterfaceDetail(IntPtr DeviceInfoSet, ref SP_DEVICE_INTERFACE_DATA DeviceInterfaceData, IntPtr DeviceInterfaceDetailData, uint DeviceInterfaceDetailDataSize, out uint RequiredSize, IntPtr DeviceInfoData);

        [DllImport("setupapi.dll", SetLastError = true)]
        private static extern bool SetupDiDestroyDeviceInfoList(IntPtr DeviceInfoSet);

        [StructLayout(LayoutKind.Sequential)]
        private struct SP_DEVICE_INTERFACE_DATA
        {
            public uint cbSize;
            public Guid InterfaceClassGuid;
            public uint Flags;
            public IntPtr Reserved;
        }

        #endregion

        public void Dispose()
        {
            HidArrivalHub.Arrived -= OnHidArrived;
            lock (_lock)
            {
                if (_isDisposed) return;
                _isDisposed = true;
                CloseHandle();
            }
        }
    }
}
