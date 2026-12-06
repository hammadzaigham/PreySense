using System;
using System.Linq;
using System.Management;
using System.Runtime.Versioning;
using System.Threading;

namespace PreySense
{
    /// <summary>
    /// Event arguments containing details from an ACPI hotkey event.
    /// </summary>
    public class HotKeyEventArgs : EventArgs
    {
        public byte Category { get; }
        public byte SubEventId { get; }
        public ushort Parameter { get; }

        public HotKeyEventArgs(byte category, byte subEventId, ushort parameter)
        {
            Category = category;
            SubEventId = subEventId;
            Parameter = parameter;
        }
    }

    /// <summary>
    /// Listens for ACPI WMI events emitted by the Acer Embedded Controller.
    /// PHN16S chain: EC _QFA → GHKE=5, HKEV(0x07,0) → Notify(WMID, 0xBC) →
    /// APGeEvent.EventDetail uint8[8] = {0x07, 0x05, 0x01, 0, …}.
    /// </summary>
    [SupportedOSPlatform("windows")]
    public class TurboKeyWatcher : IDisposable
    {
        public const byte ModeKeyCategory = Core.Hardware.HotkeyCodeTable.AcpiModeKeyCategory;
        public const byte ModeKeyId = Core.Hardware.HotkeyCodeTable.AcpiModeKeyId;

        private readonly object _lock = new();
        private readonly Core.Hardware.HotkeyCoordinator? _hotkeyCoordinator;
        private ManagementEventWatcher? _apgeWatcher;
        private ManagementEventWatcher? _genericWatcher;
        private Thread? _thread;
        private ManualResetEventSlim? _stop;
        private bool _isDisposed;

        public event EventHandler<HotKeyEventArgs>? TurboKeyPressed;
        public event EventHandler<HotKeyEventArgs>? HotKeyReceived;
        public event EventHandler<PreySense.Core.Services.PowerSourceKind>? PowerSourceReceived;
        public event EventHandler<PreySense.Battery.BatteryCalibrationEventOutcome>? BatteryCalibrationEventReceived;

        public TurboKeyWatcher() : this(Core.Hardware.HotkeyCoordinator.Shared) { }

        internal TurboKeyWatcher(Core.Hardware.HotkeyCoordinator? hotkeyCoordinator)
        {
            _hotkeyCoordinator = hotkeyCoordinator;
        }

        public bool IsRunning
        {
            get { lock (_lock) return _thread != null && _thread.IsAlive; }
        }

        public void Start()
        {
            lock (_lock)
            {
                if (_isDisposed || _thread != null) return;
                _stop = new ManualResetEventSlim(false);
                _thread = new Thread(WatchThread)
                {
                    IsBackground = true,
                    Name = "PreySense.TurboKey"
                };
                _thread.SetApartmentState(ApartmentState.MTA);
                _thread.Start();
            }
        }

        private void WatchThread()
        {
            try
            {
                _apgeWatcher = StartClassWatcher("APGeEvent");
                if (_apgeWatcher == null)
                {
                    _genericWatcher = StartClassWatcher("AcerGenericEvent");
                }
                AppLogger.Log($"TurboKey: MTA WMI listeners started (APGe={_apgeWatcher != null}, Generic={_genericWatcher != null}).");
                _stop?.Wait();
            }
            catch (Exception ex)
            {
                AppLogger.Log($"TurboKey: watcher thread failed: {ex.Message}");
            }
            finally
            {
                StopWatcher(ref _apgeWatcher);
                StopWatcher(ref _genericWatcher);
            }
        }

        private ManagementEventWatcher? StartClassWatcher(string className)
        {
            ManagementEventWatcher? watcher = null;
            try
            {
                var scope = new ManagementScope(@"root\wmi");
                scope.Connect();
                watcher = new ManagementEventWatcher(scope, new EventQuery($"SELECT * FROM {className}"));
                watcher.EventArrived += OnEventArrived;
                watcher.Start();
                AppLogger.Log($"TurboKey: subscribed {className}.");
                return watcher;
            }
            catch (Exception ex)
            {
                AppLogger.Log($"TurboKey: failed to start {className}: {ex.Message}");
                if (watcher != null)
                {
                    try { watcher.Stop(); } catch { }
                    try { watcher.Dispose(); } catch { }
                }
                return null;
            }
        }

        internal static bool TryParseEventDetail(object? rawDetail, out byte category, out byte subEventId, out ushort param)
        {
            category = 0;
            subEventId = 0;
            param = 0;

            switch (rawDetail)
            {
                case string text when int.TryParse(text, out int parsedText):
                    return TryParseEventDetail(parsedText, out category, out subEventId, out param);
                case byte[] bytes when bytes.Length >= 1:
                    category = bytes[0];
                    subEventId = bytes.Length > 1 ? bytes[1] : (byte)0;
                    param = bytes.Length >= 4
                        ? (ushort)(bytes[2] | (bytes[3] << 8))
                        : (bytes.Length >= 3 ? bytes[2] : (ushort)0);
                    return true;
                case byte b:
                    category = b;
                    return true;
                case sbyte sb:
                    category = (byte)sb;
                    return true;
                case short s:
                    return TryParseEventDetail(unchecked((ushort)s), out category, out subEventId, out param);
                case ushort us:
                    category = (byte)(us & 0xFF);
                    subEventId = (byte)((us >> 8) & 0xFF);
                    return true;
                case int i:
                    return TryParseEventDetail(unchecked((uint)i), out category, out subEventId, out param);
                case uint u:
                    category = (byte)(u & 0xFF);
                    subEventId = (byte)((u >> 8) & 0xFF);
                    param = (ushort)((u >> 16) & 0xFFFF);
                    return true;
                case long l:
                    return TryParseEventDetail(unchecked((uint)l), out category, out subEventId, out param);
                case ulong ul:
                    return TryParseEventDetail(unchecked((uint)ul), out category, out subEventId, out param);
                case Array arr when arr.Length >= 1:
                    var copy = new byte[Math.Min(arr.Length, 8)];
                    for (int i = 0; i < copy.Length; i++)
                    {
                        object? item = arr.GetValue(i);
                        if (item == null) continue;
                        try { copy[i] = Convert.ToByte(item); }
                        catch { return false; }
                    }
                    return TryParseEventDetail(copy, out category, out subEventId, out param);
                default:
                    return false;
            }
        }

        public static bool IsPhysicalModeKey(object? rawDetail)
        {
            if (!TryParseEventDetail(rawDetail, out byte category, out byte subEventId, out ushort param))
                return false;
            return IsPhysicalModeKey(category, subEventId, param);
        }

        /// <summary>
        /// Checks whether an ACPI/WMI hotkey event represents a keyboard brightness / lighting adjustment
        /// (e.g. Fn+F11, Fn+F12, backlight toggle/level). These must NEVER trigger a mode switch.
        /// </summary>
        public static bool IsBrightnessEvent(byte category, byte subEventId, ushort param) =>
            Core.Hardware.HotkeyCodeTable.IsAcpiBrightnessEvent(category, subEventId, param);

        public static bool IsPhysicalModeKey(byte category, byte subEventId, ushort param) =>
            Core.Hardware.HotkeyCodeTable.IsAcpiModeKeyEvent(category, subEventId, param);

        private void OnEventArrived(object sender, EventArrivedEventArgs e)
        {
            try
            {
                using var eventObj = e.NewEvent;
                if (eventObj == null) return;

                object? rawDetail = null;
                try { rawDetail = eventObj.Properties["EventDetail"]?.Value; } catch { }
                rawDetail ??= SafeIndexer(eventObj, "EventDetail");

                if (!TryParseEventDetail(rawDetail, out byte category, out byte subEventId, out ushort param))
                {
                    AppLogger.Log($"TurboKey: ignored event EventDetail type {rawDetail?.GetType().FullName ?? "null"} value={FormatRawDetail(rawDetail)}");
                    return;
                }

                AppLogger.Log($"TurboKey: {eventObj.ClassPath?.ClassName} Category=0x{category:X2} ID=0x{subEventId:X2} Param=0x{param:X4} raw={FormatRawDetail(rawDetail)}");

                var args = new HotKeyEventArgs(category, subEventId, param);
                HotKeyReceived?.Invoke(this, args);

                if (category == 0x08)
                {
                    if (PreySense.Helpers.WmiController.TryParseAcerPowerEvent(new byte[] { category, subEventId }, out var source))
                    {
                        AppLogger.Log($"TurboKey: ACPI power source event: {source}.");
                        PowerSourceReceived?.Invoke(this, source);
                    }
                }
                else if (PreySense.Battery.BatteryCalibrationService.TryParseCalibrationEvent(category, subEventId, out var calibrationOutcome))
                {
                    AppLogger.Log($"TurboKey: ACPI battery calibration event: {calibrationOutcome}.");
                    BatteryCalibrationEventReceived?.Invoke(this, calibrationOutcome);
                }
                else if (IsPhysicalModeKey(category, subEventId, param))
                {
                    if (_hotkeyCoordinator is null ||
                        _hotkeyCoordinator.TryAcceptModeKey(Core.Hardware.HotkeyTransportSource.AcpiWmi, Environment.TickCount64))
                    {
                        AppLogger.Log("TurboKey: chassis Mode / Turbo key detected.");
                        TurboKeyPressed?.Invoke(this, args);
                    }
                }
                // Fn RGB brightness keys are left to firmware; PreySense does not monitor or replay them.
            }
            catch (Exception ex)
            {
                AppLogger.Log($"TurboKey: error processing event: {ex.Message}");
            }
        }

        private static string FormatRawDetail(object? rawDetail) => rawDetail switch
        {
            byte[] bytes => BitConverter.ToString(bytes),
            Array arr => string.Join("-", arr.Cast<object?>().Take(8).Select(static v =>
            {
                if (v is null) return "null";
                try { return Convert.ToInt64(v).ToString("X2"); }
                catch { return v.ToString() ?? "?"; }
            })),
            null => "null",
            _ => $"{rawDetail.GetType().Name}:{rawDetail}"
        };

        private static object? SafeIndexer(ManagementBaseObject eventObj, string name)
        {
            try { return eventObj[name]; }
            catch { return null; }
        }

        public void Stop()
        {
            Thread? thread;
            lock (_lock)
            {
                _stop?.Set();
                thread = _thread;
                _thread = null;
            }

            if (thread != null && thread.IsAlive && !thread.Join(1000))
                AppLogger.Log("TurboKey: watcher thread did not stop promptly.");

            lock (_lock)
            {
                _stop?.Dispose();
                _stop = null;
            }
        }

        private static void StopWatcher(ref ManagementEventWatcher? watcher)
        {
            if (watcher == null) return;
            try
            {
                watcher.Stop();
                watcher.Dispose();
            }
            catch (Exception ex)
            {
                AppLogger.Log($"TurboKey: error stopping watcher: {ex.Message}");
            }
            watcher = null;
        }

        public void Dispose()
        {
            lock (_lock)
            {
                if (_isDisposed) return;
                _isDisposed = true;
            }
            Stop();
            Battery.BatteryCalibrationService.ReleaseSleepGuard();
        }
    }
}
