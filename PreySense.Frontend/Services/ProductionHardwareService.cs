using System;
using System.Collections.Generic;
using System.Drawing;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Battery;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Gpu;
using PreySense.Helpers;
using PreySense.Lighting.Engine;
using PreySense.Mode;
using PreySense.Rgb;

namespace PreySense.Frontend.Services
{
    public sealed class ProductionHardwareService : IHardwareService, ITelemetrySources, IExtendedLightingHardware, IDisposable
    {
        private readonly WmiController _wmi;
        private readonly EtronFanAdapter _etron;
        private readonly CompalFanBoost _romBoost;
        private readonly DirectEcFanBoostController _directEcFanBoost;
        private readonly ZpcFirmwareFanController _zpcFirmwareFans;
        private readonly DiscoveryFirmwareFanController _discoveryFirmwareFans;
        private readonly IFanHardwareAdapter _neo16sAdapter;
        private readonly IFanHardwareAdapter _macanAdapter;
        private readonly IFanHardwareAdapter _compassAdapter;
        private readonly IFanHardwareAdapter _zpcAdapter;
        private readonly IFanHardwareAdapter _discoveryAdapter;
        private PreySenseDriverBackend? _discoveryQualifiedBackend;
        private readonly BatteryPowerReader _batteryPowerReader = new();
        private readonly Lazy<UnifiedLightingEngine> _lightingEngine;
        private readonly Lazy<int?> _memorySpeed = new(ReadMemorySpeed);
        private readonly object _lightingDiscoveryGate = new();
        private Task? _lightingDiscoveryTask;
        private volatile bool _lightingDiscoveryCompleted;
        private volatile bool _lightingDiscoveryStarted;
        private volatile bool _isRgbAvailable;
        private int _kbdTimeoutSeconds;

        public event EventHandler<byte>? PowerModeChanged;
        public event EventHandler? CapabilitiesChanged;

        public byte CurrentPowerMode
        {
            get
            {
                if (_wmi.TryGetPowerProfile(out byte mode))
                    return mode;
                return byte.MaxValue; // Unavailable, never claim a hardware mode.
            }
        }

        private NvidiaGpuControl Gpu => NvidiaGpuControl.Shared;
        internal Func<int?, bool>? DeferNvidiaTelemetry { get; set; }
        public bool TryGetPowerMode(out byte mode) => _wmi.TryGetPowerProfileWmi(out mode);
        public UnifiedLightingEngine LightingEngine => _lightingEngine.Value;
        public WmiController Wmi => _wmi;

        public ProductionHardwareService()
        {
            _wmi = new WmiController();
            _zpcFirmwareFans = new ZpcFirmwareFanController(
                () => PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                _wmi.GetSystemIdentity, _wmi.TryGetPowerProfileWmi, _wmi.BothFansReadBackAuto,
                () => GetPowerSource() == PowerSourceKind.Ac);
            _discoveryFirmwareFans = new DiscoveryFirmwareFanController(
                () => CpuDriverRuntime.Backend, _wmi.GetSystemIdentity,
                _wmi.TryGetPowerProfileWmi, _wmi.BothFansReadBackAuto);
            Func<(bool ok, byte mode)> tryGetPowerModeTuple = () =>
                TryGetPowerMode(out byte mode) ? (true, mode) : (false, (byte)0xFF);
            _neo16sAdapter = new Neo16SMacanFanAdapter(
                FanFamilyId.Neo16S, () => CpuDriverRuntime.Backend, _wmi.GetSystemIdentity, tryGetPowerModeTuple);
            _macanAdapter = new Neo16SMacanFanAdapter(
                FanFamilyId.Macan, () => CpuDriverRuntime.Backend, _wmi.GetSystemIdentity, tryGetPowerModeTuple);
            _compassAdapter = new CompassFanAdapter(
                () => CpuDriverRuntime.Backend, _wmi.GetSystemIdentity, tryGetPowerModeTuple);
            _zpcAdapter = new ZpcFanAdapter(_zpcFirmwareFans);
            _discoveryAdapter = new DiscoveryFanAdapter(
                _discoveryFirmwareFans, tryGetPowerModeTuple, () => _discoveryQualifiedBackend = CpuDriverRuntime.Backend);
            _romBoost = new CompalFanBoost(_wmi);
            _etron = new EtronFanAdapter(() => CpuDriverRuntime.InitializedBackend, _wmi, TryGetPowerMode);
            _directEcFanBoost = new DirectEcFanBoostController(
                () => PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                _wmi);
            _lightingEngine = new Lazy<UnifiedLightingEngine>(() =>
            {
                var engine = new UnifiedLightingEngine(
                    enableScreenCapture: true,
                    keySourceFactory: static () => new PreySenseKeyPressSource(),
                    idleDurationMsProvider: static () => unchecked((uint)Environment.TickCount - KeyboardActivity.LastKeyTick));
                engine.IdleTimeoutSeconds = _kbdTimeoutSeconds;
                _wmi.AttachLightingEngine(engine);
                return engine;
            }, true);
            KeyboardActivity.KeyDown += OnUserKeyDownForLightingIdle;
            KeyboardActivity.BuiltInKeyDownDetails += OnBuiltInKeyDownWithScan;
            // Force attach before any WMI lighting path can lazy-create a second engine.
            _ = LightingEngine;
            // Probe hardwired lighting capabilities asynchronously without blocking startup or instantiating UI.
            _ = EnsureLightingCapabilitiesDiscoveredAsync();
            TelemetryCoordinator.ConfigureMetricSampler(SampleTelemetrySnapshot);
        }

        public PowerSourceKind GetPowerSource() => _wmi.ReadPowerSource();

        private PreySense.Core.Hardware.EcThermalTelemetry? _cycleEcThermal;
        private bool _cycleEcThermalResolved;
        private (int? TemperatureC, ulong? ThrottleReasons, int? TjMaxC, int? EffectiveThermalLimitC) _cyclePackageThermal;
        private bool _cyclePackageThermalResolved;
        private int? _cycleWmiCpuTemp;
        private bool _cycleWmiCpuTempResolved;
        private readonly object _powerInletLock = new();
        private PreySense.Core.Hardware.EcPowerInletTelemetry? _latestPowerInlet;

        internal PreySense.Core.Hardware.EcPowerInletTelemetry? LatestPowerInlet
        {
            get { lock (_powerInletLock) return _latestPowerInlet; }
        }

        internal PreySense.Core.Hardware.EcPowerInletTelemetry? ReadPowerInletTelemetry()
        {
            var next = PreySense.Core.Hardware.EcDiagnosticsReader.TryReadPowerInletTelemetry(
                    PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                    GetSystemModelCached(),
                    out var telemetry)
                && telemetry.Supported
                ? telemetry
                : (PreySense.Core.Hardware.EcPowerInletTelemetry?)null;
            lock (_powerInletLock)
                _latestPowerInlet = next;
            return next;
        }

        private TelemetrySnapshot SampleTelemetrySnapshot(TelemetryMetrics requested, bool fanOnly)
        {
            // One Direct EC thermal pass and one MSR 0x1B1 pass per telemetry cycle, shared by consumers.
            _cycleEcThermal = null;
            _cycleEcThermalResolved = false;
            _cyclePackageThermal = default;
            _cyclePackageThermalResolved = false;
            _cycleWmiCpuTemp = null;
            _cycleWmiCpuTempResolved = false;
            if ((requested & TelemetryMetrics.BatteryPower) != 0)
                _ = ReadPowerInletTelemetry();
            var snapshot = TelemetryCollector.Read(requested, this, fanOnly);

            // NVIDIA remains preferred for GPU °C; overlay EC GTMP only on qualified firmware when
            // NVAPI had no reading and sleep/idle-suppression was not confirmed.
            if ((requested & TelemetryMetrics.GpuTemperature) != 0 &&
                snapshot.GpuTemp is null &&
                snapshot.GpuSensorSupply is not GpuSensorSupply.ConfirmedAsleep and not GpuSensorSupply.IdleSuppressed &&
                IsEcGpuTempTelemetryQualified())
            {
                var gtmp = PreySense.Core.Hardware.EcThermalTelemetrySelection.PreferGpuTemperature(
                    null, GetCycleEcThermal());
                if (gtmp is int ecGpu)
                    snapshot = snapshot with { GpuTemp = ecGpu, GpuInUse = true, GpuSensorSupply = GpuSensorSupply.Measured };
            }

            return snapshot with { NativeFanStage = _cycleEcThermal?.FanStage };
        }

        private PreySense.Core.Hardware.EcThermalTelemetry? GetCycleEcThermal()
        {
            if (_cycleEcThermalResolved)
                return _cycleEcThermal;

            _cycleEcThermalResolved = true;
            if (PreySense.Core.Hardware.EcDiagnosticsReader.TryReadThermalTelemetryEram(
                    PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                    GetSystemModelCached(),
                    out var thermal))
            {
                _cycleEcThermal = thermal;
                System.Threading.Interlocked.Increment(ref TelemetryInstrumentation.EcThermalReadCount);
            }
            return _cycleEcThermal;
        }

        private (int? TemperatureC, ulong? ThrottleReasons, int? TjMaxC, int? EffectiveThermalLimitC) GetCyclePackageThermal()
        {
            if (_cyclePackageThermalResolved)
                return _cyclePackageThermal;

            _cyclePackageThermalResolved = true;
            if (PreySense.Core.Hardware.CpuDriverRuntime.Telemetry is { } telemetry)
                _cyclePackageThermal = telemetry.ReadPackageThermalStatus();
            return _cyclePackageThermal;
        }

        CpuTelemetrySnapshot? ITelemetrySources.ReadCpuUsage() => CpuUsageMonitor.GetSnapshot(aggregateOnly: true);
        int? ITelemetrySources.ReadCpuTemperature() => ReadCpuThermal(true, false).Temperature;

        (int? Temperature, ulong? ThrottleReasons) ITelemetrySources.ReadCpuThermal(bool temperature, bool throttleReasons) =>
            ReadCpuThermal(temperature, throttleReasons);

        private int? GetCycleWmiCpuTemperature()
        {
            if (_cycleWmiCpuTempResolved)
                return _cycleWmiCpuTemp;

            _cycleWmiCpuTempResolved = true;
            int wmiTemp = _wmi.ReadThermalSensors(includeTemperatures: true, readCpuRpm: false, readGpuRpm: false).CpuTemp;
            _cycleWmiCpuTemp = wmiTemp > 0 ? wmiTemp : null;
            return _cycleWmiCpuTemp;
        }

        private (int? Temperature, ulong? ThrottleReasons) ReadCpuThermal(bool temperature, bool throttleReasons)
        {
            var package = GetCyclePackageThermal();
            int? temperatureC = temperature
                ? PreySense.Core.Hardware.EcThermalTelemetrySelection.PreferCpuTemperature(
                    package.TemperatureC is null ? GetCycleEcThermal() : null,
                    package.TemperatureC,
                    GetCycleWmiCpuTemperature)
                : null;
            return (temperatureC, throttleReasons ? package.ThrottleReasons : null);
        }

        float? ITelemetrySources.ReadCpuVoltage() => PreySense.Core.Hardware.CpuDriverRuntime.Telemetry?.ReadCoreVoltageVid();
        float? ITelemetrySources.ReadCpuPower() => PreySense.Core.Hardware.CpuDriverRuntime.Telemetry?.ReadPackagePowerWatts();
        ulong? ITelemetrySources.ReadCpuThrottleReasons() => ReadCpuThermal(false, true).ThrottleReasons;
        int? ITelemetrySources.ReadCpuPackageTjMaxCelsius() => GetCyclePackageThermal().TjMaxC;
        int? ITelemetrySources.ReadCpuEffectiveThermalLimitCelsius() => GetCyclePackageThermal().EffectiveThermalLimitC;
        int? ITelemetrySources.ReadRamSpeed() => _memorySpeed.Value;
        BatteryPowerReading? ITelemetrySources.ReadBatteryPower() => _batteryPowerReader.Read();
        double? ITelemetrySources.ReadBatteryTemperatureC() =>
            PreySense.Core.Hardware.EcDiagnosticsReader.TryReadBatteryTemperatureC(PreySense.Core.Hardware.CpuDriverRuntime.Backend, GetSystemModelCached());
        bool? ITelemetrySources.ReadHybridPowerThrottled() =>
            PreySense.Core.Hardware.EcDiagnosticsReader.TryReadHybridPowerThrottled(PreySense.Core.Hardware.CpuDriverRuntime.Backend, GetSystemModelCached());

        private string? _cachedSystemModel;
        private string GetSystemModelCached()
        {
            if (_cachedSystemModel is not null) return _cachedSystemModel;
            string? identityModel = _wmi.GetSystemIdentity().Model;
            if (!string.IsNullOrWhiteSpace(identityModel))
                return _cachedSystemModel = identityModel;
            return _cachedSystemModel = string.Empty;
        }
        private bool IsEcGpuTempTelemetryQualified() =>
            PreySense.Mode.FanHardwareCapabilities.TryGetVerified(_wmi.GetSystemIdentity())?.EcGpuTempTelemetryQualified == true;

        private int? TryReadFallbackEcGpuTemperature()
        {
            if (PreySense.Core.Hardware.EcDiagnosticsReader.TryReadMacanGpuTemperature(
                    PreySense.Core.Hardware.CpuDriverRuntime.Backend, _wmi.GetSystemIdentity(), out int? macanGtmp))
            {
                return macanGtmp;
            }

            if (IsEcGpuTempTelemetryQualified() &&
                PreySense.Core.Hardware.EcThermalTelemetrySelection.TrySelectQualifiedEcGpuTemperature(
                    ecGpuTempQualified: true,
                    gpuTemperatureOnly: true,
                    GetCycleEcThermal(),
                    out int gtmp))
            {
                return gtmp;
            }

            return null;
        }

        NvidiaGpuControl.Metrics ITelemetrySources.ReadGpu(TelemetryMetrics metrics) =>
            ReadGpuTelemetry(
                metrics,
                TelemetryCoordinator.ActiveDemand,
                () => DeviceHelper.GetDisplayDevicePowerState("VEN_10DE"),
                requested => Gpu.ReadMetrics(requested),
                TryReadFallbackEcGpuTemperature,
                () => Gpu.ReleaseResources());

        internal NvidiaGpuControl.Metrics ReadGpuTelemetry(
            TelemetryMetrics metrics,
            TelemetryDemand activeDemand,
            Func<int?> readDisplayPowerState,
            Func<TelemetryMetrics, NvidiaGpuControl.Metrics> readNativeMetrics,
            Func<int?> readFallbackEcTemperature,
            Action releaseGpuResources)
        {
            // Passive CM_POWER_DATA before NVAPI/NVML: keep ConfirmedAsleep semantics and avoid
            // waking a sleeping (D1–D3) or unknown-state dGPU.
            int? displayPower = readDisplayPowerState();
            if (displayPower != 1)
            {
                releaseGpuResources();
                if ((metrics & TelemetryMetrics.GpuTemperature) != 0 &&
                    readFallbackEcTemperature() is int ecGtmp and > 0)
                {
                    return new NvidiaGpuControl.Metrics(
                        true, ecGtmp, null, null, null, null, null, null,
                        SensorSupply: GpuSensorSupply.EcTemperatureOnly);
                }

                return new NvidiaGpuControl.Metrics(
                    false, null, null, null, null, null, null, null,
                    SensorSupply: displayPower is >= 2 and <= 4
                        ? GpuSensorSupply.ConfirmedAsleep
                        : GpuSensorSupply.Unknown);
            }

            // D0 can persist during automatic display return. Use qualified EC
            // temperature first; preserve essential Software fan telemetry if EC temperature is unavailable.
            bool deferred = DeferNvidiaTelemetry?.Invoke(displayPower) == true;
            if (deferred)
            {
                bool needsGpuTemperature = (metrics & TelemetryMetrics.GpuTemperature) != 0;
                if (needsGpuTemperature && readFallbackEcTemperature() is int ecTemp and > 0)
                {
                    return new NvidiaGpuControl.Metrics(
                        true, ecTemp, null, null, null, null, null, null,
                        SensorSupply: GpuSensorSupply.EcTemperatureOnly);
                }
                if (!needsGpuTemperature || !activeDemand.HasFlag(TelemetryDemand.FanController))
                    return new NvidiaGpuControl.Metrics(false, null, null, null, null, null, null, null,
                        SensorSupply: GpuSensorSupply.Unknown);

                // The GPU is already awake. Do not starve the fan controller of its
                // required sensor or sample unrelated NVIDIA metrics during the transition.
                metrics = TelemetryMetrics.GpuTemperature;
            }

            // Confirmed awake (D0): prefer native NVIDIA GPU temperature, then fall back to EC
            // only if native temperature is unavailable and the GPU is not intentionally idle-suppressed.
            var native = readNativeMetrics(metrics);
            // During display return the EC was already sampled before the native fallback.
            if (!deferred && (metrics & TelemetryMetrics.GpuTemperature) != 0 &&
                native.Temperature is not (> 0 and <= 125) &&
                native.SensorSupply != GpuSensorSupply.IdleSuppressed &&
                readFallbackEcTemperature() is int fallbackGtmp and > 0)
            {
                return native with
                {
                    InUse = true,
                    Temperature = fallbackGtmp,
                    SensorSupply = GpuSensorSupply.EcTemperatureOnly
                };
            }

            return native;
        }

        CpuClockSnapshot ITelemetrySources.ReadCpuClockSnapshot(TelemetryMetrics requested) => ReadDriverClocks(requested);

        private static CpuClockSnapshot ReadDriverClocks(TelemetryMetrics requested)
        {
            bool active = (requested & TelemetryMetrics.CpuClock) != 0;
            bool effective = (requested & TelemetryMetrics.CpuEffectiveClock) != 0;
            if (!active && !effective) return default;
            var sample = PreySense.Core.Hardware.CpuDriverRuntime.Telemetry?.SampleTopologyClocks(includeEffective: effective);
            if (sample is not { } clocks) return default;
            static int? Max(int? a, int? b) => a.HasValue && b.HasValue ? Math.Max(a.Value, b.Value) : a ?? b;
            return new(active ? clocks.PCoreActiveMhz : null, active ? clocks.ECoreActiveMhz : null,
                active ? Max(clocks.PCoreActiveMhz, clocks.ECoreActiveMhz) : null,
                effective ? Max(clocks.PCoreEffectiveMhz, clocks.ECoreEffectiveMhz) : null);
        }

        (int? Performance, int? Efficiency) ITelemetrySources.ReadCpuClocks()
        {
            var clocks = ReadDriverClocks(TelemetryMetrics.CpuClock);
            return (clocks.PerformanceMhz, clocks.EfficiencyMhz);
        }

        (int? ActiveMhz, int? EffectiveMhz) ITelemetrySources.ReadCpuActiveEffectiveClocks()
        {
            var clocks = ReadDriverClocks(TelemetryMetrics.CpuClock | TelemetryMetrics.CpuEffectiveClock);
            return (clocks.ActiveMhz, clocks.EffectiveMhz);
        }

        (int? Pl1Watts, int? Pl2Watts) ITelemetrySources.ReadCpuPowerLimits()
        {
            var backend = PreySense.Core.Hardware.CpuDriverRuntime.Backend;
            var controller = PreySense.Core.Hardware.CpuDriverRuntime.PowerLimits;
            if (backend is null || controller is null)
                return default;

            var msr = controller.ReadMsrPowerLimits();
            var mmio = backend.TryReadMchbar(out ulong mchbar) ? controller.ReadMmioPowerLimits(mchbar) : default;
            return ResolveObservedCpuPowerLimits(msr, mmio);
        }

        internal static (int? Pl1Watts, int? Pl2Watts) ResolveObservedCpuPowerLimits(
            PreySense.Core.Hardware.CpuPowerLimitController.PowerLimitsSnapshot msr,
            PreySense.Core.Hardware.CpuPowerLimitController.MmioPowerLimitsSnapshot mmio)
        {
            // The package evaluates MSR and MMIO limits separately. Display the tighter enabled
            // threshold observed for each limit; platform, electrical and thermal limits are separate.
            static int? Tightest(int first, bool useFirst, int second, bool useSecond)
            {
                int? a = useFirst && first > 0 ? first : null;
                int? b = useSecond && second > 0 ? second : null;
                return a.HasValue && b.HasValue ? Math.Min(a.Value, b.Value) : a ?? b;
            }

            return (Tightest(msr.Pl1Watts, msr.Success && msr.Pl1Enabled, mmio.Pl1Watts, mmio.Success && mmio.Pl1Enabled),
                Tightest(msr.Pl2Watts, msr.Success && msr.Pl2Enabled, mmio.Pl2Watts, mmio.Success && mmio.Pl2Enabled));
        }

        (int? Percent, int? UsedMb) ITelemetrySources.ReadRamUsage()
        {
            var memory = SystemMemoryMonitor.GetMemoryInfo();
            return (memory?.UsedPercent, memory?.UsedMb);
        }

        (int? Cpu, int? Gpu) ITelemetrySources.ReadFanRpms(bool cpu, bool gpu)
        {
            // Prefer coherent Direct EC RPMs; call GetGamingSysInfo only for missing channels.
            var selection = PreySense.Core.Hardware.EcThermalTelemetrySelection.PreferFanRpms(
                GetCycleEcThermal(),
                cpu,
                gpu,
                (needCpu, needGpu) =>
                {
                    System.Threading.Interlocked.Increment(ref TelemetryInstrumentation.WmiFanTelemetryFallbackCount);
                    var fans = _wmi.ReadThermalSensors(
                        includeTemperatures: false,
                        readCpuRpm: needCpu,
                        readGpuRpm: needGpu);
                    return (
                        needCpu && fans.CpuRpm >= 0 ? fans.CpuRpm : null,
                        needGpu && fans.GpuRpm >= 0 ? fans.GpuRpm : null);
                });
            return (selection.CpuRpm, selection.GpuRpm);
        }

        private static int? ReadMemorySpeed()
        {
            try
            {
                using var searcher = new System.Management.ManagementObjectSearcher("SELECT ConfiguredClockSpeed FROM Win32_PhysicalMemory");
                using var results = searcher.Get();
                foreach (System.Management.ManagementObject module in results)
                {
                    using (module)
                        if (module["ConfiguredClockSpeed"] is uint speed && speed > 0) return (int)speed;
                }
            }
            catch (System.Management.ManagementException) { }
            return null;
        }


        public void RefreshGpuAdapter() => NvidiaGpuControl.Shared.RefreshDevice();
        public bool TryRefreshGpuAdapter()
        {
            NvidiaGpuControl.Shared.RefreshDevice();
            return NvidiaGpuControl.Shared.IsValid;
        }
        public bool? ReadNvidiaDisplayDisabled() => DeviceHelper.ReadNvidiaDisplayDisabled();
        public bool HasSingleNvidiaDisplayAdapter() => DeviceHelper.HasSingleNvidiaDisplayAdapter();
        public bool SetNvidiaDisplayEnabled(bool enabled) => DeviceHelper.SetNvidiaDisplayEnabled(enabled);

        public bool SetPowerMode(byte mode) => TrySetConfirmedPowerMode(mode);

        public bool TrySetConfirmedPowerMode(byte mode)
        {
            if (!_wmi.SetPowerMode(mode)) return false;
            long deadline = Environment.TickCount64 + AcerOperatingModeTiming.TransitionMilliseconds;
            do
            {
                if (_wmi.TryGetPowerProfileWmi(out byte confirmed) && confirmed == mode)
                {
                    PowerModeChanged?.Invoke(this, confirmed);
                    return true;
                }
                Thread.Sleep(100);
            }
            while (Environment.TickCount64 < deadline);
            return false;
        }

        public CpuThermalLimitStatus ReadCpuThermalLimit() => CpuDriverRuntime.ReadThermalLimit();

        public CpuThermalLimitResult ApplyCpuThermalLimit(bool enabled, int? targetCelsius, bool persist) =>
            CpuDriverRuntime.ApplyThermalLimit(enabled, targetCelsius, persist);

        public int? GetEffectiveCpuThermalLimitCelsius(int? sampledLimit) =>
            CpuDriverRuntime.InitializedTelemetry?.TryGetCachedEffectiveThermalLimitCelsius();

        internal async Task ReconcileAdvancedCpuTuningAsync()
        {
            try { await CpuDriverRuntime.ReconcileAdvancedCpuTuningAsync().ConfigureAwait(false); }
            catch (Exception ex) { AppLogger.Error($"Advanced CPU tuning failed: {ex}"); }
        }

        public void ReconcileCpuThermalLimit()
        {
            try
            {
                CpuDriverRuntime.ReconcileThermalLimit();
            }
            catch (Exception ex) { AppLogger.Log($"CPU thermal limit reconciliation failed: {ex.Message}"); }
        }

        public bool SetFanMode(byte cpuMode, byte gpuMode)
        {
            if (!_wmi.SetFanControl(cpuMode)) return false;
            if (cpuMode != 0 || !(_etron.IsAvailable || _romBoost.IsAvailable) || _wmi.BothFansReadBackAuto()) return true;
            _wmi.InvalidateFanTargets();
            return false;
        }

        private readonly object _compassEcGate = new();
        private PreySense.Core.Hardware.PreySenseDriverBackend? _cachedCompassBackend;
        private bool? _cachedCompassSupport;
        private string _activeFanBoostTransport = "Inactive";

        public bool SupportsManualFanBoost => _wmi.IsWmiFanBoostSupported;

        public bool SetManualFanBoost(byte cpu, byte gpu)
        {
            if (cpu > 100 || gpu > 100 || !SupportsManualFanBoost) return false;
            _activeFanBoostTransport = "Manual WMI Boost";
            return _wmi.SetFanControlWmi(2, cpu, gpu);
        }

        public bool TryQualifyRomBoost() => _romBoost.TryQualify(CpuDriverRuntime.Backend);
        public CompalFanCurve? GetRomFanCurve(byte mode) => _romBoost.GetCurve(mode);

        public bool IsDirectEcBoostSupported => _etron.IsAvailable || _romBoost.IsAvailable || _directEcFanBoost.IsDirectEcBoostSupported;

        public bool TrySetFactoryBoost(byte mode, int group, byte cpu, byte gpu)
        {
            _activeFanBoostTransport = "Direct EC Boost (ERAM)";
            return _romBoost.IsAvailable ? _romBoost.TrySetBoost(cpu, gpu) : _etron.TrySetBoost(mode, group, cpu, gpu);
        }

        public string ActiveFanBoostTransport => _activeFanBoostTransport;
        public long WmiFanSpeedCallCount => _wmi.WmiFanSpeedCallCount;
        public long DirectEcBoostCallCount => _wmi.DirectEcBoostCallCount;

        public bool SetFanSpeeds(byte cpuPercentage, byte gpuPercentage)
        {
            if (_etron.IsAvailable || _romBoost.IsAvailable) return false;
            bool ok = _directEcFanBoost.SetFanSpeeds(cpuPercentage, gpuPercentage);
            _activeFanBoostTransport = _directEcFanBoost.ActiveTransport;
            return ok;
        }

        public void InvalidateFanTargets() => _wmi.InvalidateFanTargets();
        public FanReferenceIdentity GetFanReferenceIdentity() => _wmi.GetSystemIdentity();
        public bool IsCoolBoostSupported => _wmi.ProbeCoolBoostSupport();
        public bool? GetCoolBoostEnabled() => _wmi.GetCoolBoostEnabled();
        public bool SetCoolBoostEnabled(bool enabled) => _wmi.SetCoolBoostEnabled(enabled);
        public bool IsCompassNativeFanTableSupported
        {
            get
            {
                lock (_compassEcGate)
                {
                    var backend = PreySense.Core.Hardware.CpuDriverRuntime.InitializedBackend;
                    if (backend is null || !backend.IsInitialized)
                    {
                        _cachedCompassSupport = null;
                        _cachedCompassBackend = null;
                        return false;
                    }
                    if (_cachedCompassSupport.HasValue && ReferenceEquals(_cachedCompassBackend, backend))
                        return _cachedCompassSupport.Value;
                    bool supported = PreySense.Mode.CompassFanController.IsSupportedHardware(
                        backend, _wmi.GetSystemIdentity(), out _);
                    _cachedCompassBackend = backend;
                    _cachedCompassSupport = supported;
                    return supported;
                }
            }
        }

        public bool IsNativeFanTableSupported =>
            FanHardwareProfileRegistry.TryResolve(_wmi.GetSystemIdentity())?.Family switch
            {
                FanFamilyId.Etron => false,
                FanFamilyId.Discovery => _discoveryQualifiedBackend is { IsInitialized: true } &&
                    ReferenceEquals(_discoveryQualifiedBackend, CpuDriverRuntime.InitializedBackend),
                _ when _romBoost.IsAvailable => false,
                _ => IsDirectEcBoostSupported || IsCompassNativeFanTableSupported || _wmi.ProbeNativeFanTableSupport()
            };
        public bool IsZpcFirmwareFanTableSupported =>
            FanHardwareProfileRegistry.TryResolve(_wmi.GetSystemIdentity())?.Family == FanFamilyId.Zpc;
        public bool CheckZpcSoftwareTableOwnership() => _zpcFirmwareFans.CheckSoftwareTableOwnership();
        public bool HasOwnedZpcFanTable => _zpcFirmwareFans.HasOwnedTable;
        public bool HasOwnedDiscoveryFanTable => _discoveryFirmwareFans.HasOwnedTable;
        public bool CheckDiscoverySoftwareTableOwnership() => _discoveryFirmwareFans.CheckOwnership();

        public bool TryReadNativeFanStage(out int stage)
        {
            stage = -1;
            if (!PreySense.Core.Hardware.EcDiagnosticsReader.TryReadThermalTelemetryEram(
                    PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                    GetSystemModelCached(),
                    out var thermal) ||
                thermal.FanStage is not int rawStage)
                return false;
            stage = rawStage;
            return true;
        }

        private IFanHardwareAdapter GetFanAdapter(FanFamilyId? family) => family switch
        {
            FanFamilyId.Etron => _etron,
            FanFamilyId.Discovery => _discoveryAdapter,
            FanFamilyId.Zpc => _zpcAdapter,
            FanFamilyId.Compass => _compassAdapter,
            FanFamilyId.Macan => _macanAdapter,
            _ => _neo16sAdapter
        };

        public bool TryApplyNativeEcFanTable(byte wmiMode, ReadOnlySpan<byte> table132, out string detail) =>
            GetFanAdapter(FanHardwareProfileRegistry.TryResolve(_wmi.GetSystemIdentity())?.Family)
                .TryApplyTable(wmiMode, table132, out detail);

        public bool TryRestoreNativeEcFactoryTable(byte wmiMode, int variantBit, out string detail)
        {
            var family = FanHardwareProfileRegistry.TryResolve(_wmi.GetSystemIdentity())?.Family;
            if (family != FanFamilyId.Discovery && _discoveryFirmwareFans.HasOwnedTable)
                family = FanFamilyId.Discovery;
            return GetFanAdapter(family).TryRestoreFactoryTable(wmiMode, variantBit, out detail);
        }

        public bool TryVerifyNativeEcFactoryTable(int variantBit, out string detail)
        {
            var family = FanHardwareProfileRegistry.TryResolve(_wmi.GetSystemIdentity())?.Family;
            byte activeMode = TryGetPowerMode(out byte m) ? m : (byte)0xFF;
            return GetFanAdapter(family).TryVerifyFactoryTable(activeMode, variantBit, out detail);
        }

        public bool TryReadLiveEcFanTable(byte wmiMode, int variantBit, out PreySense.Mode.FactoryFanTable? table, out string? sourceDetail) =>
            GetFanAdapter(FanHardwareProfileRegistry.TryResolve(_wmi.GetSystemIdentity())?.Family)
                .TryReadLiveFactoryTable(wmiMode, variantBit, out table, out sourceDetail);

        public bool VerifyOwnedNativeFanTableAfterResume(byte wmiMode, int variantBit, ReadOnlySpan<byte> expectedOwnedTable132) =>
            GetFanAdapter(FanHardwareProfileRegistry.TryResolve(_wmi.GetSystemIdentity())?.Family)
                .VerifyOwnedTableAfterResume(wmiMode, variantBit, expectedOwnedTable132);

        public bool TryReadEcFanTableVariant(out int variantBit, out string? sourceDetail)
        {
            variantBit = 0;
            sourceDetail = null;
            var backend = PreySense.Core.Hardware.CpuDriverRuntime.Backend;
            if (backend is null || !backend.IsInitialized)
                return false;
            if (FanHardwareProfileRegistry.TryResolve(_wmi.GetSystemIdentity())?.Family == FanFamilyId.Etron)
                return _etron.TryQualify(out variantBit, out sourceDetail);
            if (DiscoveryFanReference.Matches(_wmi.GetSystemIdentity()))
            {
                if (TryGetPowerMode(out byte mode) && _discoveryFirmwareFans.TryGetFactory(mode, out var factory) && factory is not null)
                {
                    variantBit = factory.VariantBit;
                    _discoveryQualifiedBackend = backend;
                    sourceDetail = $"Discovery factory-qualified cooling group {variantBit}.";
                    return true;
                }
                sourceDetail = "Discovery factory qualification unavailable.";
                return false;
            }
            if (MacanFanReference.Matches(_wmi.GetSystemIdentity()))
                return MacanFanReference.TryReadCoolingGroup(backend, out variantBit, out sourceDetail);
            if (!backend.TryReadIteEcXramByte(0x054E, out byte raw, out string detail))
            {
                sourceDetail = detail;
                return false;
            }
            variantBit = raw & 0x01;
            sourceDetail = detail;
            return true;
        }

        public int GetBatteryChargeLimit()
        {
            return BatteryControl.GetBatteryLimit();
        }

        public bool SetBatteryChargeLimit(int limitMode)
        {
            return BatteryControl.SetBatteryLimit(_wmi, limitMode);
        }

        public BatteryHealthControlReading ReadBatteryHealthControlStatus() =>
            _wmi.ReadBatteryHealthControlStatus();

        public BatteryCalibrationCapability GetBatteryCalibrationCapability()
        {
            var reading = ReadBatteryHealthControlStatus();
            return BatteryCalibrationService.EvaluateCapability(reading, reading.IsCalibrationSupported);
        }

        public BatteryCalibrationStartResult StartBatteryCalibration(BatteryPowerReading? powerReading)
        {
            var initial = ReadBatteryHealthControlStatus();
            return BatteryCalibrationService.TryStartCalibration(
                ReadBatteryHealthControlStatus,
                powerReading,
                () => _wmi.SetBatteryCalibration(true),
                isCalibrationWriteQualified: initial.IsCalibrationSupported,
                onStarted: () => BatteryCalibrationService.RecordCalibrationStarted());
        }

        public BatteryCalibrationStartResult StopBatteryCalibration()
        {
            return BatteryCalibrationService.TryStopCalibration(
                ReadBatteryHealthControlStatus,
                () => _wmi.SetBatteryCalibration(false),
                onStopped: () => BatteryCalibrationService.HandleCalibrationCancelled());
        }

        public int? GetGpuMuxMode()
        {
            return _wmi.GetGpuMuxModeWmi();
        }

        public bool SetGpuMuxMode(int muxMode)
        {
            return _wmi.SetGpuMuxMode(muxMode);
        }

        public bool IsBiosDiscreteGpuActive
        {
            get
            {
                // BIOS dGPU only keeps the iGPU device node, but Windows reports it Off Line.
                return DeviceHelper.IsDiscreteGpuOnlyDisplay();
            }
        }

        public bool IsDdsAvailable => NvidiaDdsService.Instance.IsAvailable;
        public bool IsNvidiaGpuAwake() => GetNvidiaDisplayPowerState() == 1;
        public int? GetNvidiaDisplayPowerState() => DeviceHelper.GetDisplayDevicePowerState("VEN_10DE");
        public bool IsDdsSupported() => NvidiaDdsService.Instance.IsDdsSupported();
        public DdsStatus? GetDdsStatus() => NvidiaDdsService.Instance.GetStatus();
        public bool HasDdsBlockers() => NvidiaDdsService.Instance.HasBlockingApps();
        public (bool Success, string Message) SetDdsMode(DdsDisplayMode mode) => NvidiaDdsService.Instance.SetMode(mode);

        public IReadOnlyList<byte> GetSupportedPowerModes() => _wmi.GetSupportedPowerModes();
        public bool IsPowerModeSupported(byte mode) => _wmi.GetSupportedPowerModes().Contains(mode);

        public CapabilitySupportState KeyboardLightingCapabilityState
        {
            get
            {
                if (_lightingDiscoveryCompleted)
                    return _isRgbAvailable ? CapabilitySupportState.Supported : CapabilitySupportState.Unsupported;
                return _lightingDiscoveryStarted ? CapabilitySupportState.Detecting : CapabilitySupportState.Unknown;
            }
        }

        public IReadOnlyList<LightingDeviceInfo> CachedLightingDevices => _wmi.OemLighting.CachedDevices;

        public Task EnsureLightingCapabilitiesDiscoveredAsync(CancellationToken cancellationToken = default)
        {
            Task discoveryTask;
            lock (_lightingDiscoveryGate)
            {
                if (_lightingDiscoveryCompleted)
                    return Task.CompletedTask;

                _lightingDiscoveryStarted = true;
                _lightingDiscoveryTask ??= Task.Run(() =>
                {
                    try
                    {
                        _ = _wmi.OemLighting.Discover();
                        _isRgbAvailable = _wmi.IsEnekRgbAvailable || _wmi.OemLighting.HasCachedKeyboard;
                        SyncLightingEngineSinks();
                    }
                    finally
                    {
                        _lightingDiscoveryCompleted = true;
                        CapabilitiesChanged?.Invoke(this, EventArgs.Empty);
                    }
                });
                discoveryTask = _lightingDiscoveryTask;
            }

            return cancellationToken.CanBeCanceled ? discoveryTask.WaitAsync(cancellationToken) : discoveryTask;
        }

        internal void SyncLightingEngineSinks()
        {
            if (_disposed) return;
            var sinks = _wmi.CreateLightingSinks();
            var engine = LightingEngine;
            engine.ReplaceSinks(sinks);
            SyncAuxiliarySinkConfigs(PreySense.Core.Configuration.ConfigurationService.Instance.GetLightingSettings());
        }

        internal void SetAuxiliarySinkExternal(string deviceId)
        {
            if (_disposed || !_lightingEngine.IsValueCreated) return;
            LightingEngine.SetSinkConfig(deviceId, new LightingSinkConfig { SyncMode = LightingSinkSyncMode.External });
        }

        internal void SyncAuxiliarySinkConfigs(
            PreySense.Core.Configuration.LightingConfig lighting,
            PreySense.Core.Configuration.KeyboardLightingConfig? keyboardOverride = null)
        {
            var effectiveKeyboard = keyboardOverride ?? lighting.Keyboard;
            bool anyIndependentSoftware = lighting.Devices.Values.Any(d =>
                d.Enabled && !d.SyncWithKeyboard && !string.IsNullOrWhiteSpace(d.SoftwareEffectId)
                && PreySense.Lighting.Effects.Find(d.SoftwareEffectId) is not null);
            if (!_lightingEngine.IsValueCreated && !anyIndependentSoftware) return;

            var engine = LightingEngine;
            if (engine.Sinks.Count == 0 && anyIndependentSoftware)
                engine.ReplaceSinks(_wmi.CreateLightingSinks());

            bool keyboardEnabled = effectiveKeyboard.Enabled;
            bool keyboardSoftware = keyboardEnabled
                && ViewModels.MainViewModel.IsSoftwareEffectTag(effectiveKeyboard.EffectTag);
            bool coverEnabled = keyboardEnabled && (lighting.Cover.Mode == 4
                ? lighting.ModeBrightness > 0
                : (lighting.Cover.Mode != 0 && lighting.Cover.Enabled));
            bool coverSync = coverEnabled && lighting.Cover.SyncWithKeyboard;

            bool needEngineRunning = keyboardSoftware;
            foreach (var sink in engine.Sinks)
            {
                if (sink.Kind is LightingSinkKind.PerKeyKeyboard or LightingSinkKind.ZoneKeyboard)
                {
                    var kbMode = !keyboardEnabled
                        ? LightingSinkSyncMode.Off
                        : keyboardSoftware
                            ? LightingSinkSyncMode.SyncWithKeyboard
                            : LightingSinkSyncMode.External;
                    engine.SetSinkConfig(sink.DeviceId, new LightingSinkConfig { SyncMode = kbMode });
                    continue;
                }

                if (sink.Kind == LightingSinkKind.LightBar
                    && lighting.Devices.TryGetValue(sink.DeviceId, out var lDev))
                {
                    if (lDev.Enabled && !lDev.SyncWithKeyboard
                        && !string.IsNullOrWhiteSpace(lDev.SoftwareEffectId)
                        && PreySense.Lighting.Effects.Find(lDev.SoftwareEffectId) is { } barEffect)
                    {
                        needEngineRunning = true;
                        var existingCfg = engine.GetSinkConfig(sink.DeviceId);
                        var effectInstance = existingCfg.SyncMode == LightingSinkSyncMode.IndependentSoftwareEffect
                            && existingCfg.SoftwareEffect is { } curFx
                            && string.Equals(curFx.Id, barEffect.Id, StringComparison.OrdinalIgnoreCase)
                            ? curFx
                            : (PreySense.Lighting.Effects.CreateCopy(barEffect) ?? barEffect);
                        double speedMultiplier = Math.Clamp(0.2 + (Math.Clamp(lDev.Speed, 0, 100) / 100.0) * 2.8, 0.1, 4.0);
                        var fxSettings = new PreySense.Lighting.EffectSettings
                        {
                            Color = ParseEngineRgb(lDev.ColorHex, PreySense.Lighting.Rgb.PredatorTeal),
                            Color2 = ParseEngineRgb(lDev.SecondaryColorHex, new(255, 0, 128)),
                            Color3 = ParseEngineRgb(lDev.ThirdColorHex, new(140, 0, 255)),
                            Color4 = ParseEngineRgb(lDev.FourthColorHex, new(0, 255, 60)),
                            Speed = speedMultiplier,
                            AutoColor = lDev.AutoColor,
                            ZoneCount = Math.Clamp(sink.LedCount, 1, 16),
                        };
                        engine.SetSinkConfig(sink.DeviceId, new LightingSinkConfig
                        {
                            SyncMode = LightingSinkSyncMode.IndependentSoftwareEffect,
                            BrightnessPercent = Math.Clamp(lDev.Brightness, 0, 100),
                            SoftwareEffect = effectInstance,
                            SoftwareEffectSettings = fxSettings,
                        });
                        continue;
                    }

                    bool barSync = lDev.Enabled && lDev.SyncWithKeyboard && keyboardEnabled && keyboardSoftware;
                    engine.SetSinkConfig(sink.DeviceId, new LightingSinkConfig
                    {
                        SyncMode = barSync ? LightingSinkSyncMode.SyncWithKeyboard : LightingSinkSyncMode.External
                    });
                    continue;
                }

                bool isLegacyOrHidCover = string.Equals(sink.DeviceId, "legacy-cover-logo", StringComparison.Ordinal)
                    || sink.DeviceId.EndsWith("-83", StringComparison.OrdinalIgnoreCase);
                bool sync = keyboardEnabled && keyboardSoftware && (sink.Kind switch
                {
                    LightingSinkKind.CoverLogo => (isLegacyOrHidCover && coverSync)
                        || (lighting.Devices.TryGetValue(sink.DeviceId, out var cDev) && cDev.Enabled && cDev.SyncWithKeyboard),
                    LightingSinkKind.ModeKey => lighting.Devices.TryGetValue(sink.DeviceId, out var mDev) && mDev.Enabled && mDev.SyncWithKeyboard,
                    _ => false,
                });
                engine.SetSinkConfig(sink.DeviceId, new LightingSinkConfig
                {
                    SyncMode = sync ? LightingSinkSyncMode.SyncWithKeyboard : LightingSinkSyncMode.External
                });
            }

            if (needEngineRunning)
                engine.Start();
            else if (engine.IsRunning && !engine.HasIndependentSoftwareSinks && !keyboardSoftware)
                engine.Stop();
        }

        private static PreySense.Lighting.Rgb ParseEngineRgb(string? hex, PreySense.Lighting.Rgb fallback) =>
            PreySense.Lighting.Rgb.TryParse(hex, out var parsed) ? parsed : fallback;

        private void StopKeyboardEngineSinks()
        {
            if (!_lightingEngine.IsValueCreated) return;
            var engine = LightingEngine;
            foreach (var sink in engine.Sinks)
            {
                if (sink.Kind is LightingSinkKind.PerKeyKeyboard or LightingSinkKind.ZoneKeyboard
                    || engine.GetSinkConfig(sink.DeviceId).SyncMode == LightingSinkSyncMode.SyncWithKeyboard)
                {
                    engine.SetSinkConfig(sink.DeviceId, new LightingSinkConfig { SyncMode = LightingSinkSyncMode.External });
                }
            }
            if (!engine.HasIndependentSoftwareSinks)
                engine.Stop();
        }

        private void OnUserKeyDownForLightingIdle()
        {
            if (_lightingEngine.IsValueCreated)
                _lightingEngine.Value.WakeFromInput();
        }

        private void OnBuiltInKeyDownWithScan(uint scanCode, bool extended, uint vkCode)
        {
            if (!_lightingEngine.IsValueCreated) return;
            WakeLightingWithKey(_lightingEngine.Value, scanCode, extended, vkCode);
        }

        internal static void WakeLightingWithKey(UnifiedLightingEngine engine, uint scanCode, bool extended, uint vkCode)
        {
            if (engine.TryWakeFromInput()
                && engine.NeedsKeys
                && PreySense.Lighting.Layout.ScanCodes.CellFor((int)scanCode, extended, vkCode) is int cell)
            {
                engine.NotifyKeyPress(cell);
            }
        }

        public bool IsRgbAvailable => _lightingDiscoveryCompleted ? _isRgbAvailable : (_wmi.IsEnekRgbAvailable || _wmi.OemLighting.HasKeyboard);
        public bool RequiresDisplayWakeLightingRecovery => _wmi.OemLighting.RequiresDisplayWakeRecovery;
        public System.Collections.Generic.IReadOnlyList<LightingDeviceInfo> DiscoverLightingDevices(bool refresh = false) =>
            _wmi.OemLighting.Discover(refresh: refresh);
        public int? TryGetLightingDeviceBrightness(string deviceId) =>
            _wmi.OemLighting.TryGetDeviceBrightness(deviceId);
        public void ApplyLightingDevice(string deviceId, PreySense.Core.Configuration.DeviceLightingConfig settings)
        {
            if (_wmi.OemLighting.Discover().Any(d => d.Id == deviceId && d.Kind == "Keyboard") && _lightingEngine.IsValueCreated)
                StopKeyboardEngineSinks();
            // The view model already resolved the shared palette for the confirmed mode.
            // Reading firmware again here can return the previous mode during a transition.
            _wmi.ApplyLightingDevice(deviceId, settings);
        }

        public void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4) =>
            SetRgbAllZones(z1, z2, z3, z4, _wmi.Brightness);

        public void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4, byte brightness)
        {
            StopKeyboardEngineSinks();
            _wmi.SetZoneColors([z1, z2, z3, z4], brightness);
        }

        public void SetRgbHardwareEffect(int mode, byte r, byte g, byte b, byte brightness, byte speed, byte direction)
        {
            StopKeyboardEngineSinks();
            _wmi.SetRgbMode(mode, r, g, b, brightness, speed, direction);
        }

        public bool IsCoverLightingAvailable => _wmi.IsCoverLogoHidAvailable;
        public void SetCoverLogoLighting(int mode, Color color, byte brightness, byte speed, bool enabled = true)
        {
            _wmi.SetLogoLighting(mode, color.R, color.G, color.B, brightness, speed, enabled);
        }

        // WMI / platform system controls
        public bool TryGetLcdOverdrive(out bool enabled) => _wmi.TryGetLcdOverdrive(out enabled);
        public bool SetLcdOverdrive(bool enable)
        {
            return _wmi.SetLcdOverdrive(enable);
        }

        public string BacklightTimeoutOwner =>
            _kbdTimeoutSeconds <= 0
                ? "Always On"
                : (_lightingEngine.IsValueCreated && LightingEngine.IsContinuousEffectSelected ? "Software" : "Firmware");

        public void SetKbdBacklightTimeoutSeconds(int seconds)
        {
            _kbdTimeoutSeconds = Math.Max(0, seconds);
            if (_lightingEngine.IsValueCreated)
                LightingEngine.IdleTimeoutSeconds = _kbdTimeoutSeconds;
            _wmi.SetLedTimeoutSeconds(_kbdTimeoutSeconds);
        }

        public bool TryGetKeyboardBacklightStatus(out PreySense.Core.Hardware.AcerEcHidBacklight.Status status) =>
            _wmi.TryGetEcHidKeyboardStatus(out status);

        public void NoteKeyboardBrightness(byte brightness) => _wmi.NoteBrightness(brightness);

        public int GetUsbChargingLevel() => _wmi.GetUsbChargingLevel();
        public void SetUsbChargingLevel(int percent) => _wmi.SetUsbChargingLevel(percent);

        public int GetDisplayRefreshRate() => DisplayManager.GetCurrentRefreshRate();
        public bool SetDisplayRefreshRate(int hz) => DisplayManager.SetRefreshRate(hz);
        public System.Collections.Generic.List<int> GetSupportedRefreshRates() => DisplayManager.GetSupportedRefreshRates();




        public void ReleaseGpuResources() => NvidiaGpuControl.Shared.ReleaseResources();

        private volatile bool _disposed;

        public void Dispose()
        {
            _disposed = true;
            KeyboardActivity.KeyDown -= OnUserKeyDownForLightingIdle;
            KeyboardActivity.BuiltInKeyDownDetails -= OnBuiltInKeyDownWithScan;
            if (_lightingEngine.IsValueCreated)
                _lightingEngine.Value.Dispose();
            _batteryPowerReader.Dispose();
            _wmi.Dispose();
            TelemetryCoordinator.Reset();
            GC.SuppressFinalize(this);
        }
    }
}
