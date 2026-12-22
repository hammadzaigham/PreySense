using System;
using System.IO;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using Microsoft.Win32.SafeHandles;

namespace PreySense
{
    /// <summary>
    /// Watches Acer EC and Chicony/NitroSense special-key raw HID collections
    /// (event-driven overlapped I/O + WM_DEVICECHANGE arrival notifications).
    /// <para>
    /// NitroSense HID report pattern (UsagePage 0x0088, Usage 0x0001, bytes 1-2 = 81 FF)
    /// incorporates MIT-licensed research from jeremyaliparo/nitrous
    /// (Copyright (c) 2026 Jeremy Aliparo).
    /// </para>
    /// </summary>
    public sealed class HidModeKeyWatcher : IDisposable
    {
        public const string AcerEcHardwareId = "1025174B";
        public const ushort ChiconyVendorId = 0x04F2;
        public const ushort ChiconySpecialKeyUsagePage = 0x0088;
        public const ushort NitroSpecialKeyUsage = 0x0001;
        private static readonly ushort[] ChiconyProductIds = { 0x0117, 0x011A, 0x0119 };
        private const int HidpStatusSuccess = 0x00110000;
        private const uint GenericRead = 0x80000000;
        private const uint GenericWrite = 0x40000000;
        private const uint FileShareReadWrite = 3;
        private const uint OpenExisting = 3;
        private const uint FileFlagOverlapped = 0x40000000;
        private const int UniqueReportCap = 48;

        public enum HotkeyKind
        {
            None = 0,
            Mode = 1,
            BrightnessDown = 2,
            BrightnessUp = 3,
            Dashboard = 4,
            DashboardRelease = 5
        }

        public enum HidReportSource
        {
            ChiconyModeKey = 0,
            AcerEc = 1,
            NitroSpecialKey = 2
        }

        /// <summary>
        /// Coalesces duplicate Dashboard activations when hardware emits both
        /// a WH_KEYBOARD_LL 0x75 scan code and an HID 0x88 (81 FF) report.
        /// </summary>
        public sealed class DashboardActivationDeduplicator
        {
            public const int DefaultWindowMs = 400;
            public const int KeyboardHoldTimeoutMs = 5000;
            private readonly object _gate = new();
            private readonly long _windowMs;
            private long? _keyboardDownMs;
            private long? _unpairedHidMs;
            private long? _keyboardReleaseAwaitingHidMs;
            private bool _hidPaired;
            private bool _hidAlreadyActivated;
            private long? _hidDownMs;
            private bool _hidUsedInCombo;
            private bool _hidHandledByKeyboard;

            public static DashboardActivationDeduplicator Shared { get; } = new(DefaultWindowMs);

            public DashboardActivationDeduplicator(int windowMs = DefaultWindowMs)
            {
                _windowMs = Math.Max(0, windowMs);
            }

            public void KeyboardPressed(long nowMs)
            {
                lock (_gate)
                {
                    _keyboardDownMs = nowMs;
                    _hidAlreadyActivated = WithinWindow(_unpairedHidMs, nowMs);
                    _hidPaired = _hidAlreadyActivated;
                    if (IsActiveHold(_hidDownMs, nowMs))
                    {
                        _hidHandledByKeyboard = true;
                        _hidPaired = true;
                    }
                    _unpairedHidMs = null;
                    _keyboardReleaseAwaitingHidMs = null;
                }
            }

            public bool KeyboardReleased(long nowMs, bool tap)
            {
                lock (_gate)
                {
                    if (_keyboardDownMs is null)
                        return false;
                    _keyboardDownMs = null;
                    _keyboardReleaseAwaitingHidMs = _hidPaired ? null : nowMs;
                    return tap && !_hidAlreadyActivated;
                }
            }

            public void CancelKeyboardPress()
            {
                lock (_gate)
                    _keyboardDownMs = null;
            }

            public bool HidPressed(long nowMs)
            {
                lock (_gate)
                {
                    if (IsActiveHold(_hidDownMs, nowMs))
                        return false;

                    _hidDownMs = nowMs;
                    _hidUsedInCombo = false;
                    if (IsActiveHold(_keyboardDownMs, nowMs))
                    {
                        _hidPaired = true;
                        _hidHandledByKeyboard = true;
                    }
                    else
                    {
                        _hidHandledByKeyboard = false;
                    }
                    return true;
                }
            }

            public bool IsHidPressed(long nowMs)
            {
                lock (_gate)
                {
                    if (IsActiveHold(_hidDownMs, nowMs))
                        return true;
                    _hidDownMs = null;
                    _hidUsedInCombo = false;
                    _hidHandledByKeyboard = false;
                    return false;
                }
            }

            public void MarkHidUsedInCombo(long nowMs)
            {
                lock (_gate)
                {
                    if (IsActiveHold(_hidDownMs, nowMs))
                        _hidUsedInCombo = true;
                }
            }

            public bool HidReleased(long nowMs)
            {
                lock (_gate)
                {
                    if (_hidDownMs is null)
                        return false;

                    bool tap = IsActiveHold(_hidDownMs, nowMs) && !_hidUsedInCombo && !_hidHandledByKeyboard;
                    _hidDownMs = null;
                    _hidUsedInCombo = false;
                    _hidHandledByKeyboard = false;

                    if (!tap)
                        return false;

                    if (IsActiveHold(_keyboardDownMs, nowMs))
                    {
                        _hidPaired = true;
                        return false;
                    }
                    _keyboardDownMs = null;
                    if (WithinWindow(_keyboardReleaseAwaitingHidMs, nowMs))
                    {
                        _keyboardReleaseAwaitingHidMs = null;
                        return false;
                    }
                    _keyboardReleaseAwaitingHidMs = null;
                    _unpairedHidMs = nowMs;
                    return true;
                }
            }

            public void CancelHidPress()
            {
                lock (_gate)
                {
                    _hidDownMs = null;
                    _hidUsedInCombo = false;
                    _hidHandledByKeyboard = false;
                }
            }

            public bool TryActivateHid(long nowMs)
            {
                lock (_gate)
                {
                    if (IsActiveHold(_keyboardDownMs, nowMs))
                    {
                        // The keyboard release can distinguish a tap from a chord.
                        _hidPaired = true;
                        return false;
                    }
                    _keyboardDownMs = null;
                    if (WithinWindow(_keyboardReleaseAwaitingHidMs, nowMs))
                    {
                        _keyboardReleaseAwaitingHidMs = null;
                        return false;
                    }
                    _keyboardReleaseAwaitingHidMs = null;
                    _unpairedHidMs = nowMs;
                    return true;
                }
            }

            private static bool IsActiveHold(long? timestamp, long nowMs) =>
                timestamp is long down && nowMs >= down && nowMs - down <= KeyboardHoldTimeoutMs;

            private bool WithinWindow(long? timestamp, long nowMs) =>
                timestamp is long then && nowMs >= then && nowMs - then < _windowMs;
        }

        public static event Action? DashboardKeyPressed;

        private readonly Action _onModeKeyPressed;
        private readonly Action<int>? _onBrightnessDelta;
        private readonly Action? _onDashboardKeyPressed;
        private readonly DashboardActivationDeduplicator _dashboardDeduplicator;
        private readonly Core.Hardware.HotkeyCoordinator? _hotkeyCoordinator;
        private readonly CancellationTokenSource _cts = new();
        private readonly HashSet<string> _seenReports = new(StringComparer.Ordinal);
        private readonly HashSet<string> _activePaths = new(StringComparer.OrdinalIgnoreCase);
        private readonly object _pathsLock = new();
        private readonly object _debounceLock = new();
        private long _lastModeTimestamp;
        private long _lastBrightnessTimestamp;
        private long _lastDashboardTimestamp;
        private volatile bool _disposed;

        public HidModeKeyWatcher(
            Action onModeKeyPressed,
            Action<int>? onBrightnessDelta = null,
            Action? onDashboardKeyPressed = null)
            : this(onModeKeyPressed, onBrightnessDelta, onDashboardKeyPressed, DashboardActivationDeduplicator.Shared, startWatchers: true, Core.Hardware.HotkeyCoordinator.Shared)
        {
        }

        internal HidModeKeyWatcher(
            Action onModeKeyPressed,
            Action<int>? onBrightnessDelta,
            Action? onDashboardKeyPressed,
            DashboardActivationDeduplicator? dashboardDeduplicator,
            bool startWatchers,
            Core.Hardware.HotkeyCoordinator? hotkeyCoordinator = null)
        {
            _onModeKeyPressed = onModeKeyPressed ?? throw new ArgumentNullException(nameof(onModeKeyPressed));
            _onBrightnessDelta = onBrightnessDelta;
            _onDashboardKeyPressed = onDashboardKeyPressed;
            _dashboardDeduplicator = dashboardDeduplicator ?? DashboardActivationDeduplicator.Shared;
            _hotkeyCoordinator = hotkeyCoordinator;

            if (!startWatchers)
                return;

            Core.Hardware.HidArrivalHub.Arrived += OnHidArrived;
            _ = Task.Run(StartReadersSafely);
        }

        private int _discoveryRunning;
        private int _discoveryPending;

        private void OnHidArrived()
        {
            if (!_disposed)
                ScheduleDiscovery();
        }

        private void ScheduleDiscovery()
        {
            Volatile.Write(ref _discoveryPending, 1);
            if (Interlocked.Exchange(ref _discoveryRunning, 1) != 0)
                return;

            _ = Task.Run(() =>
            {
                try
                {
                    while (Interlocked.Exchange(ref _discoveryPending, 0) != 0 && !_disposed)
                        StartReadersSafely();
                }
                finally
                {
                    Volatile.Write(ref _discoveryRunning, 0);
                    if (Volatile.Read(ref _discoveryPending) != 0 && !_disposed)
                        ScheduleDiscovery();
                }
            });
        }

        private void StartReadersSafely()
        {
            try
            {
                if (_disposed)
                    return;

                int readers = StartNewReaders();
                if (readers == 0)
                    AppLogger.Debug("TurboKey: no 1025174B, Chicony 0x0088, or Nitro 0x0088 HID collections found for special keys.");
            }
            catch (OperationCanceledException) when (_disposed) { }
            catch (ObjectDisposedException) when (_disposed) { }
            catch (Exception ex)
            {
                AppLogger.Debug(() => $"TurboKey: HID discovery failed: {ex.Message}");
            }
        }

        private async Task ReadLoopObservedAsync(string path, HidReportSource source, CancellationToken token)
        {
            try
            {
                await ReadLoopAsync(path, source, token).ConfigureAwait(false);
            }
            catch (OperationCanceledException) when (token.IsCancellationRequested) { }
            catch (ObjectDisposedException) when (_disposed) { }
            catch (Exception ex)
            {
                AppLogger.Debug(() => $"TurboKey: HID reader '{ShortCollection(path)}' failed: {ex.Message}");
            }
        }

        private int StartNewReaders()
        {
            CancellationToken token;
            HashSet<string> activeSnapshot;
            lock (_pathsLock)
            {
                if (_disposed)
                    return 0;
                token = _cts.Token;
                activeSnapshot = new HashSet<string>(_activePaths, StringComparer.OrdinalIgnoreCase);
            }
            int started = 0;
            foreach (var (path, source) in EnumerateWatchedHidDevices(activeSnapshot))
            {
                lock (_pathsLock)
                {
                    if (_disposed || !_activePaths.Add(path))
                        continue;
                }
                started++;
                _ = Task.Run(() => ReadLoopObservedAsync(path, source, token));
            }
            return started;
        }

        private static IEnumerable<(string Path, HidReportSource Source)> EnumerateWatchedHidDevices(HashSet<string>? skipPaths = null)
        {
            var allPaths = EnekRgbClient.EnumerateAllHidPaths();
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (string path in FilterAcerEcHidPaths(allPaths))
            {
                if (!seen.Add(path) || (skipPaths is not null && skipPaths.Contains(path)))
                    continue;
                var source = TryGetHidCaps(path, out var caps) &&
                             IsNitroSpecialKeyCaps(caps.UsagePage, caps.Usage, caps.InputReportByteLength)
                    ? HidReportSource.NitroSpecialKey
                    : HidReportSource.AcerEc;
                yield return (path, source);
            }
            foreach (string path in FilterChiconySpecialKeyHidPaths(allPaths, skipPaths))
            {
                if (seen.Add(path))
                    yield return (path, HidReportSource.ChiconyModeKey);
            }
            foreach (string path in FilterNitroSpecialKeyHidPaths(allPaths, skipPaths))
            {
                if (seen.Add(path))
                    yield return (path, HidReportSource.NitroSpecialKey);
            }
        }

        internal static IEnumerable<string> EnumerateAcerEcHidPaths() =>
            FilterAcerEcHidPaths(EnekRgbClient.EnumerateAllHidPaths());

        private static IEnumerable<string> FilterAcerEcHidPaths(IEnumerable<string> allPaths)
        {
            foreach (string path in allPaths)
            {
                if (path.IndexOf(AcerEcHardwareId, StringComparison.OrdinalIgnoreCase) < 0)
                    continue;
                // Wireless-radio collection is not the Mode key.
                if (path.IndexOf("COL08", StringComparison.OrdinalIgnoreCase) >= 0)
                    continue;
                // Keyboard/mouse class interfaces (…\kbd, …\mou) are exclusive to
                // Windows. CreateFile GENERIC_READ returns ERROR_ACCESS_DENIED (5)
                // even as admin; a reboot does not change that. COL05 on PHN16S is
                // one of those. Mode/Turbo still arrives via APGeEvent and the
                // low-level keyboard hook (scan 0x85).
                if (IsWindowsExclusiveHidPath(path))
                    continue;
                yield return path;
            }
        }

        public static bool IsWindowsExclusiveHidPath(string path)
        {
            if (string.IsNullOrEmpty(path))
                return false;
            return path.EndsWith(@"\kbd", StringComparison.OrdinalIgnoreCase)
                || path.EndsWith(@"\mou", StringComparison.OrdinalIgnoreCase);
        }

        internal static IEnumerable<string> EnumerateChiconySpecialKeyHidPaths() =>
            FilterChiconySpecialKeyHidPaths(EnekRgbClient.EnumerateAllHidPaths(), skipPaths: null);

        private static IEnumerable<string> FilterChiconySpecialKeyHidPaths(IEnumerable<string> allPaths, HashSet<string>? skipPaths)
        {
            foreach (string path in allPaths)
            {
                if (skipPaths is not null && skipPaths.Contains(path))
                    continue;
                if (!IsChiconySpecialKeyPath(path))
                    continue;
                if (TryGetHidCaps(path, out var caps) && IsChiconySpecialKeyCaps(caps.UsagePage, caps.InputReportByteLength))
                    yield return path;
            }
        }

        public static bool IsChiconySpecialKeyPath(string path)
        {
            if (string.IsNullOrEmpty(path) || IsWindowsExclusiveHidPath(path))
                return false;
            if (path.IndexOf($"VID_{ChiconyVendorId:X4}", StringComparison.OrdinalIgnoreCase) < 0)
                return false;
            foreach (ushort pid in ChiconyProductIds)
            {
                if (path.IndexOf($"PID_{pid:X4}", StringComparison.OrdinalIgnoreCase) >= 0)
                    return true;
            }
            return false;
        }

        public static bool IsChiconySpecialKeyCaps(ushort usagePage, ushort inputReportByteLength) =>
            usagePage == ChiconySpecialKeyUsagePage && inputReportByteLength >= 3;

        internal static IEnumerable<string> EnumerateNitroSpecialKeyHidPaths() =>
            FilterNitroSpecialKeyHidPaths(EnekRgbClient.EnumerateAllHidPaths(), skipPaths: null);

        private static IEnumerable<string> FilterNitroSpecialKeyHidPaths(IEnumerable<string> allPaths, HashSet<string>? skipPaths)
        {
            foreach (string path in allPaths)
            {
                if (skipPaths is not null && skipPaths.Contains(path))
                    continue;
                if (!IsNitroSpecialKeyPath(path))
                    continue;
                if (TryGetHidCaps(path, out var caps) && IsNitroSpecialKeyCaps(caps.UsagePage, caps.Usage, caps.InputReportByteLength))
                    yield return path;
            }
        }

        public static bool IsNitroSpecialKeyPath(string path)
        {
            if (string.IsNullOrEmpty(path) || IsWindowsExclusiveHidPath(path) || IsChiconySpecialKeyPath(path))
                return false;
            if (path.IndexOf(AcerEcHardwareId, StringComparison.OrdinalIgnoreCase) >= 0 &&
                path.IndexOf("COL08", StringComparison.OrdinalIgnoreCase) >= 0)
                return false;
            return true;
        }

        public static bool IsNitroSpecialKeyCaps(ushort usagePage, ushort usage, ushort inputReportByteLength) =>
            usagePage == ChiconySpecialKeyUsagePage && usage == NitroSpecialKeyUsage && inputReportByteLength >= 3;

        private static bool TryGetHidCaps(string path, out HidCaps caps)
        {
            caps = default;
            try
            {
                using SafeFileHandle handle = CreateFile(
                    path, 0, FileShareReadWrite, IntPtr.Zero, OpenExisting, 0, IntPtr.Zero);
                if (handle.IsInvalid || !HidD_GetPreparsedData(handle, out IntPtr preparsed))
                    return false;
                try
                {
                    return HidP_GetCaps(preparsed, out caps) == HidpStatusSuccess;
                }
                finally
                {
                    HidD_FreePreparsedData(preparsed);
                }
            }
            catch
            {
                return false;
            }
        }

        public static HotkeyKind ClassifyReport(byte[] buffer, int length) =>
            ClassifyReport(buffer, length, HidReportSource.ChiconyModeKey);

        public static HotkeyKind ClassifyReport(byte[] buffer, int length, HidReportSource source)
        {
            if (buffer == null || length < 2)
                return HotkeyKind.None;
            // Feature/command channel for lighting and EC misc — never a key press.
            if (buffer[0] == 0xA0)
                return HotkeyKind.None;

            byte id = buffer[0];
            byte payload = buffer[1];

            // Fn+F11 / Fn+F12 and keyboard brightness events:
            // Check brightness FIRST so brightness reports are never misinterpreted as Mode.
            bool vendorKey = id == 0x04 && length >= 3 && buffer[2] == 0xFF;
            if (vendorKey && Core.Hardware.HotkeyCodeTable.IsBrightnessDownCode(payload))
                return HotkeyKind.BrightnessDown;
            if (vendorKey && Core.Hardware.HotkeyCodeTable.IsBrightnessUpCode(payload))
                return HotkeyKind.BrightnessUp;

            // Consumer-control collection: Keyboard Brightness Decrement/Increment.
            if (id is 0x01 or 0x03 && length <= 8)
            {
                if (payload is 0x11 or 0x1A or 0x7A or 0x8B or 0xC5)
                    return HotkeyKind.BrightnessDown;
                if (payload is 0x12 or 0x1B or 0x79 or 0x8C or 0xC4)
                    return HotkeyKind.BrightnessUp;
            }

            if (length <= 8)
            {
                if (ContainsByte(buffer, length, 0x7A) || ContainsByte(buffer, length, 0x11) || ContainsByte(buffer, length, 0x7D))
                    return HotkeyKind.BrightnessDown;
                if (ContainsByte(buffer, length, 0x79) || ContainsByte(buffer, length, 0x12) || ContainsByte(buffer, length, 0x7C))
                    return HotkeyKind.BrightnessUp;
            }

            // NitroSense HID collection (UsagePage 0x0088, Usage 0x0001, non-Chicony):
            // Press-only discrete report with bytes 1-2 = 81 FF opens/toggles Dashboard.
            if (source == HidReportSource.NitroSpecialKey && length >= 3 && payload == 0x81 && buffer[2] == 0xFF)
                return HotkeyKind.Dashboard;

            // PH16-71 / PH18-71 Chicony 0x0088 special-key collection (VID 0x04F2, PID 0x0117/0x011A/0x0119):
            // PredatorSense key sends 04 81 FF on press and 04 00 00 on release (shared with Fn+F11/F12/F10/Esc release).
            if (source == HidReportSource.ChiconyModeKey)
            {
                if (vendorKey && payload == 0x81)
                    return HotkeyKind.Dashboard;
                if (id == 0x04 && length >= 3 && payload == 0x00 && buffer[2] == 0x00)
                    return HotkeyKind.DashboardRelease;
            }
            // PHN16-73 / PHN16S: report ID 0x04, payload 0x85 0xFF
            if (id == 0x04 && payload == 0x85)
                return HotkeyKind.Mode;
            if (length >= 3 && id == 0x04 && payload == 0x05 && buffer[2] == 1)
                return HotkeyKind.Mode;
            for (int i = 0; i < length - 1; i++)
            {
                if (buffer[i] == 0x85 && buffer[i + 1] == 0xFF)
                    return HotkeyKind.Mode;
            }

            return HotkeyKind.None;
        }

        private static bool ContainsByte(byte[] buffer, int length, byte value)
        {
            for (int i = 1; i < length; i++)
            {
                if (buffer[i] == value)
                    return true;
            }
            return false;
        }

        private async Task ReadLoopAsync(string path, HidReportSource source, CancellationToken token)
        {
            try
            {
                if (token.IsCancellationRequested || _disposed) return;
                AppLogger.Debug(() => $"TurboKey: opening HID {source} path '{ShortCollection(path)}'.");
                using SafeFileHandle handle = CreateFile(
                    path,
                    GenericRead | GenericWrite,
                    FileShareReadWrite,
                    IntPtr.Zero,
                    OpenExisting,
                    FileFlagOverlapped,
                    IntPtr.Zero);

                if (handle.IsInvalid)
                {
                    handle.Dispose();
                    using SafeFileHandle readOnly = CreateFile(
                        path, GenericRead, FileShareReadWrite, IntPtr.Zero,
                        OpenExisting, FileFlagOverlapped, IntPtr.Zero);
                    if (readOnly.IsInvalid)
                    {
                        int err = Marshal.GetLastWin32Error();
                        if (err != 5)
                            AppLogger.Debug(() => $"TurboKey: HID '{ShortCollection(path)}' unavailable (Win32 {err}).");
                        return;
                    }

                    await PumpReportsAsync(path, source, readOnly, token).ConfigureAwait(false);
                    return;
                }

                await PumpReportsAsync(path, source, handle, token).ConfigureAwait(false);
            }
            finally
            {
                if (source == HidReportSource.ChiconyModeKey)
                    _dashboardDeduplicator.CancelHidPress();
                lock (_pathsLock)
                {
                    _activePaths.Remove(path);
                }
            }
        }

        private async Task PumpReportsAsync(string path, HidReportSource source, SafeFileHandle handle, CancellationToken token)
        {
            byte[] buffer = new byte[256];
            try
            {
                using var stream = new FileStream(handle, FileAccess.Read, bufferSize: 1, isAsync: true);
                while (!token.IsCancellationRequested)
                {
                    int read;
                    try
                    {
                        // ReadAsync is completed by Windows I/O completion, or canceled
                        // on shutdown. No periodic wait or manually managed OVERLAPPED.
                        read = await stream.ReadAsync(buffer.AsMemory(), token).ConfigureAwait(false);
                    }
                    catch (IOException ex) when (!token.IsCancellationRequested)
                    {
                        int error = ex.HResult & 0xFFFF;
                        if (error is 6 or 995 or 1167) break;
                        await Task.Delay(250, token).ConfigureAwait(false);
                        continue;
                    }
                    if (read <= 0 || token.IsCancellationRequested || _disposed) break;
                    if (AppLogger.IsDebugEnabled)
                    {
                        bool logSeen;
                        lock (_seenReports)
                        {
                            logSeen = _seenReports.Count < UniqueReportCap;
                        }
                        if (logSeen)
                        {
                            string hex = ToHex(buffer, read);
                            lock (_seenReports)
                            {
                                if (_seenReports.Count < UniqueReportCap && _seenReports.Add(hex))
                                    AppLogger.Debug($"TurboKey: HID {ShortCollection(path)} ({source}) report {hex}");
                            }
                        }
                    }

                    ProcessReport(buffer, read, source, Environment.TickCount64, path);
                }
            }
            catch (OperationCanceledException) when (token.IsCancellationRequested || _disposed) { }
            catch (ObjectDisposedException) when (_disposed) { }
            catch (Exception ex)
            {
                if (!token.IsCancellationRequested && !_disposed) AppLogger.Debug(() => $"TurboKey: HID reader failed on '{ShortCollection(path)}': {ex.Message}");
            }
        }

        internal bool ProcessReport(byte[] buffer, int length, HidReportSource source, long nowMs, string path = "")
        {
            HotkeyKind kind = ClassifyReport(buffer, length, source);
            if (kind == HotkeyKind.None)
                return false;

            if (kind == HotkeyKind.Mode)
            {
                lock (_debounceLock)
                {
                    if (_lastModeTimestamp != 0 && nowMs >= _lastModeTimestamp && nowMs - _lastModeTimestamp < 80)
                        return false;
                    _lastModeTimestamp = nowMs;
                }
                if (_hotkeyCoordinator is not null &&
                    !_hotkeyCoordinator.TryAcceptModeKey(Core.Hardware.HotkeyTransportSource.Hid, nowMs))
                {
                    return false;
                }
                AppLogger.Debug(() => $"TurboKey: chassis Mode / Turbo HID ({source}) report {ToHex(buffer, length)}.");
                try { _onModeKeyPressed(); }
                catch (Exception ex) { AppLogger.Error($"TurboKey: Mode callback failed: {ex.Message}"); }
                return true;
            }

            if (kind == HotkeyKind.Dashboard)
            {
                if (source == HidReportSource.ChiconyModeKey)
                {
                    if (!_dashboardDeduplicator.HidPressed(nowMs))
                        return false;
                    Helpers.KeyboardActivity.NotePhysicalScanKey(Core.Hardware.HotkeyCodeTable.PredatorScanCode, extended: true, isKeyDown: true);
                    AppLogger.Debug(() => $"TurboKey: Chicony Predator HID press report {ToHex(buffer, length)} ({ShortCollection(path)}).");
                    return true;
                }

                if (!TryAcceptDashboardDebounce(nowMs))
                    return false;
                if (!_dashboardDeduplicator.TryActivateHid(nowMs))
                {
                    AppLogger.Debug(() => $"TurboKey: NitroSense HID Dashboard report {ToHex(buffer, length)} deduplicated against KeyboardHook.");
                    return false;
                }
                Helpers.KeyboardActivity.NotePhysicalScanKey(Core.Hardware.HotkeyCodeTable.PredatorScanCode, extended: true, isKeyDown: true);
                Helpers.KeyboardActivity.NotePhysicalScanKey(Core.Hardware.HotkeyCodeTable.PredatorScanCode, extended: true, isKeyDown: false);
                AppLogger.Debug(() => $"TurboKey: NitroSense HID Dashboard report {ToHex(buffer, length)} ({ShortCollection(path)}).");
                DispatchDashboardActivation();
                return true;
            }

            if (kind == HotkeyKind.DashboardRelease)
            {
                Helpers.KeyboardActivity.NotePhysicalScanKey(Core.Hardware.HotkeyCodeTable.PredatorScanCode, extended: true, isKeyDown: false);
                if (!_dashboardDeduplicator.HidReleased(nowMs))
                    return false;
                if (!TryAcceptDashboardDebounce(nowMs))
                    return false;
                AppLogger.Debug(() => $"TurboKey: Chicony Predator HID tap release {ToHex(buffer, length)} ({ShortCollection(path)}) -> Dashboard.");
                DispatchDashboardActivation();
                return true;
            }

            if (_onBrightnessDelta != null)
            {
                lock (_debounceLock)
                {
                    if (_lastBrightnessTimestamp != 0 && nowMs >= _lastBrightnessTimestamp && nowMs - _lastBrightnessTimestamp < 30)
                        return false;
                    _lastBrightnessTimestamp = nowMs;
                }
                int delta = kind == HotkeyKind.BrightnessUp ? 1 : -1;
                if (_hotkeyCoordinator is not null &&
                    !_hotkeyCoordinator.TryAcceptBrightness(Core.Hardware.HotkeyTransportSource.Hid, delta, nowMs))
                {
                    return false;
                }
                AppLogger.Debug(() => $"TurboKey: Fn brightness HID report {ToHex(buffer, length)} delta={delta}.");
                try { _onBrightnessDelta(delta); }
                catch (Exception ex) { AppLogger.Error($"TurboKey: Brightness callback failed: {ex.Message}"); }
                return true;
            }

            return false;
        }

        private bool TryAcceptDashboardDebounce(long nowMs)
        {
            lock (_debounceLock)
            {
                if (_lastDashboardTimestamp != 0 && nowMs >= _lastDashboardTimestamp && nowMs - _lastDashboardTimestamp < 80)
                    return false;
                _lastDashboardTimestamp = nowMs;
                return true;
            }
        }

        private void DispatchDashboardActivation()
        {
            try { _onDashboardKeyPressed?.Invoke(); }
            catch (Exception ex) { AppLogger.Error($"TurboKey: Dashboard callback failed: {ex.Message}"); }
            InvokeDashboardHandlers();
        }

        private static void InvokeDashboardHandlers()
        {
            Action? handlers = DashboardKeyPressed;
            if (handlers == null)
                return;
            foreach (Action subscriber in handlers.GetInvocationList())
            {
                try { subscriber(); }
                catch (Exception ex) { AppLogger.Error($"TurboKey: Dashboard event subscriber failed: {ex.Message}"); }
            }
        }

        private static string ShortCollection(string path)
        {
            if (string.IsNullOrEmpty(path))
                return "HID";
            int col = path.IndexOf("COL", StringComparison.OrdinalIgnoreCase);
            if (col >= 0 && col + 5 <= path.Length)
                return path.Substring(col, 5);
            if (path.IndexOf($"VID_{ChiconyVendorId:X4}", StringComparison.OrdinalIgnoreCase) >= 0)
                return $"{ChiconyVendorId:X4}";
            if (path.IndexOf(AcerEcHardwareId, StringComparison.OrdinalIgnoreCase) >= 0)
                return AcerEcHardwareId;
            return "0x0088";
        }

        private static string ToHex(byte[] buffer, int length)
        {
            var chars = new char[Math.Min(length, 16) * 3];
            int n = Math.Min(length, 16);
            for (int i = 0; i < n; i++)
            {
                byte b = buffer[i];
                chars[i * 3] = GetHex(b >> 4);
                chars[i * 3 + 1] = GetHex(b & 0xF);
                chars[i * 3 + 2] = i + 1 == n ? ' ' : ' ';
            }
            return new string(chars, 0, n * 3).TrimEnd();
        }

        private static char GetHex(int nibble) => (char)(nibble < 10 ? '0' + nibble : 'A' + (nibble - 10));

        [StructLayout(LayoutKind.Sequential)]
        private struct HidCaps
        {
            public ushort Usage, UsagePage, InputReportByteLength, OutputReportByteLength, FeatureReportByteLength;
            [MarshalAs(UnmanagedType.ByValArray, SizeConst = 17)] public ushort[] Reserved;
            public ushort NumberLinkCollectionNodes, NumberInputButtonCaps, NumberInputValueCaps, NumberInputDataIndices;
            public ushort NumberOutputButtonCaps, NumberOutputValueCaps, NumberOutputDataIndices;
            public ushort NumberFeatureButtonCaps, NumberFeatureValueCaps, NumberFeatureDataIndices;
        }

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Auto)]
        private static extern SafeFileHandle CreateFile(
            string lpFileName, uint dwDesiredAccess, uint dwShareMode,
            IntPtr lpSecurityAttributes, uint dwCreationDisposition, uint dwFlagsAndAttributes, IntPtr hTemplateFile);

        [DllImport("hid.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool HidD_GetPreparsedData(SafeFileHandle handle, out IntPtr data);

        [DllImport("hid.dll")]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool HidD_FreePreparsedData(IntPtr data);

        [DllImport("hid.dll")]
        private static extern int HidP_GetCaps(IntPtr data, out HidCaps caps);

        public void Dispose()
        {
            lock (_pathsLock)
            {
                if (_disposed)
                    return;
                _disposed = true;
                _cts.Cancel();
                _cts.Dispose();
            }
            Core.Hardware.HidArrivalHub.Arrived -= OnHidArrived;
            _dashboardDeduplicator.CancelHidPress();
        }
    }
}
