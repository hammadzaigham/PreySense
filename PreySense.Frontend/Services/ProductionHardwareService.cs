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
using PreySense.Mode;
using PreySense.Rgb;

namespace PreySense.Frontend.Services
{
    public sealed class ProductionHardwareService : IHardwareService, ITelemetrySources, IExtendedLightingHardware, IDisposable
    {
        private readonly WmiController _wmi;
        private readonly DirectEcFanBoostController _directEcFanBoost;
        private readonly ZpcFirmwareFanController _zpcFirmwareFans;
        private readonly DiscoveryFirmwareFanController _discoveryFirmwareFans;
        private PreySenseDriverBackend? _discoveryQualifiedBackend;
        private readonly BatteryPowerReader _batteryPowerReader = new();
        private readonly Lazy<CustomLightingEffectsEngine> _lightingEngine;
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
        public bool TryGetPowerMode(out byte mode) => _wmi.TryGetPowerProfileWmi(out mode);
        public CustomLightingEffectsEngine LightingEngine => _lightingEngine.Value;
        public WmiController Wmi => _wmi;

        public ProductionHardwareService()
        {
            _wmi = new WmiController();
            _zpcFirmwareFans = new ZpcFirmwareFanController(
                () => PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                _wmi.GetSystemIdentity, _wmi.TryGetPowerProfileWmi, _wmi.BothFansReadBackAuto);
            _discoveryFirmwareFans = new DiscoveryFirmwareFanController(
                () => CpuDriverRuntime.Backend, _wmi.GetSystemIdentity,
                _wmi.TryGetPowerProfileWmi, _wmi.BothFansReadBackAuto);
            _directEcFanBoost = new DirectEcFanBoostController(
                () => PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                _wmi);
            _lightingEngine = new Lazy<CustomLightingEffectsEngine>(() =>
            {
                var engine = new CustomLightingEffectsEngine(_wmi);
                engine.SetIdleTimeoutSeconds(_kbdTimeoutSeconds);
                _wmi.AttachLightingEngine(engine);
                return engine;
            }, true);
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
        private PreySense.Core.Hardware.EcPowerInletTelemetry? _latestPowerInlet;

        internal PreySense.Core.Hardware.EcPowerInletTelemetry? LatestPowerInlet => _latestPowerInlet;
        internal PreySense.Core.Hardware.EcPowerInletTelemetry? ReadPowerInletTelemetry()
        {
            var next = PreySense.Core.Hardware.EcDiagnosticsReader.TryReadPowerInletTelemetry(
                    PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                    GetSystemModelCached(),
                    out var telemetry)
                && telemetry.Supported
                ? telemetry
                : (PreySense.Core.Hardware.EcPowerInletTelemetry?)null;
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

        private (int? Temperature, ulong? ThrottleReasons) ReadCpuThermal(bool temperature, bool throttleReasons)
        {
            var package = GetCyclePackageThermal();
            int? temperatureC = temperature
                ? package.TemperatureC ?? GetCycleEcThermal()?.CpuTempC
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

        NvidiaGpuControl.Metrics ITelemetrySources.ReadGpu(TelemetryMetrics metrics)
        {
            // Passive CM_POWER_DATA before NVAPI/NVML: keep ConfirmedAsleep semantics and avoid
            // waking a sleeping (D1–D3) or unknown-state dGPU.
            int? displayPower = DeviceHelper.GetDisplayDevicePowerState("VEN_10DE");
            if (displayPower != 1)
            {
                Gpu.ReleaseResources();
                if ((metrics & TelemetryMetrics.GpuTemperature) != 0 &&
                    TryReadFallbackEcGpuTemperature() is int ecGtmp and > 0)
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

            // Confirmed awake (D0): prefer native NVIDIA GPU temperature, then fall back to EC
            // only if native temperature is unavailable and the GPU is not intentionally idle-suppressed.
            var native = Gpu.ReadMetrics(metrics);
            if ((metrics & TelemetryMetrics.GpuTemperature) != 0 &&
                native.Temperature is not (> 0 and <= 125) &&
                native.SensorSupply != GpuSensorSupply.IdleSuppressed &&
                TryReadFallbackEcGpuTemperature() is int fallbackGtmp and > 0)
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

        public bool SetPowerMode(byte mode)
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

        public bool SetFanMode(byte cpuMode, byte gpuMode)
        {
            return _wmi.SetFanControl(cpuMode);
        }

        private readonly object _compassEcGate = new();
        private PreySense.Core.Hardware.PreySenseDriverBackend? _cachedCompassBackend;
        private bool? _cachedCompassSupport;
        private string _activeFanBoostTransport = "WMI Boost";

        public bool IsDirectEcBoostSupported => _directEcFanBoost.IsDirectEcBoostSupported;

        public string ActiveFanBoostTransport => _activeFanBoostTransport;
        public long WmiFanSpeedCallCount => _wmi.WmiFanSpeedCallCount;
        public long DirectEcBoostCallCount => _wmi.DirectEcBoostCallCount;

        public bool IsWmiFanBoostSupported => _wmi.IsWmiFanBoostSupported;

        public bool SetWmiFanBoost(byte cpu, byte gpu)
        {
            if (!IsWmiFanBoostSupported) return false;
            _activeFanBoostTransport = "WMI Boost";
            return _wmi.SetFanControl(2, cpu, gpu);
        }

        public bool SetFanSpeeds(byte cpuPercentage, byte gpuPercentage)
        {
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
                    _cachedCompassSupport = supported ? true : null;
                    return supported;
                }
            }
        }

        public bool IsNativeFanTableSupported =>
            FanHardwareProfileRegistry.TryResolve(_wmi.GetSystemIdentity())?.Family == FanFamilyId.Discovery
                ? _discoveryQualifiedBackend is { IsInitialized: true } && ReferenceEquals(_discoveryQualifiedBackend, CpuDriverRuntime.InitializedBackend)
                : IsDirectEcBoostSupported || IsCompassNativeFanTableSupported || _wmi.ProbeNativeFanTableSupport();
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

        public bool TryApplyNativeEcFanTable(byte wmiMode, ReadOnlySpan<byte> table132, out string detail)
        {
            var identity = _wmi.GetSystemIdentity();
            switch (FanHardwareProfileRegistry.TryResolve(identity)?.Family)
            {
                case FanFamilyId.Discovery:
                    return _discoveryFirmwareFans.TryApply(wmiMode, table132, out detail);
                case FanFamilyId.Zpc:
                    return _zpcFirmwareFans.TryApply(wmiMode, table132.ToArray(), out detail);
                case FanFamilyId.Compass:
                {
                    bool ok = PreySense.Mode.CompassFanController.TryApplyTable(
                        PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                        identity,
                        wmiMode,
                        table132,
                        out var result);
                    detail = result.Detail;
                    return ok;
                }
            }
            byte? expectedFanm = wmiMode switch { 5 => (byte)0, 4 => (byte)1, 1 => (byte)2, 0 => (byte)3, 6 => (byte)4, _ => null };
            if (expectedFanm is not byte fanm)
            {
                detail = $"Unsupported WMI mode 0x{wmiMode:X2} for native EC fan table.";
                return false;
            }
            return PreySense.Mode.NativeEcFanTableController.TryApplyNativeTable(
                PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                identity,
                fanm,
                table132,
                out detail);
        }

        public bool TryRestoreNativeEcFactoryTable(byte wmiMode, int variantBit, out string detail)
        {
            var identity = _wmi.GetSystemIdentity();
            var family = FanHardwareProfileRegistry.TryResolve(identity)?.Family;
            if (family == FanFamilyId.Discovery || _discoveryFirmwareFans.HasOwnedTable)
                return _discoveryFirmwareFans.TryRestore(out detail);
            if (family == FanFamilyId.Zpc)
                return _zpcFirmwareFans.TryRestore(out detail);
            if (family == FanFamilyId.Compass)
            {
                bool ok = PreySense.Mode.CompassFanController.TryRestoreFactoryTable(
                    PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                    identity,
                    wmiMode,
                    out var result);
                detail = result.Detail;
                return ok;
            }
            return PreySense.Mode.NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(
                PreySense.Core.Hardware.CpuDriverRuntime.Backend,
                identity,
                variantBit,
                out detail);
        }

        public bool TryVerifyNativeEcFactoryTable(int variantBit, out string detail)
        {
            var identity = _wmi.GetSystemIdentity();
            var backend = PreySense.Core.Hardware.CpuDriverRuntime.Backend;
            var family = FanHardwareProfileRegistry.TryResolve(identity)?.Family;
            if (family == FanFamilyId.Discovery)
            {
                bool ok = !_discoveryFirmwareFans.HasOwnedTable && TryGetPowerMode(out byte discoveryMode) &&
                    _discoveryFirmwareFans.TryGetFactory(discoveryMode, out _);
                detail = ok ? "Discovery factory table verified." : "Discovery factory table unverified.";
                return ok;
            }
            if (family == FanFamilyId.Compass)
            {
                detail = "Could not confirm the current Compass fan mode.";
                if (!TryGetPowerMode(out byte mode) ||
                    !CompassFanController.IsSupportedHardware(backend, identity, out detail) ||
                    !CompassFanController.TryReadCoherentSnapshot(backend!, mode, out var current, out detail))
                    return false;
                byte[] expected = CompassFanTableCompiler.Compile(CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(mode)]);
                bool matched = current is not null && current.Table132.AsSpan(0, expected.Length).SequenceEqual(expected);
                detail = matched ? "Compass factory table verified." : "Compass factory table did not match.";
                return matched;
            }
            return PreySense.Mode.NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(
                backend,
                identity,
                variantBit,
                out detail,
                allowWrite: false);
        }

        public bool TryReadLiveEcFanTable(byte wmiMode, int variantBit, out PreySense.Mode.FactoryFanTable? table, out string? sourceDetail)
        {
            table = null;
            sourceDetail = null;
            var backend = PreySense.Core.Hardware.CpuDriverRuntime.Backend;
            if (backend is null || !backend.IsInitialized)
                return false;

            var identity = _wmi.GetSystemIdentity();
            switch (FanHardwareProfileRegistry.TryResolve(identity)?.Family)
            {
                case FanFamilyId.Discovery:
                {
                    bool ok = _discoveryFirmwareFans.TryGetFactory(wmiMode, out table);
                    if (ok) _discoveryQualifiedBackend = backend;
                    sourceDetail = ok ? "Coherent Discovery native factory/owned table." : "Discovery native table did not qualify.";
                    return ok;
                }
                case FanFamilyId.Zpc:
                    return TryReadZpcFactoryCapture(wmiMode, backend, out table, out sourceDetail);
                case FanFamilyId.Compass:
                {
                    if (!PreySense.Mode.CompassFanController.TryReadCoherentSnapshot(backend, wmiMode, out var snap, out sourceDetail) ||
                        snap is null)
                        return false;
                    if (!PreySense.Mode.CompassFanReference.TryDecodeSnapshot(snap.Table132, out var decoded, out string? decodeError))
                    {
                        sourceDetail = decodeError;
                        return false;
                    }
                    table = PreySense.Mode.FactoryFanReference.CreateCompassTable(wmiMode, decoded);
                    sourceDetail = "Direct EC XRAM 0x0800..0x086D (ZGRJ)";
                    return true;
                }
            }

            int? expectedEcMode = wmiMode switch
            {
                5 => 0,
                4 => 1,
                1 => 2,
                0 => 3,
                6 => 4,
                _ => null
            };
            if (expectedEcMode is null)
                return false;

            byte[] first = new byte[132];
            byte[] second = new byte[132];
            for (int attempt = 0; attempt < 3; attempt++)
            {
                if (!TryGetPowerMode(out byte modeBefore) || modeBefore != wmiMode)
                {
                    sourceDetail = $"WMI mode mismatch before read (requested=0x{wmiMode:X2}).";
                    return false;
                }
                if (!backend.TryReadIteEcXramByte(0x0554, out byte ecModeBefore, out string ecDetail) || ecModeBefore != expectedEcMode.Value)
                {
                    sourceDetail = $"EC FANM mismatch before read (expected={expectedEcMode.Value}, actual={ecModeBefore}; {ecDetail}).";
                    return false;
                }

                if (!backend.TryReadIteEcXramBytes(0x0800, first, out string d1) ||
                    !backend.TryReadIteEcXramBytes(0x0800, second, out _))
                {
                    sourceDetail = d1;
                    return false;
                }

                if (!TryGetPowerMode(out byte modeAfter) || modeAfter != wmiMode ||
                    !backend.TryReadIteEcXramByte(0x0554, out byte ecModeAfter, out _) || ecModeAfter != expectedEcMode.Value)
                {
                    continue;
                }

                if (first.AsSpan().SequenceEqual(second))
                {
                    if (PreySense.Mode.FactoryFanReference.TryDecodeLiveXramTable(first, wmiMode, variantBit, out table, out string? decodeError))
                    {
                        sourceDetail = $"{d1} FANM={ecModeAfter} XRAM[0x0800..0x0883]";
                        return true;
                    }
                    sourceDetail = decodeError;
                    return false;
                }
            }

            sourceDetail = "EC XRAM[0x0800..0x0883] did not stabilize for the requested mode.";
            return false;
        }
        private bool TryReadZpcFactoryCapture(byte wmiMode, PreySense.Core.Hardware.PreySenseDriverBackend backend,
            out FactoryFanTable? table, out string? sourceDetail)
        {
            table = null;
            sourceDetail = null;
            if (!backend.TryReadIteEcChipId(out ushort chipId, out _, out _) || chipId != 0x5570)
            {
                sourceDetail = "ZPC factory preview requires ITE 0x5570.";
                return false;
            }

            byte[] first = new byte[ZpcFanReference.SnapshotSizeBytes];
            byte[] second = new byte[ZpcFanReference.SnapshotSizeBytes];
            if (!ReadSelectors(out byte fanm, out int variant) ||
                !backend.TryReadIteEcXramBytes(ZpcFanProbeTransaction.TableBaseAddress, first, out _) ||
                !backend.TryReadIteEcXramBytes(ZpcFanProbeTransaction.TableBaseAddress, second, out _) ||
                !ReadSelectors(out byte fanmAfter, out int variantAfter) ||
                fanm != fanmAfter || variant != variantAfter ||
                !ZpcFanReference.TryMatchFactoryCapture(wmiMode, fanm, variant, first, second, out table))
            {
                sourceDetail = $"ZPC EC snapshot did not match a stable factory table for WMI mode 0x{wmiMode:X2}.";
                return false;
            }

            sourceDetail = $"Direct EC XRAM 0x0800..0x0883 (ZPC FANM {fanm}, variant {variant}).";
            return true;

            bool ReadSelectors(out byte selector, out int variantBit)
            {
                selector = 0;
                variantBit = 0;
                if (!_wmi.TryGetPowerProfileWmi(out byte observedMode) || observedMode != wmiMode ||
                    !backend.TryReadIteEcXramByte(ZpcFanProbeTransaction.FanmAddress, out selector, out _) ||
                    !backend.TryReadIteEcXramByte(ZpcFanReference.VariantSelectorAddress, out byte raw, out _))
                    return false;

                variantBit = raw & 1;
                return true;
            }
        }

        public bool TryReadEcFanTableVariant(out int variantBit, out string? sourceDetail)
        {
            variantBit = 0;
            sourceDetail = null;
            var backend = PreySense.Core.Hardware.CpuDriverRuntime.Backend;
            if (backend is null || !backend.IsInitialized)
                return false;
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

        public bool IsRgbAvailable => _lightingDiscoveryCompleted ? _isRgbAvailable : (_wmi.IsEnekRgbAvailable || _wmi.OemLighting.HasKeyboard);
        public System.Collections.Generic.IReadOnlyList<LightingDeviceInfo> DiscoverLightingDevices(bool refresh = false) =>
            _wmi.OemLighting.Discover(refresh: refresh);
        public int? TryGetLightingDeviceBrightness(string deviceId) =>
            _wmi.OemLighting.TryGetDeviceBrightness(deviceId);
        public void ApplyLightingDevice(string deviceId, PreySense.Core.Configuration.DeviceLightingConfig settings)
        {
            if (_wmi.OemLighting.Discover().Any(d => d.Id == deviceId && d.Kind == "Keyboard") && _lightingEngine.IsValueCreated)
                LightingEngine.StopAndWait();
            // The view model already resolved the shared palette for the confirmed mode.
            // Reading firmware again here can return the previous mode during a transition.
            _wmi.ApplyLightingDevice(deviceId, settings);
        }

        public void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4) =>
            SetRgbAllZones(z1, z2, z3, z4, _wmi.Brightness);

        public void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4, byte brightness)
        {
            LightingEngine.StopAndWait();
            _wmi.SetZoneColors([z1, z2, z3, z4], brightness);
        }

        public void SetRgbHardwareEffect(int mode, byte r, byte g, byte b, byte brightness, byte speed, byte direction)
        {
            LightingEngine.StopAndWait();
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
                : (_lightingEngine.IsValueCreated && LightingEngine.IsRunning ? "Software" : "Firmware");

        public void SetKbdBacklightTimeoutSeconds(int seconds)
        {
            _kbdTimeoutSeconds = Math.Max(0, seconds);
            if (_lightingEngine.IsValueCreated)
                LightingEngine.SetIdleTimeoutSeconds(_kbdTimeoutSeconds);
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

        public void Dispose()
        {
            if (_lightingEngine.IsValueCreated)
                _lightingEngine.Value.Dispose();
            _batteryPowerReader.Dispose();
            _wmi.Dispose();
            TelemetryCoordinator.Reset();
            GC.SuppressFinalize(this);
        }
    }
}
