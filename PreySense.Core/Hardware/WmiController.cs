using System.Drawing;
using System.Diagnostics;
using System.Management;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using PreySense;
using PreySense.Battery;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Lighting.Engine;
using PreySense.Mode;
using PreySense.Rgb;

namespace PreySense.Helpers
{
    [SupportedOSPlatform("windows")]
    public partial class WmiController : IDisposable
    {

        private ManagementObject? _cachedObj;
        private ManagementObject? _cachedApgeObj;
        private ManagementObject? _cachedBatteryObj;
        private readonly Dictionary<string, (ManagementBaseObject Params, string InputName, CimType InputType)> _cachedGamingMethodParams = new(StringComparer.Ordinal);
        private ManagementBaseObject? _cachedApgeSetParams;
        private string? _cachedApgeSetParamName;
        private ManagementBaseObject? _cachedApgeGetParams;
        private string? _cachedApgeGetParamName;
        private readonly object _lock = new();



        private byte _lastR = 0, _lastG = 150, _lastB = 255;
        private byte _brightness = 100;
        private byte _speed = 5;       
        private byte _direction = 1;   
        private int _lastMode = 0;     
        private int _lastSetFanMode = -1;
        private int _lastSetCpuSpeed = -1;
        private int _lastSetGpuSpeed = -1;
        // Acer SetGamingMiscSetting(0x0B) can succeed while GetGamingMiscSetting(0x0B)
        // fails or returns an unknown byte on some firmwares. Cache the last known
        // Quiet/Balanced/Performance/Turbo/Eco value so mode-gated GPU apply can proceed.
        private byte? _lastKnownPowerMode;
        private IReadOnlyList<byte>? _cachedSupportedPowerModes;
        private Color[] _zoneColors = new Color[4] { 
            Color.FromArgb(0, 150, 255), 
            Color.FromArgb(0, 150, 255), 
            Color.FromArgb(0, 150, 255), 
            Color.FromArgb(0, 150, 255) 
        };

        public byte Brightness => _brightness;
        public byte Speed => _speed;
        public byte Direction => _direction;
        public Color[] ZoneColors => _zoneColors;

        private static ManagementObject? FirstOrDefaultAndDisposeRest(ManagementObjectSearcher searcher)
        {
            using var results = searcher.Get();
            ManagementObject? first = null;
            foreach (ManagementBaseObject item in results)
            {
                if (first is null && item is ManagementObject mo)
                {
                    first = mo;
                }
                else
                {
                    item.Dispose();
                }
            }
            return first;
        }

        public ManagementObject? GetWmiObject()
        {
            lock (_lock)
            {
                if (_cachedObj != null) return _cachedObj;
                try
                {
                    return DiscoverGamingInstance();
                }
                catch { _cachedObj = null; }
                return _cachedObj;
            }
        }

        private ManagementObject? DiscoverGamingInstance()
        {
            if (_cachedObj is not null) return _cachedObj;
            using var searcher = new ManagementObjectSearcher(AcerWmi.Namespace, $"SELECT * FROM {AcerWmi.Classes.GamingFunction}");
            return _cachedObj = FirstOrDefaultAndDisposeRest(searcher);
        }

        private ManagementObject? GetApgeObject()
        {
            lock (_lock)
            {
                if (_cachedApgeObj != null) return _cachedApgeObj;
                try
                {
                    using var searcher = new ManagementObjectSearcher(AcerWmi.Namespace, $"SELECT * FROM {AcerWmi.Classes.ApgeAction}");
                    _cachedApgeObj = FirstOrDefaultAndDisposeRest(searcher);
                }
                catch { _cachedApgeObj = null; }
                return _cachedApgeObj;
            }
        }

        private ManagementObject? GetBatteryObject()
        {
            lock (_lock)
            {
                if (_cachedBatteryObj != null) return _cachedBatteryObj;
                using var searcher = new ManagementObjectSearcher(AcerWmi.Namespace, $"SELECT * FROM {AcerWmi.Classes.BatteryControl}");
                return _cachedBatteryObj = FirstOrDefaultAndDisposeRest(searcher);
            }
        }

        public void InvalidateCache()
        {
            lock (_lock)
            {
                foreach (var entry in _cachedGamingMethodParams.Values)
                {
                    try { entry.Params.Dispose(); } catch { }
                }
                _cachedGamingMethodParams.Clear();
                _cachedApgeSetParams?.Dispose();
                _cachedApgeSetParams = null;
                _cachedApgeSetParamName = null;
                _cachedApgeGetParams?.Dispose();
                _cachedApgeGetParams = null;
                _cachedApgeGetParamName = null;
                _cachedObj?.Dispose();
                _cachedObj = null;
                _cachedApgeObj?.Dispose();
                _cachedApgeObj = null;
                _cachedBatteryObj?.Dispose();
                _cachedBatteryObj = null;
                _cachedSupportedPowerModes = null;
                _wmiFanBoostSupported = null;
                _cachedCoolBoostSupported = null;
                _cachedNativeFanTableSupported = null;
            }
        }

        private (bool success, ulong output) SendCommand(string method, ulong input)
        {
            lock (_lock)
            {
                try
                {
                    var obj = GetWmiObject();
                    if (obj == null) return (false, 0);

                    ulong result = InvokeGamingCommand(obj, method, input);
                    return ((result & 0xFF) == 0, result);
                }
                catch (Exception ex)
                {
                    AppLogger.Log($"WMI {method}(0x{input:X}) FAILED: {ex.Message}");
                    InvalidateCache();
                    return (false, 0);
                }
            }
        }

        private ulong InvokeGamingCommand(ManagementObject obj, string method, ulong input)
        {
            if (!_cachedGamingMethodParams.TryGetValue(method, out var cached))
            {
                var created = obj.GetMethodParameters(method);
                string inputName = "gmInput";
                foreach (var inProp in created.Properties.Cast<PropertyData>())
                {
                    if (!inProp.Name.StartsWith("__"))
                    {
                        inputName = inProp.Name;
                        break;
                    }
                }
                var inputProp = created.Properties[inputName];
                cached = (created, inputName, inputProp.Type);
                _cachedGamingMethodParams[method] = cached;
            }

            object typedInput = cached.InputType switch
            {
                System.Management.CimType.UInt32 => Convert.ToUInt32(input),
                System.Management.CimType.UInt16 => Convert.ToUInt16(input),
                System.Management.CimType.SInt32 => Convert.ToInt32(input),
                System.Management.CimType.SInt64 => Convert.ToInt64(input),
                System.Management.CimType.UInt64 => Convert.ToUInt64(input),
                _ => input
            };
            cached.Params[cached.InputName] = typedInput;
            using var outParams = obj.InvokeMethod(method, cached.Params, null);
            // Dynamically discover the output parameter name
            string outputName = "gmOutput";
            foreach (var outProp in outParams.Properties.Cast<PropertyData>())
            {
                if (outProp.Name != "ReturnValue" && !outProp.Name.StartsWith("__"))
                {
                    outputName = outProp.Name;
                    break;
                }
            }
            ulong result = Convert.ToUInt64(outParams[outputName]);
            return result;
        }

        private readonly Lazy<EnekRgbClient> _enekRgbClient = new(() => new EnekRgbClient(), true);
        private readonly Lazy<PreySense.Core.Hardware.AcerEcHidBacklight> _ecHidBacklight = new(() => new(), true);
        private int? _ledTimeoutSeconds;
        private volatile bool _hardwareTimeoutSuppressed;
        private volatile int _appliedKeyboardBrightness = -1;
        internal Func<PreySense.Core.Hardware.AcerEcHidBacklight.Status?>? EcHidStatusReader { get; set; }
        internal Func<int, int, bool>? EcHidBacklightWriter { get; set; }
        internal int AppliedKeyboardBrightness => _appliedKeyboardBrightness;
        public string LastKeyboardTransport { get; private set; } = "none";
        public bool LastKeyboardWriteSucceeded { get; private set; }
        private UnifiedLightingEngine? _attachedLightingEngine;
        private readonly Lazy<OemLightingController> _oemLighting = new(() => new OemLightingController(), true);
        public OemLightingController OemLighting => _oemLighting.Value;

        internal EnekRgbClient EnekRgbClient => _enekRgbClient.Value;

        public string DescribeKeyboardLightingTransport()
        {
            if (IsEnekRgbAvailable)
                return "ENEK5130 HID";
            return _oemLighting.IsValueCreated
                ? OemLighting.DescribeActiveKeyboardTransport()
                : LastKeyboardTransport;
        }

        public AcerEcLightingDevice.PseeVerificationResult VerifyKeyboardPseeReadback() =>
            _oemLighting.IsValueCreated
                ? OemLighting.VerifyKeyboardPseeReadback()
                : new AcerEcLightingDevice.PseeVerificationResult(false, false, null, "not applicable");

        public void ResetKeyboardLightingTransport()
        {
            if (_enekRgbClient.IsValueCreated)
                _enekRgbClient.Value.ForceReconnect();
        }

        public IReadOnlyList<ILightingTransportSink> CreateLightingSinks() =>
            OemLighting.CreateLightingSinks(
                IsEnekRgbAvailable ? EnekRgbClient : null,
                RearmKeyboardTimeout);

        public void AttachLightingEngine(UnifiedLightingEngine engine)
        {
            ArgumentNullException.ThrowIfNull(engine);
            if (_attachedLightingEngine is { } previous)
                previous.HardwareTimeoutSuppressionChanged -= OnEngineHardwareTimeoutSuppressionChanged;
            _attachedLightingEngine = engine;
            engine.HardwareTimeoutSuppressionChanged += OnEngineHardwareTimeoutSuppressionChanged;
        }

        private void OnEngineHardwareTimeoutSuppressionChanged(bool suppress)
        {
            try
            {
                if (suppress) SuppressHardwareTimeout();
                else RestoreHardwareTimeout();
            }
            catch (Exception ex)
            {
                AppLogger.Log($"Hardware timeout suppression update failed: {ex.Message}");
            }
        }

        public bool IsEnekRgbAvailable => EnekRgbClient.IsAvailable;
        public bool IsCoverLogoHidAvailable => AcerHidLightingCapabilities.GetSupportedTargets().Contains(0x83);

        public WmiController()
        {
        }

        private static bool IsKnownOperatingMode(byte mode)
        {
            return mode is 0x00 or 0x01 or 0x04 or 0x05 or 0x06;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct SYSTEM_POWER_STATUS
        {
            public byte ACLineStatus;
            public byte BatteryFlag;
            public byte BatteryLifePercent;
            public byte SystemStatusFlag;
            public int BatteryLifeTime;
            public int BatteryFullLifeTime;
        }

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool GetSystemPowerStatus(out SYSTEM_POWER_STATUS lpSystemPowerStatus);

        public bool TryGetPowerStatus(out bool onAc, out float batteryPercent)
        {
            if (GetSystemPowerStatus(out var status) && status.ACLineStatus is 0 or 1)
            {
                onAc = status.ACLineStatus == 1;
                batteryPercent = status.BatteryLifePercent <= 100 ? status.BatteryLifePercent : float.NaN;
                return true;
            }
            onAc = false;
            batteryPercent = float.NaN;
            return false;
        }

        public PowerSourceKind ReadPowerSource()
        {
            return TryGetPowerStatus(out bool onAc, out _) ? ReadPowerSource(onAc) : PowerSourceKind.Unknown;
        }

        public PowerSourceKind ReadPowerSource(bool onAc)
        {
            if (!onAc)
                return PowerSourceKind.Battery;

            return PowerSourceKind.Ac;
        }


        public void SetRgbMode(int mode, byte r, byte g, byte b, byte brightness, byte speed, byte direction)
        {
            _lastR = r; _lastG = g; _lastB = b;
            _brightness = (byte)Math.Clamp((int)brightness, 0, 100);
            _speed = speed;
            _direction = direction;
            _lastMode = mode;
            if (mode == 0)
            {
                Color c = Color.FromArgb(r, g, b);
                for (int i = 0; i < 4; i++)
                    _zoneColors[i] = c;
            }
            ApplyLightingMode(mode);
        }

        public void ApplyRgbState()
        {
            if (_lastMode == 0)
            {
                ApplyZoneLighting();
            }
            else
            {
                ApplyLightingMode(_lastMode);
            }
        }

        public void NoteBrightness(byte brightness)
        {
            byte clamped = (byte)Math.Clamp((int)brightness, 0, 100);
            _brightness = clamped;
            _appliedKeyboardBrightness = clamped;
        }

        public bool TryGetEcHidKeyboardStatus(out PreySense.Core.Hardware.AcerEcHidBacklight.Status status)
        {
            if (EcHidStatusReader is not null)
            {
                var read = EcHidStatusReader();
                status = read ?? default;
                return read.HasValue;
            }
            return _ecHidBacklight.Value.TryGet(out status);
        }

        public void SetBrightness(byte brightness)
        {
            _brightness = (byte)Math.Clamp((int)brightness, 0, 100);
            ApplyLightingMode(_lastMode);
        }

        public void SetSpeed(byte speed)
        {
            _speed = speed;
            ApplyLightingMode(_lastMode);
        }

        public void SetLogoLighting(int mode, byte r, byte g, byte b, byte brightness, byte speed, bool enabled = true)
        {
            if (!IsCoverLogoHidAvailable) return;
            byte scaledBrightness = !enabled || mode == 0 ? (byte)0 : Math.Clamp(brightness, (byte)0, (byte)100);
            // HID / Acer logo modes are 1–5. UI speed is 0–100%.
            byte logoSpeed = (byte)Math.Clamp(speed <= 5 ? speed : (int)Math.Round(Math.Max((int)speed, 1) / 20.0), 1, 5);
            int activeMode = (!enabled || scaledBrightness == 0) ? 0 : mode;
            Color color = Color.FromArgb(r, g, b);

            if (EnekRgbClient.IsAvailable && EnekRgbClient.SetLogoLighting(activeMode, color, scaledBrightness, logoSpeed))
            {
                AppLogger.Log($"Cover logo lighting set via ENEK5130 HID target 0x83 (mode={activeMode}, color=#{r:X2}{g:X2}{b:X2}, brightness={scaledBrightness}, speed={logoSpeed}, enabled={enabled}).");
                return;
            }

            AppLogger.Log($"Cover logo mode {activeMode} was not applied: no supported RGB transport is available.");
        }

        public void SetZoneColors(Color[] colors, byte brightness)
        {
            if (colors != null && colors.Length > 0)
            {
                Array.Copy(colors, _zoneColors, Math.Min(colors.Length, _zoneColors.Length));
                _lastR = colors[0].R;
                _lastG = colors[0].G;
                _lastB = colors[0].B;
            }
            _brightness = brightness;
            _lastMode = 0;
            ApplyZoneLighting();
        }

        public void ApplyZoneLighting()
        {
            byte scaledBrightness = (byte)Math.Clamp((int)_brightness, 0, 100);

            if (EnekRgbClient.IsAvailable && EnekRgbClient.SetZoneColors(_zoneColors, scaledBrightness))
            {
                LastKeyboardTransport = "ENEK5130 HID";
                LastKeyboardWriteSucceeded = true;
                RearmKeyboardTimeout(scaledBrightness);
                return;
            }

            try
            {
                if (OemLighting.ApplyKeyboardFallback(_zoneColors, scaledBrightness))
                {
                    LastKeyboardTransport = OemLighting.DescribeActiveKeyboardTransport();
                    LastKeyboardWriteSucceeded = true;
                    RearmKeyboardTimeout(scaledBrightness);
                    return;
                }
            }
            catch
            {
                LastKeyboardTransport = OemLighting.DescribeActiveKeyboardTransport();
                LastKeyboardWriteSucceeded = false;
                throw;
            }

            LastKeyboardTransport = "none";
            LastKeyboardWriteSucceeded = false;
            AppLogger.Log("ApplyZoneLighting: no supported RGB transport is available.");
        }

        private void ApplyLightingMode(int mode)
        {
            if (mode == 0)
            {
                ApplyZoneLighting();
                return;
            }

            if (mode >= 8)
                return;

            byte scaledBrightness = (byte)Math.Clamp((int)_brightness, 0, 100);
            byte scaledSpeed = (byte)Math.Clamp((int)_speed, 1, 10);
            // Match Static: full RGB + brightness byte. Pre-dimming RGB made HW effects look darker.
            var effectColor = Color.FromArgb(_lastR, _lastG, _lastB);

            if (EnekRgbClient.IsAvailable)
            {
                if (EnekRgbClient.SetDynamicEffect(mode, effectColor, scaledBrightness, scaledSpeed, _direction))
                {
                    string modeName = mode >= 0 && mode < RgbProfile.UiModeNames.Length ? RgbProfile.UiModeNames[mode] : $"Unknown (0x{mode:X})";
                    AppLogger.Log($"Keyboard lighting mode set via ENEK5130 Direct HID: {modeName} (brightness={_brightness}, speed={_speed}, direction={_direction})");
                    LastKeyboardTransport = "ENEK5130 HID";
                    LastKeyboardWriteSucceeded = true;
                    RearmKeyboardTimeout(scaledBrightness);
                    return;
                }
            }

            try
            {
                if (OemLighting.ApplyKeyboardModeFallback(mode, effectColor, scaledBrightness, scaledSpeed, _direction))
                {
                    LastKeyboardTransport = OemLighting.DescribeActiveKeyboardTransport();
                    LastKeyboardWriteSucceeded = true;
                    RearmKeyboardTimeout(scaledBrightness);
                    return;
                }
            }
            catch
            {
                LastKeyboardTransport = OemLighting.DescribeActiveKeyboardTransport();
                LastKeyboardWriteSucceeded = false;
                throw;
            }
            LastKeyboardTransport = "none";
            LastKeyboardWriteSucceeded = false;
            AppLogger.Log($"ApplyLightingMode: no supported RGB transport is available (mode={mode}).");
        }



        public readonly record struct ThermalSnapshot(int CpuTemp, int GpuTemp, int CpuRpm, int GpuRpm);

        /// <summary>
        /// One WMI parameter object and one lock for the four live thermal sensors.
        /// </summary>
        public ThermalSnapshot ReadThermalSensors(bool includeTemperatures = true, bool readCpuRpm = true, bool readGpuRpm = true)
        {
            lock (_lock)
            {
                try
                {
                    var obj = GetWmiObject();
                    if (obj == null)
                        return new ThermalSnapshot(-1, -1, -1, -1);

                    int cpuTemp = includeTemperatures ? ReadSensor(ref obj, AcerWmi.Sensors.CpuTemperature) : -1;
                    // GPU temperature comes from NVIDIA; avoid the stale EC GPU sensor.
                    int gpuTemp = 0;
                    int cpuRpm = readCpuRpm && obj != null ? ReadSensor(ref obj, AcerWmi.Sensors.CpuFanRpm) : -1;
                    int gpuRpm = readGpuRpm && obj != null ? ReadSensor(ref obj, AcerWmi.Sensors.GpuFanRpm) : -1;
                    return new ThermalSnapshot(cpuTemp, gpuTemp, cpuRpm, gpuRpm);
                }
                catch
                {
                    InvalidateCache();
                    return new ThermalSnapshot(-1, -1, -1, -1);
                }
            }
        }

        private int GetSensorReading(ulong sensorId)
        {
            lock (_lock)
            {
                try
                {
                    var obj = GetWmiObject();
                    if (obj == null) return -1;

                    return ReadSensor(ref obj, sensorId);
                }
                catch
                {
                    InvalidateCache();
                    return -1;
                }
            }
        }

        private int ReadSensor(ref ManagementObject? obj, ulong sensorId)
        {
            if (obj == null) return -1;
            long started = Stopwatch.GetTimestamp();
            try
            {
                ulong raw = InvokeGamingCommand(obj, AcerWmi.GamingMethods.GetSystemInfo,
                    0x0001ul | (sensorId << 8));
                if ((raw & 0xFF) == 0) return (int)((raw >> 8) & 0xFFFF);
                AppLogger.Error($"EC sensor 0x{sensorId:X} failed: firmware returned 0x{raw:X}.");
            }
            catch (Exception ex)
            {
                AppLogger.Error($"EC sensor 0x{sensorId:X} failed: {ex.Message}");
                InvalidateCache();
                obj = GetWmiObject();
            }
            finally
            {
                double elapsed = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
                if (elapsed >= 500)
                    AppLogger.Warn($"Slow EC {SensorName(sensorId)} query: {elapsed:F0} ms. Other firmware operations may have waited.");
            }
            return -1;
        }

        private static string SensorName(ulong sensorId) => sensorId switch
        {
            AcerWmi.Sensors.CpuTemperature => "CPU temperature",
            AcerWmi.Sensors.CpuFanRpm => "CPU fan RPM",
            AcerWmi.Sensors.GpuFanRpm => "GPU fan RPM",
            AcerWmi.Sensors.GpuTemperature => "GPU temperature",
            _ => $"sensor 0x{sensorId:X2}"
        };


        /// <summary>
        /// Queries AcerGamingFunction.GetGamingMiscSetting(0x000A) for firmware-supported operating modes
        /// without cycling hardware modes. Falls back to all known modes only when 0x000A is unimplemented
        /// on a firmware that still exposes GetGamingMiscSetting(0x0B).
        /// </summary>
        public IReadOnlyList<byte> GetSupportedPowerModes()
        {
            lock (_lock)
            {
                if (_cachedSupportedPowerModes is { } cached)
                    return cached;
            }

            IReadOnlyList<byte> detected = ProbeSupportedPowerModes();
            lock (_lock)
            {
                if (detected.Count > 0)
                    _cachedSupportedPowerModes ??= detected;
                return _cachedSupportedPowerModes ?? detected;
            }
        }

        private IReadOnlyList<byte> ProbeSupportedPowerModes()
        {
            var (success, output) = SendCommand(AcerWmi.GamingMethods.GetMiscSetting, 0x000Aul);
            if (success)
            {
                byte mask = (byte)((output >> 8) & 0xFF);
                var parsed = ProfileManager.ParseSupportedProfilesMask(mask);
                if (parsed.Count > 0)
                {
                    AppLogger.Log($"Supported power modes from firmware (0x000A mask=0x{mask:X2}): [{string.Join(", ", parsed.Select(m => $"0x{m:X2}"))}]");
                    return parsed;
                }
            }

            if (TryGetPowerProfileWmi(out _))
            {
                AppLogger.Log("Supported power modes: 0x000A unavailable; WMI 0x0B readable so falling back to standard modes.");
                return ProfileManager.AllModes;
            }

            return Array.Empty<byte>();
        }

        public bool SetPowerMode(byte mode)
        {
            if (!GetSupportedPowerModes().Contains(mode))
            {
                AppLogger.Log($"SetPowerMode: mode 0x{mode:X2} is not supported by firmware; ignoring.");
                return false;
            }

            ulong payload = (ulong)0x0B | ((ulong)mode << 8);
            AppLogger.Log($"[SetPowerMode-Diag] START: Requesting mode 0x{mode:X2} (Payload: 0x{payload:X8})");

            var (success, rawOutput) = SendCommand(AcerWmi.GamingMethods.SetMiscSetting, payload);
            AppLogger.Log($"[SetPowerMode-Diag] SendCommand(SetGamingMiscSetting): success={success}, rawOutput=0x{rawOutput:X}");
            if (!success)
                return false;

            lock (_lock)
            {
                _lastSetFanMode = -1;
            }
            SyncWindowsPowerMode(mode);
            return true;
        }

        public bool TryGetPowerProfile(out byte mode)
        {
            if (TryGetPowerProfileWmi(out mode))
            {
                lock (_lock) { _lastKnownPowerMode = mode; }
                return true;
            }

            lock (_lock)
            {
                if (_lastKnownPowerMode is byte known)
                {
                    mode = known;
                    AppLogger.Log($"TryGetPowerProfile: WMI read failed; using last-known mode 0x{mode:X2}.");
                    return true;
                }
            }

            mode = 0;
            return false;
        }

        public bool TryGetPowerProfileWmi(out byte mode)
        {
            var (success, output) = SendCommand(AcerWmi.GamingMethods.GetMiscSetting, 0x0Bul);
            mode = (byte)((output >> 8) & 0xFF);
            if (success && IsKnownOperatingMode(mode))
                return true;

            AppLogger.Log($"TryGetPowerProfileWmi: invalid mode 0x{mode:X2} (success={success}, output=0x{output:X}).");
            return false;
        }

        public int CpuTemp => GetSensorReading(AcerWmi.Sensors.CpuTemperature);
        public int GpuTemp => GetSensorReading(AcerWmi.Sensors.GpuTemperature);
        public int CpuFanRpm => GetSensorReading(AcerWmi.Sensors.CpuFanRpm);
        public int GpuFanRpm => GetSensorReading(AcerWmi.Sensors.GpuFanRpm);

        private void SyncWindowsPowerMode(byte acerMode) =>
            WindowsPowerModeService.ApplyForMode(acerMode, ReadPowerSource());

        private ulong? SendApgeCommand(string method, ulong input)
        {
            lock (_lock)
            {
                try
                {
                    var obj = GetApgeObject();
                    if (obj == null) return null;

                    ManagementBaseObject inParams;
                    string paramName;
                    if (string.Equals(method, AcerWmi.ApgeMethods.SetFunction, StringComparison.Ordinal))
                    {
                        if (_cachedApgeSetParams == null)
                        {
                            _cachedApgeSetParams = obj.GetMethodParameters(method);
                            _cachedApgeSetParamName = "uiInput";
                            foreach (var prop in _cachedApgeSetParams.Properties.Cast<PropertyData>())
                            {
                                _cachedApgeSetParamName = prop.Name;
                                break;
                            }
                        }
                        inParams = _cachedApgeSetParams;
                        paramName = _cachedApgeSetParamName!;
                    }
                    else
                    {
                        if (_cachedApgeGetParams == null)
                        {
                            _cachedApgeGetParams = obj.GetMethodParameters(method);
                            _cachedApgeGetParamName = "uiInput";
                            foreach (var prop in _cachedApgeGetParams.Properties.Cast<PropertyData>())
                            {
                                _cachedApgeGetParamName = prop.Name;
                                break;
                            }
                        }
                        inParams = _cachedApgeGetParams;
                        paramName = _cachedApgeGetParamName!;
                    }

                    inParams[paramName] = input;
                    using var outParams = obj.InvokeMethod(method, inParams, null);
                    string outName = "uiOutput";
                    foreach (var prop in outParams.Properties.Cast<PropertyData>())
                    {
                        if (prop.Name != "ReturnValue")
                        {
                            outName = prop.Name;
                            break;
                        }
                    }
                    return Convert.ToUInt64(outParams[outName]);
                }
                catch
                {
                    InvalidateCache();
                    return null;
                }
            }
        }



        public string BacklightTimeoutOwner =>
            IsSoftwareEffectRunning ? "Software" : (_ledTimeoutSeconds == 0 ? "Always On" : "Firmware");

        public void SetLedTimeoutSeconds(int seconds)
        {
            seconds = Math.Max(0, seconds);
            _ledTimeoutSeconds = seconds;
            if (_attachedLightingEngine is { } engine)
                engine.IdleTimeoutSeconds = seconds;
            if (IsSoftwareEffectRunning && seconds > 0)
            {
                // Software effect owns the idle countdown; keep hardware timeout suppressed.
                SuppressHardwareTimeout();
                return;
            }
            _hardwareTimeoutSuppressed = false;
            ApplyHardwareTimeoutSeconds(seconds);
        }

        public void ResetHardwareTimeoutSuppression() => _hardwareTimeoutSuppressed = false;

        internal void SuppressHardwareTimeout()
        {
            if (_hardwareTimeoutSuppressed)
                return;
            _hardwareTimeoutSuppressed = true;
            try
            {
                ApplyHardwareTimeoutSeconds(0);
            }
            catch
            {
                _hardwareTimeoutSuppressed = false;
                throw;
            }
        }

        internal void RestoreHardwareTimeout()
        {
            if (!_hardwareTimeoutSuppressed || IsSoftwareEffectRunning)
                return;
            _hardwareTimeoutSuppressed = false;
            if (_ledTimeoutSeconds is int seconds && seconds > 0)
                ApplyHardwareTimeoutSeconds(seconds);
        }

        private void ApplyHardwareTimeoutSeconds(int seconds)
        {
            ulong val = seconds > 0 ? (((ulong)seconds << 40) | 0x088402ul) : 0x88402ul;
            bool wmiApplied = SendApgeCommand(AcerWmi.ApgeMethods.SetFunction, val).HasValue;
            // Acer's services arm the EC countdown through the EC HID channel; the APGe value alone
            // is stored but never turns off ENE-lit keyboards such as the PHN16-73.
            int brightnessToSend = ResolveTimeoutBrightness();
            bool hidApplied = TrySetEcHidKeyboardTimeout(seconds, brightnessToSend);
            if (!wmiApplied && !hidApplied)
                throw new InvalidOperationException("Acer firmware setting could not be applied.");
            AppLogger.Log($"Keyboard LED backlight timeout: {(seconds > 0 ? $"{seconds}s" : "Always On (Disabled)")}");
        }

        private int ResolveTimeoutBrightness()
        {
            int applied = _appliedKeyboardBrightness;
            if (applied >= 0)
                return Math.Clamp(applied, 0, 100);

            if (TryGetEcHidKeyboardStatus(out var ecStatus) && (ecStatus.Enabled || ecStatus.Brightness > 0))
            {
                int confirmed = Math.Clamp(ecStatus.Brightness, 0, 100);
                _appliedKeyboardBrightness = confirmed;
                _brightness = (byte)confirmed;
                return confirmed;
            }

            return _brightness;
        }

        public void ApplyLightingDevice(string deviceId, DeviceLightingConfig settings)
        {
            try
            {
                if (OemLighting.ApplyAndCheckBuiltInKeyboard(deviceId, settings))
                {
                    LastKeyboardTransport = OemLighting.DescribeActiveKeyboardTransport();
                    LastKeyboardWriteSucceeded = true;
                    RearmKeyboardTimeout(settings.Brightness);
                }
            }
            catch
            {
                LastKeyboardTransport = OemLighting.DescribeActiveKeyboardTransport();
                LastKeyboardWriteSucceeded = false;
                throw;
            }
        }

        /// <summary>
        /// Keyboard lighting writes disarm the EC auto-off countdown. Like AcerLightingService
        /// ("Update keyboard backlight 30s counter"), re-send the timeout with the new brightness.
        /// Software effects own the timeout themselves and write frames continuously, so skip them.
        /// </summary>
        internal void RearmKeyboardTimeout(int brightness)
        {
            int clamped = Math.Clamp(brightness, 0, 100);
            _appliedKeyboardBrightness = clamped;
            _brightness = (byte)clamped;
            if (_ledTimeoutSeconds is not int seconds || IsSoftwareEffectRunning) return;
            TrySetEcHidKeyboardTimeout(seconds, clamped);
        }

        private bool IsSoftwareEffectRunning =>
            _attachedLightingEngine is { IsContinuousEffectSelected: true };

        private bool TrySetEcHidKeyboardTimeout(int seconds, int brightness) =>
            EcHidBacklightWriter is not null
                ? EcHidBacklightWriter(brightness, seconds)
                : _ecHidBacklight.Value.TrySet(brightness, seconds);

        public int GetUsbChargingLevel()
        {
            ulong? status = SendApgeCommand(AcerWmi.ApgeMethods.GetFunction, 0x04ul);
            return DecodeUsbChargingLevel(status);
        }

        internal static int DecodeUsbChargingLevel(ulong? status)
        {
            if (!status.HasValue) return -1;
            // AcerControl.ps1 identifies bit 12 as disabled. Require a recognized
            // response payload as well, so errors/unknown packets cannot mean Off.
            int cutoff = (status.Value & ~0x1000ul) switch
            {
                659200ul => 10,
                1314560ul => 20,
                1969920ul => 30,
                _ => -1
            };
            return cutoff < 0 ? -1 : (status.Value & 0x1000ul) != 0 ? 0 : cutoff;
        }

        internal static ulong EncodeUsbChargingLevel(int percent) => percent switch
        {
            0 => 663300ul, // 0xA1F04
            10 => 659204ul, // 0xA0F04
            20 => 1314564ul, // 0x140F04
            30 => 1969924ul, // 0x1E0F04
            _ => throw new ArgumentOutOfRangeException(nameof(percent))
        };

        public void SetUsbChargingLevel(int percent)
        {
            if (!SendApgeCommand(AcerWmi.ApgeMethods.SetFunction, EncodeUsbChargingLevel(percent)).HasValue)
                throw new InvalidOperationException("USB power-off charging: —.");
            AppLogger.Log($"USB power-off charging cutoff: {percent}%");
        }

        public BatteryHealthControlReading ReadBatteryHealthControlStatus() =>
            ReadBatteryHealthControlStatus(GetBatteryObject);

        internal BatteryHealthControlReading ReadBatteryHealthControlStatus(Func<ManagementObject?> discoverBattery)
        {
            lock (_lock)
            {
                bool isClassPresent = false;
                try
                {
                    var obj = discoverBattery();
                    if (obj == null)
                    {
                        return new(
                            BatteryHealthControlState.Unsupported,
                            RawStatusByte: null,
                            ReturnCode: null,
                            IsWmiClassPresent: false,
                            Detail: "BatteryControl WMI class is not present.");
                    }
                    isClassPresent = true;

                    using var inParams = obj.GetMethodParameters(AcerWmi.BatteryMethods.GetHealthControlStatus);
                    if (inParams is null)
                    {
                        return new(
                            BatteryHealthControlState.Unsupported,
                            RawStatusByte: null,
                            ReturnCode: null,
                            IsWmiClassPresent: true,
                            Detail: "GetBatteryHealthControlStatus WMI method is unavailable.");
                    }

                    inParams["uBatteryNo"] = (byte)1;
                    SetOptionalParameter(inParams, "uFunctionQuery", "uFunctionMask", (byte)1);
                    SetOptionalParameter(inParams, "uReserved", "uReservedIn", new byte[] { 0, 0 });

                    using var outParams = obj.InvokeMethod(AcerWmi.BatteryMethods.GetHealthControlStatus, inParams, null);
                    if (outParams is null)
                    {
                        return new(
                            BatteryHealthControlState.TemporarilyInaccessible,
                            RawStatusByte: null,
                            ReturnCode: null,
                            IsWmiClassPresent: true,
                            Detail: "GetBatteryHealthControlStatus returned no output.");
                    }

                    object? ReadOutput(string name) => outParams.Properties.Cast<PropertyData>()
                        .FirstOrDefault(property => property.Name.Equals(name, StringComparison.OrdinalIgnoreCase))?.Value;

                    return BatteryCalibrationService.DecodeHealthControlStatus(
                        ReadOutput("uFunctionStatus"),
                        ReadOutput("uReturn"),
                        ReadOutput("ReturnValue"),
                        isWmiClassPresent: true,
                        uFunctionList: ReadOutput("uFunctionList"));
                }
                catch (ManagementException ex) when ((!isClassPresent && ex.ErrorCode == ManagementStatus.InvalidClass) ||
                    (isClassPresent && ex.ErrorCode is ManagementStatus.NotFound or ManagementStatus.InvalidMethod or ManagementStatus.MethodNotImplemented))
                {
                    return new(
                        BatteryHealthControlState.Unsupported,
                        RawStatusByte: null,
                        ReturnCode: null,
                        IsWmiClassPresent: isClassPresent,
                        Detail: $"BatteryControl WMI query unsupported ({ex.ErrorCode}).");
                }
                catch (Exception ex) when (ex is ManagementException or System.Runtime.InteropServices.COMException or UnauthorizedAccessException)
                {
                    InvalidateCache();
                    return new(
                        BatteryHealthControlState.TemporarilyInaccessible,
                        RawStatusByte: null,
                        ReturnCode: null,
                        IsWmiClassPresent: true,
                        Detail: $"BatteryControl WMI query failed temporarily (0x{ex.HResult:X8}).");
                }
            }
        }

        internal static (byte BatteryNo, byte FunctionMask, byte FunctionStatus, byte[] ReservedIn) BuildSetBatteryHealthControlArgs(
            byte functionMask,
            byte functionStatus) =>
            (BatteryNo: 1, FunctionMask: functionMask, FunctionStatus: functionStatus, ReservedIn: new byte[] { 0, 0, 0, 0, 0 });

        public bool SetBatteryMode(int mode) =>
            InvokeSetBatteryHealthControl(functionMask: 1, functionStatus: (byte)(mode == 1 ? 1 : 0), "battery mode");

        /// <summary>
        /// Starts (<paramref name="enable"/> = <see langword="true"/>) or cancels (<see langword="false"/>)
        /// firmware Battery Calibration using the verified PredatorSense <c>SetBatteryHealthControl</c>
        /// contract (<c>uBatteryNo = 1</c>, <c>uFunctionMask = 2</c>, <c>uFunctionStatus = 1/0</c>, <c>uReservedIn = byte[5]</c>).
        /// </summary>
        public bool SetBatteryCalibration(bool enable) =>
            InvokeSetBatteryHealthControl(functionMask: 2, functionStatus: (byte)(enable ? 1 : 0), "battery calibration");

        private bool InvokeSetBatteryHealthControl(byte functionMask, byte functionStatus, string operationLabel)
        {
            lock (_lock)
            {
                try
                {
                    var obj = GetBatteryObject();
                    if (obj == null)
                    {
                        AppLogger.Log("WmiController: BatteryControl WMI object is not available.");
                        return false;
                    }

                    var args = BuildSetBatteryHealthControlArgs(functionMask, functionStatus);
                    using var inParams = obj.GetMethodParameters(AcerWmi.BatteryMethods.SetHealthControl);
                    inParams["uBatteryNo"] = args.BatteryNo;
                    inParams["uFunctionMask"] = args.FunctionMask;
                    inParams["uFunctionStatus"] = args.FunctionStatus;
                    inParams["uReservedIn"] = args.ReservedIn;

                    using var outParams = obj.InvokeMethod(AcerWmi.BatteryMethods.SetHealthControl, inParams, null);
                    if (outParams is null)
                        return false;
                    object? ReadOutput(string name) => outParams.Properties.Cast<PropertyData>()
                        .FirstOrDefault(property => property.Name.Equals(name, StringComparison.OrdinalIgnoreCase))?.Value;
                    var firmwareStatus = ReadOutput("uReturn");
                    var returnValue = ReadOutput("ReturnValue");
                    bool applied = IsBatteryModeAccepted(firmwareStatus, returnValue);
                    if (!applied)
                        AppLogger.Log($"WmiController: {operationLabel} rejected (mask={functionMask}, status={functionStatus}, uReturn={firmwareStatus}, ReturnValue={returnValue}).");
                    return applied;
                }
                catch (Exception ex)
                {
                    AppLogger.Log($"WmiController: Failed to set {operationLabel}: {ex.Message}");
                    System.Diagnostics.Debug.WriteLine($"Failed to set {operationLabel}: {ex.Message}");
                    InvalidateCache();
                    return false;
                }
            }
        }

        private static void SetOptionalParameter(ManagementBaseObject inParams, string primaryName, string fallbackName, object value)
        {
            if (inParams.Properties.Cast<PropertyData>().Any(p => p.Name.Equals(primaryName, StringComparison.OrdinalIgnoreCase)))
                inParams[primaryName] = value;
            else
                inParams[fallbackName] = value;
        }

        public bool SetLcdOverdrive(bool enable)
        {
            return new LcdOverdriveControl(SendCommand).Set(enable);
        }

        internal static bool IsBatteryModeAccepted(object? firmwareStatus, object? returnValue) =>
            (firmwareStatus is null or (ushort)0) &&
            (returnValue is true or (uint)0 || (returnValue is null && firmwareStatus is (ushort)0));

        public bool TryGetLcdOverdrive(out bool enabled) =>
            new LcdOverdriveControl(SendCommand).TryGet(out enabled);

        #region Direct Hardware & WMI First Control

        public bool SetFanControl(int mode, int cpuSpeed = 50, int gpuSpeed = 50)
        {
            return SetFanControlWmi(mode, cpuSpeed, gpuSpeed);
        }

        public const int GpuMuxOptimus = 0;
        public const int GpuMuxAuto = 1;
        public const int GpuMuxDiscrete = 2;

        /// <summary>
        /// Stages the Acer hardware display mux via AcerGamingFunction.SetGamingMiscSetting.
        /// Predator Sense GPU_MODE is 0 Optimus, 1 NVIDIA GPU only, 2 Automatic.
        /// The WMI value is that mode plus one in the high byte, with function id 0x02.
        /// PreySense stores Automatic=1 and Discrete=2, so those two are swapped before the call.
        /// Used only for dGPU Only, which then reboots.
        /// </summary>
        public static ulong GpuMuxPayload(int mode)
        {
            mode = Math.Clamp(mode, 0, 2);
            int predatorMode = mode switch
            {
                GpuMuxOptimus => 0,
                GpuMuxAuto => 2,
                _ => 1
            };
            return (ulong)(((predatorMode + 1) << 8) | 0x02);
        }

        public static int? GpuMuxFromFirmware(ulong gmOutput)
        {
            if ((gmOutput & 0xFF) != 0)
                return null;

            return (gmOutput >> 8) switch
            {
                1 => GpuMuxOptimus,
                2 => GpuMuxDiscrete,
                3 => GpuMuxAuto,
                _ => null
            };
        }

        public bool SetGpuMuxMode(int mode)
        {
            ulong payload = GpuMuxPayload(mode);
            var (acpiOk, _) = SendCommand(AcerWmi.GamingMethods.SetMiscSetting, payload);
            if (acpiOk)
            {
                AppLogger.Log($"SetGpuMuxMode: staged hardware GPU mux {mode} via AcerGamingFunction.SetGamingMiscSetting(0x{payload:X}).");
                return true;
            }

            AppLogger.Log("SetGpuMuxMode: ACPI-WMI failed to apply GPU mode.");
            return false;
        }

        /// <summary>
        /// Reads the Acer hardware GPU mux via GetGamingMiscSetting(2).
        /// Firmware byte 1 is Optimus, 2 is NVIDIA GPU only, 3 is Automatic.
        /// </summary>
        public int? GetGpuMuxModeWmi()
        {
            var (success, result) = SendCommand(AcerWmi.GamingMethods.GetMiscSetting, 0x02ul);
            return success ? GpuMuxFromFirmware(result) : null;
        }

        #endregion

        public void Dispose()
        {
            InvalidateCache();
            if (_attachedLightingEngine is { } engine)
            {
                engine.HardwareTimeoutSuppressionChanged -= OnEngineHardwareTimeoutSuppressionChanged;
                _attachedLightingEngine = null;
            }
            if (_enekRgbClient.IsValueCreated)
                EnekRgbClient.Dispose();
            if (_ecHidBacklight.IsValueCreated)
                _ecHidBacklight.Value.Dispose();
            if (_oemLighting.IsValueCreated)
                OemLighting.Dispose();
        }
    }
}
