using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Microsoft.Win32;
using PreySense.Core.Configuration;
using PreySense.Mode;

namespace PreySense.Core.Hardware;

/// <summary>Owns the application's single bundled-driver connection.</summary>
public static class CpuDriverRuntime
{
    private static readonly object Gate = new();
    private static PreySenseDriverBackend? _backend;
    private static CpuTelemetryReader? _telemetry;
    private static CpuPowerLimitController? _powerLimits;
    private static CpuThermalLimitController? _thermalLimit;
    private static bool _thermalLimitProbed;
    private static bool _attempted;
    public static string Status { get; private set; } = "CPU driver has not been initialized.";

    public static CpuTelemetryReader? Telemetry { get { Initialize(); return _telemetry; } }
    public static CpuTelemetryReader? InitializedTelemetry => Volatile.Read(ref _telemetry);
    public static CpuPowerLimitController? PowerLimits { get { Initialize(); return _powerLimits; } }
    public static PreySenseDriverBackend? Backend { get { Initialize(); return _backend; } }
    public static PreySenseDriverBackend? InitializedBackend => Volatile.Read(ref _backend);

    public static Task ReconcileAdvancedCpuTuningAsync()
    {
        if (ConfigurationService.Instance.GetAdvancedCpuTuning() is not { } configured ||
            configured.ValueKind == JsonValueKind.Null)
            return Task.CompletedTask;

        return Task.Run(() =>
        {
            var settings = configured.Deserialize<CpuAdvancedTuning.Settings>(ConfigurationService.SerializerOptions)
                ?? throw new IOException("The advanced CPU tuning section is invalid.");
            if (!CpuAdvancedTuning.IsQualifiedPlatform())
                throw new IOException("Advanced CPU tuning is unavailable for this CPU and BIOS.");
            Initialize();
            lock (Gate)
            {
                var backend = _backend ?? throw new IOException("The bundled CPU driver is unavailable.");
                new CpuAdvancedTuning(backend).Apply(settings);
            }
        });
    }

    public static void ReconcileThermalLimit()
    {
        // A mode transition invalidates prior samples. The next requested package sample can refresh them.
        InitializedTelemetry?.InvalidateTemperatureTargetCache();
        var controller = Volatile.Read(ref _thermalLimit);
        if (controller is null &&
            ConfigurationService.Instance.GetCpuThermalLimit() is { Enabled: true } or { RestorePending: true })
            controller = GetThermalLimit();
        if (controller is not null && InitializedTelemetry is { } telemetry)
            telemetry.WithTemperatureTargetLock(controller.Reconcile);
    }

    public static CpuThermalLimitStatus ReadThermalLimit() => GetThermalLimit()?.ReadStatus() ?? default;

    public static CpuThermalLimitResult ApplyThermalLimit(bool enabled, int? targetCelsius, bool persist)
    {
        var controller = GetThermalLimit();
        return controller is not null && InitializedTelemetry is { } telemetry
            ? telemetry.WithTemperatureTargetLock(() => controller.Apply(enabled, targetCelsius, persist))
            : new(false, "CPU thermal limit control is unavailable.");
    }

    private static CpuThermalLimitController? GetThermalLimit()
    {
        Initialize();
        lock (Gate)
        {
            if (_thermalLimitProbed || _backend is not { } backend || _telemetry is not { } telemetry)
                return _thermalLimit;

            _thermalLimitProbed = true;
            if (IntelTccTempMasks.TryGetIntelFamilyModel(out int family, out int model))
            {
                var identity = new Lazy<string?>(() => ReadThermalHardwareKey(family, model));
                Volatile.Write(ref _thermalLimit, new CpuThermalLimitController(backend, ConfigurationService.Instance,
                    IntelTccTempMasks.Resolve(family, model), IntelTccTempMasks.ResolveWritable(family, model),
                    () => identity.Value, telemetry.UpdateTemperatureTargetCache));
            }
            return _thermalLimit;
        }
    }

    private static void Initialize()
    {
        lock (Gate)
        {
            if (_attempted) return;
            _attempted = true;
            var backend = new PreySenseDriverBackend();
            try
            {
                if (!backend.Initialize(out var error, attemptStartService: true))
                {
                    Status = error ?? "CPU driver is unavailable.";
                    backend.Dispose();
                    return;
                }
                _telemetry = new CpuTelemetryReader(backend);
                _powerLimits = new CpuPowerLimitController(backend);
                _backend = backend;
                Status = "CPU driver is ready.";
            }
            catch (Exception ex)
            {
                backend.Dispose();
                Status = $"CPU driver initialization failed: {ex.Message}";
            }
        }
    }

    private static string? ReadThermalHardwareKey(int family, int model)
    {
        try
        {
            if (!CpuEfficiencyTopology.HasSingleProcessorPackage()) return null;
            var machine = Registry.GetValue(@"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Cryptography", "MachineGuid", null) as string;
            var bios = Registry.GetValue(@"HKEY_LOCAL_MACHINE\HARDWARE\DESCRIPTION\System\BIOS", "BIOSVersion", null) as string;
            if (string.IsNullOrWhiteSpace(machine) || string.IsNullOrWhiteSpace(bios)) return null;
            return Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes($"{machine}|{bios}|{family}|{model}")));
        }
        catch (Exception ex) when (ex is UnauthorizedAccessException or System.Security.SecurityException or IOException)
        {
            return null;
        }
    }

    public static void Dispose()
    {
        lock (Gate)
        {
            _telemetry?.Dispose();
            _backend?.Dispose();
            _telemetry = null;
            _powerLimits = null;
            _thermalLimit = null;
            _backend = null;
            _attempted = true;
            Status = "CPU driver is closed.";
        }
    }
}
