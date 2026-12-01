using System.Globalization;
using System.IO;
using System.Management;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32;
using PreySense.Battery;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Core.Diagnostics;

public interface IHardwareDiagnosticsProbe
{
    string ReadManufacturer();
    string ReadModel();
    string ReadBiosVersion();
    string ReadWindowsVersion();
    (string Version, string Commit) ReadApplicationVersion();
    string ReadCpuModel();
    IReadOnlyList<string> ReadGpuModels();
    (bool IsInitialized, bool ServiceRunning, string Status, string? Error) ReadDriverInfo();
    bool? ProbeWmiClassExists(string wmiClass);
    bool ReadCpuBoostPolicyAvailable();
    AdapterPowerLimitProfile? ReadAdapterPowerLimitProfile(string model);
    bool HasNvidiaDisplayAdapter();
    int? ReadNvidiaDisplayPowerState();
    int ReadConfiguredBatteryLimitPercent();
    IReadOnlyList<string> ReadRecentHardwareErrors();
}

public sealed class HardwareDiagnosticsService
{
    private readonly IHardwareDiagnosticsProbe _probe;

    public HardwareDiagnosticsService(IHardwareDiagnosticsProbe? probe = null)
    {
        _probe = probe ?? new SystemHardwareDiagnosticsProbe();
    }

    public Task<HardwareDiagnosticsReport> CollectAsync(
        DiagnosticHardwareContext? context = null,
        CancellationToken cancellationToken = default)
    {
        return Task.Run(() => Collect(context, cancellationToken), cancellationToken);
    }

    public HardwareDiagnosticsReport Collect(
        DiagnosticHardwareContext? context = null,
        CancellationToken cancellationToken = default)
    {
        cancellationToken.ThrowIfCancellationRequested();

        string manufacturer = SanitizeOrFallback(_probe.ReadManufacturer(), "Unknown");
        string model = SanitizeOrFallback(_probe.ReadModel(), "Unknown");
        string biosVersion = SanitizeOrFallback(_probe.ReadBiosVersion(), "Unknown");
        string windowsVersion = SanitizeOrFallback(_probe.ReadWindowsVersion(), "Unknown");
        var (appVersion, commit) = _probe.ReadApplicationVersion();
        string cpuModel = SanitizeOrFallback(_probe.ReadCpuModel(), "Unknown");
        var gpuModels = _probe.ReadGpuModels()
            .Select(g => DiagnosticReportSanitizer.Sanitize(g))
            .Where(g => !string.IsNullOrWhiteSpace(g))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToArray();

        cancellationToken.ThrowIfCancellationRequested();

        var driverInfo = _probe.ReadDriverInfo();
        string driverStatus = BuildDriverStatusString(driverInfo);

        bool? hasGamingWmi = _probe.ProbeWmiClassExists(AcerWmi.Classes.GamingFunction);
        bool? hasBatteryWmi = _probe.ProbeWmiClassExists(AcerWmi.Classes.BatteryControl);
        bool cpuBoostAvailable = _probe.ReadCpuBoostPolicyAvailable();
        var adapterProfile = _probe.ReadAdapterPowerLimitProfile(model);
        bool hasNvidia = _probe.HasNvidiaDisplayAdapter();
        int? nvidiaPowerState = hasNvidia ? _probe.ReadNvidiaDisplayPowerState() : null;
        int batteryLimitPercent = _probe.ReadConfiguredBatteryLimitPercent();

        var modes = context?.SupportedPerformanceModes is { Count: > 0 } ctxModes
            ? ctxModes.ToArray()
            : ProfileManager.SourceProfileNames.ToArray();

        var capabilities = new List<DiagnosticCapabilityItem>
        {
            EvaluateEmbeddedController(hasGamingWmi, context),
            EvaluateCpuBoostAndPowerLimits(driverInfo, cpuBoostAvailable, context),
            EvaluateGpuPowerLimit(hasNvidia, nvidiaPowerState, context),
            EvaluateAcAdapterPowerLimit(adapterProfile, driverInfo, context),
            EvaluateFanControl(hasGamingWmi, context),
            EvaluateKeyboardLighting(context),
            EvaluateBatteryChargeLimit(hasBatteryWmi, batteryLimitPercent, context),
            EvaluateMuxDds(hasNvidia, nvidiaPowerState, context)
        };

        var failures = CollectFailures(driverInfo, hasGamingWmi, context);

        return new HardwareDiagnosticsReport(
            Manufacturer: manufacturer,
            Model: model,
            BiosVersion: biosVersion,
            WindowsVersion: windowsVersion,
            PreySenseVersion: SanitizeOrFallback(appVersion, "Unknown"),
            CommitRevision: SanitizeOrFallback(commit, "unknown"),
            CpuModel: cpuModel,
            GpuModels: gpuModels.Length > 0 ? gpuModels : new[] { "Unknown" },
            DriverStatus: DiagnosticReportSanitizer.Sanitize(driverStatus),
            SupportedPerformanceModes: modes,
            Capabilities: capabilities,
            Failures: failures,
            GeneratedAtUtc: DateTimeOffset.UtcNow);
    }

    private static DiagnosticCapabilityItem EvaluateEmbeddedController(bool? hasGamingWmi, DiagnosticHardwareContext? context)
    {
        if (context?.IsMockHardware == true)
            return new("EmbeddedController", DiagnosticCapabilityStatus.Unknown, "Simulated hardware");

        return hasGamingWmi switch
        {
            true => new("EmbeddedController", DiagnosticCapabilityStatus.Supported, "AcerGamingFunction WMI"),
            false => new("EmbeddedController", DiagnosticCapabilityStatus.Unsupported, "AcerGamingFunction WMI not present"),
            null => new("EmbeddedController", DiagnosticCapabilityStatus.Unknown, "WMI query unavailable")
        };
    }

    private static DiagnosticCapabilityItem EvaluateCpuBoostAndPowerLimits(
        (bool IsInitialized, bool ServiceRunning, string Status, string? Error) driverInfo,
        bool cpuBoostAvailable,
        DiagnosticHardwareContext? context)
    {
        bool tuningEnabled = context?.IsHardwareTuningEnabled ?? driverInfo.IsInitialized;
        if (tuningEnabled && driverInfo.IsInitialized)
        {
            string detail = cpuBoostAvailable ? "Driver + Windows Boost Policy" : "Driver PL1/PL2";
            return new("CpuBoostAndPowerLimits", DiagnosticCapabilityStatus.Supported, detail);
        }

        if (driverInfo.IsInitialized)
        {
            string detail = cpuBoostAvailable ? "Driver ready; factory defaults uncaptured" : "Driver ready";
            return new("CpuBoostAndPowerLimits", DiagnosticCapabilityStatus.Unavailable, detail);
        }

        if (!string.IsNullOrWhiteSpace(driverInfo.Error))
        {
            string detail = cpuBoostAvailable
                ? $"Boost policy available; driver unavailable ({DiagnosticReportSanitizer.Sanitize(driverInfo.Error)})"
                : DiagnosticReportSanitizer.Sanitize(driverInfo.Error);
            return new("CpuBoostAndPowerLimits", DiagnosticCapabilityStatus.Unavailable, detail);
        }

        return cpuBoostAvailable
            ? new("CpuBoostAndPowerLimits", DiagnosticCapabilityStatus.Unavailable, "Boost policy available; driver not initialized")
            : new("CpuBoostAndPowerLimits", DiagnosticCapabilityStatus.Unknown, "Driver not initialized");
    }

    private static DiagnosticCapabilityItem EvaluateGpuPowerLimit(
        bool hasNvidia,
        int? nvidiaPowerState,
        DiagnosticHardwareContext? context)
    {
        if (context?.IsModeGpuPowerTuningAvailable == true)
        {
            string detail = !string.IsNullOrWhiteSpace(context.GpuPowerCapSummary)
                ? DiagnosticReportSanitizer.Sanitize(context.GpuPowerCapSummary)
                : "NVPCF / runtime cap";
            return new("GpuPowerLimit", DiagnosticCapabilityStatus.Supported, detail);
        }

        if (!hasNvidia)
            return new("GpuPowerLimit", DiagnosticCapabilityStatus.Unsupported, "No NVIDIA GPU detected");

        if (nvidiaPowerState is int state && state != 1)
            return new("GpuPowerLimit", DiagnosticCapabilityStatus.Unavailable, $"dGPU asleep (D{state}; not woken)");

        if (context?.IsModeGpuPowerTuningAvailable == false)
            return new("GpuPowerLimit", DiagnosticCapabilityStatus.Unavailable, "NVPCF / profile baseline unavailable");

        return new("GpuPowerLimit", DiagnosticCapabilityStatus.Unknown, "Not queried");
    }

    private static DiagnosticCapabilityItem EvaluateAcAdapterPowerLimit(
        AdapterPowerLimitProfile? profile,
        (bool IsInitialized, bool ServiceRunning, string Status, string? Error) driverInfo,
        DiagnosticHardwareContext? context)
    {
        if (profile is null)
            return new("AcAdapterPowerLimit", DiagnosticCapabilityStatus.Unsupported, "Model not in verified profile list");

        string profileDetail = $"{profile.PlatformName} ({profile.RegisterName})";
        if (context?.IsAdapterPowerLimitAvailable == true || driverInfo.IsInitialized)
            return new("AcAdapterPowerLimit", DiagnosticCapabilityStatus.Supported, profileDetail);

        return new("AcAdapterPowerLimit", DiagnosticCapabilityStatus.Unavailable, $"{profileDetail}; driver unavailable");
    }

    private static DiagnosticCapabilityItem EvaluateFanControl(bool? hasGamingWmi, DiagnosticHardwareContext? context)
    {
        if (hasGamingWmi == false)
            return new("FanControl", DiagnosticCapabilityStatus.Unsupported, "AcerGamingFunction WMI not present");

        if (hasGamingWmi == true)
        {
            string? raw = !string.IsNullOrWhiteSpace(context?.FanControlDetailsSummary)
                ? context.FanControlDetailsSummary
                : context?.FanControlStateSummary;
            string? detail = string.IsNullOrWhiteSpace(raw)
                ? "WMI fan control"
                : DiagnosticReportSanitizer.Sanitize(raw);
            return new("FanControl", DiagnosticCapabilityStatus.Supported, detail);
        }

        return new("FanControl", DiagnosticCapabilityStatus.Unknown, "WMI status unknown");
    }

    private static DiagnosticCapabilityItem EvaluateKeyboardLighting(DiagnosticHardwareContext? context)
    {
        if (context?.KeyboardLightingCapabilityState is CapabilitySupportState state)
        {
            switch (state)
            {
                case CapabilitySupportState.Supported:
                {
                    string detail = context.LightingDeviceSummaries is { Count: > 0 } devices
                        ? DiagnosticReportSanitizer.Sanitize(string.Join(", ", devices))
                        : "OEM RGB available";
                    return new("KeyboardLighting", DiagnosticCapabilityStatus.Supported, detail);
                }
                case CapabilitySupportState.Unsupported:
                    return new("KeyboardLighting", DiagnosticCapabilityStatus.Unsupported, "No OEM keyboard lighting detected");
                case CapabilitySupportState.Detecting:
                    return new("KeyboardLighting", DiagnosticCapabilityStatus.Unknown, "Detecting keyboard lighting...");
                default:
                    return new("KeyboardLighting", DiagnosticCapabilityStatus.Unknown, "Lighting discovery pending");
            }
        }

        if (context?.IsRgbAvailable == true)
        {
            string detail = context.LightingDeviceSummaries is { Count: > 0 } devices
                ? DiagnosticReportSanitizer.Sanitize(string.Join(", ", devices))
                : "OEM RGB available";
            return new("KeyboardLighting", DiagnosticCapabilityStatus.Supported, detail);
        }

        if (context?.IsRgbAvailable == false)
            return new("KeyboardLighting", DiagnosticCapabilityStatus.Unsupported, "No OEM keyboard lighting detected");

        return new("KeyboardLighting", DiagnosticCapabilityStatus.Unknown, "Lighting discovery not provided");
    }

    private static DiagnosticCapabilityItem EvaluateBatteryChargeLimit(
        bool? hasBatteryWmi,
        int limitPercent,
        DiagnosticHardwareContext? context)
    {
        if (context?.IsMockHardware == true)
            return new("BatteryChargeLimit", DiagnosticCapabilityStatus.Unknown, "Simulated hardware");

        return hasBatteryWmi switch
        {
            true => new("BatteryChargeLimit", DiagnosticCapabilityStatus.Supported, $"Configured: {limitPercent}%"),
            false => new("BatteryChargeLimit", DiagnosticCapabilityStatus.Unsupported, "BatteryControl WMI not present"),
            null => new("BatteryChargeLimit", DiagnosticCapabilityStatus.Unknown, "WMI query unavailable")
        };
    }

    private static DiagnosticCapabilityItem EvaluateMuxDds(
        bool hasNvidia,
        int? nvidiaPowerState,
        DiagnosticHardwareContext? context)
    {
        if (context?.IsGpuDetectionPending == true)
        {
            string detail = !string.IsNullOrWhiteSpace(context.GpuDiagnosticsSummary)
                ? DiagnosticReportSanitizer.Sanitize(context.GpuDiagnosticsSummary)
                : "Detecting GPU capabilities";
            return new("MuxDds", DiagnosticCapabilityStatus.Unknown, detail);
        }

        if (context?.IsBiosDiscreteGpuActive == true)
        {
            string detail = !string.IsNullOrWhiteSpace(context.GpuDiagnosticsSummary)
                ? DiagnosticReportSanitizer.Sanitize(context.GpuDiagnosticsSummary)
                : "BIOS dGPU Only";
            return new("MuxDds", DiagnosticCapabilityStatus.Supported, detail);
        }

        if (context?.NvidiaDisplayDisabled == true)
        {
            string detail = !string.IsNullOrWhiteSpace(context.GpuDiagnosticsSummary)
                ? DiagnosticReportSanitizer.Sanitize(context.GpuDiagnosticsSummary)
                : "NVIDIA display adapter disabled (iGPU only)";
            return new("MuxDds", DiagnosticCapabilityStatus.Unavailable, detail);
        }

        if (context?.IsDdsHardwareSupported == true || context?.IsBiosMuxHardwareSupported == true)
        {
            if (context.IsDdsHardwareSupported == true &&
                context.IsBiosMuxHardwareSupported != true &&
                nvidiaPowerState is int state && state != 1)
            {
                return new("MuxDds", DiagnosticCapabilityStatus.Unavailable, $"DDS available; dGPU asleep (D{state})");
            }

            string detail = !string.IsNullOrWhiteSpace(context.GpuDiagnosticsSummary)
                ? DiagnosticReportSanitizer.Sanitize(context.GpuDiagnosticsSummary)
                : "Switchable GPU MUX supported";
            return new("MuxDds", DiagnosticCapabilityStatus.Supported, detail);
        }

        if (context?.IsDdsHardwareSupported == false && context?.IsBiosMuxHardwareSupported == false)
        {
            string detail = !string.IsNullOrWhiteSpace(context.GpuDiagnosticsSummary)
                ? DiagnosticReportSanitizer.Sanitize(context.GpuDiagnosticsSummary)
                : "No switchable display MUX";
            return new("MuxDds", DiagnosticCapabilityStatus.Unsupported, detail);
        }

        if (context?.ActiveGpuMuxMode is >= 0 and <= 2)
        {
            string name = !string.IsNullOrWhiteSpace(context.GpuMuxModeName)
                ? DiagnosticReportSanitizer.Sanitize(context.GpuMuxModeName)
                : $"Mode {context.ActiveGpuMuxMode}";
            return new("MuxDds", DiagnosticCapabilityStatus.Supported, name);
        }

        if (!hasNvidia)
            return new("MuxDds", DiagnosticCapabilityStatus.Unsupported, "No NVIDIA GPU detected");

        if (context?.IsDdsAvailable == true)
        {
            if (nvidiaPowerState is int state && state != 1)
                return new("MuxDds", DiagnosticCapabilityStatus.Unavailable, $"DDS available; dGPU asleep (D{state})");
            return new("MuxDds", DiagnosticCapabilityStatus.Supported, "NVIDIA DDS available");
        }

        if (context?.IsDdsAvailable == false)
            return new("MuxDds", DiagnosticCapabilityStatus.Unsupported, "DDS unavailable");

        return new("MuxDds", DiagnosticCapabilityStatus.Unknown, "Not queried");
    }

    private IReadOnlyList<string> CollectFailures(
        (bool IsInitialized, bool ServiceRunning, string Status, string? Error) driverInfo,
        bool? hasGamingWmi,
        DiagnosticHardwareContext? context)
    {
        var failures = new List<string>();

        if (!driverInfo.IsInitialized && !string.IsNullOrWhiteSpace(driverInfo.Error))
            failures.Add($"Driver: {driverInfo.Error}");

        if (hasGamingWmi == false)
            failures.Add("WMI: AcerGamingFunction class not found in root\\WMI.");

        if (!string.IsNullOrWhiteSpace(context?.RecentDiagnosticMessage) &&
            (context.RecentDiagnosticMessage.Contains("fail", StringComparison.OrdinalIgnoreCase) ||
             context.RecentDiagnosticMessage.Contains("error", StringComparison.OrdinalIgnoreCase)))
        {
            failures.Add(context.RecentDiagnosticMessage);
        }

        foreach (string line in _probe.ReadRecentHardwareErrors())
        {
            if (!string.IsNullOrWhiteSpace(line))
                failures.Add(line);
        }

        return failures
            .Select(f => DiagnosticReportSanitizer.Sanitize(f))
            .Where(f => !string.IsNullOrWhiteSpace(f))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .Take(10)
            .ToArray();
    }

    private static string BuildDriverStatusString((bool IsInitialized, bool ServiceRunning, string Status, string? Error) info)
    {
        if (info.IsInitialized)
            return "Initialized (service running)";
        if (info.ServiceRunning)
            return $"Service running ({info.Status})";
        return string.IsNullOrWhiteSpace(info.Status) ? "Not initialized" : info.Status;
    }

    private static string SanitizeOrFallback(string? value, string fallback)
    {
        string sanitized = DiagnosticReportSanitizer.Sanitize(value).Trim();
        return string.IsNullOrWhiteSpace(sanitized) ? fallback : sanitized;
    }

    public static string FormatMarkdownReport(HardwareDiagnosticsReport report)
    {
        var sb = new StringBuilder();
        sb.AppendLine("## PreySense Hardware Diagnostics");
        sb.AppendLine();
        sb.AppendLine("| Field | Value |");
        sb.AppendLine("| --- | --- |");
        sb.AppendLine($"| PreySense Version | {EscapeMarkdownCell(report.PreySenseVersion)} ({EscapeMarkdownCell(report.CommitRevision)}) |");
        sb.AppendLine($"| Manufacturer / Model | {EscapeMarkdownCell(report.Manufacturer)} {EscapeMarkdownCell(report.Model)} |");
        sb.AppendLine($"| BIOS Version | {EscapeMarkdownCell(report.BiosVersion)} |");
        sb.AppendLine($"| Windows Version | {EscapeMarkdownCell(report.WindowsVersion)} |");
        sb.AppendLine($"| CPU | {EscapeMarkdownCell(report.CpuModel)} |");
        sb.AppendLine($"| GPU | {EscapeMarkdownCell(string.Join(", ", report.GpuModels))} |");
        sb.AppendLine($"| Hardware Access Driver | {EscapeMarkdownCell(report.DriverStatus)} |");
        sb.AppendLine($"| Supported Performance Modes | {EscapeMarkdownCell(string.Join(", ", report.SupportedPerformanceModes))} |");
        sb.AppendLine();
        sb.AppendLine("### Interfaces & Capabilities");
        sb.AppendLine();
        sb.AppendLine("| Interface | Status | Details |");
        sb.AppendLine("| --- | --- | --- |");
        foreach (var cap in report.Capabilities)
        {
            string label = FormatCapabilityLabel(cap.Key);
            string details = string.IsNullOrWhiteSpace(cap.Details) ? "—" : EscapeMarkdownCell(cap.Details);
            sb.AppendLine($"| {label} | {cap.Status} | {details} |");
        }
        sb.AppendLine();
        sb.AppendLine("### Initialization Failures & Errors");
        sb.AppendLine();
        if (report.Failures.Count == 0)
        {
            sb.AppendLine("None reported.");
        }
        else
        {
            foreach (string failure in report.Failures)
                sb.AppendLine($"- {failure}");
        }
        sb.AppendLine();
        sb.AppendLine(string.Create(CultureInfo.InvariantCulture, $"_Generated: {report.GeneratedAtUtc:yyyy-MM-dd HH:mm:ss} UTC_"));

        return DiagnosticReportSanitizer.Sanitize(sb.ToString());
    }

    private static string FormatCapabilityLabel(string key) => key switch
    {
        "EmbeddedController" => "Embedded Controller",
        "CpuBoostAndPowerLimits" => "CPU Boost & Power Limits",
        "GpuPowerLimit" => "GPU Power Limit",
        "AcAdapterPowerLimit" => "AC Adapter Power Limit",
        "FanControl" => "Fan Control",
        "KeyboardLighting" => "Keyboard Lighting",
        "BatteryChargeLimit" => "Battery Charge Limit",
        "MuxDds" => "MUX / DDS",
        _ => key
    };

    private static string EscapeMarkdownCell(string value) =>
        value.Replace("|", "\\|", StringComparison.Ordinal)
             .Replace("\r", " ", StringComparison.Ordinal)
             .Replace("\n", " ", StringComparison.Ordinal);
}

internal sealed class SystemHardwareDiagnosticsProbe : IHardwareDiagnosticsProbe
{
    public string ReadManufacturer()
    {
        try
        {
            using var key = Registry.LocalMachine.OpenSubKey(@"HARDWARE\DESCRIPTION\System\BIOS");
            string? value = key?.GetValue("SystemManufacturer") as string;
            if (!string.IsNullOrWhiteSpace(value))
                return value.Trim();
        }
        catch { }

        return string.Empty;
    }

    public string ReadModel() => AcerModel.ProductName;

    public string ReadBiosVersion()
    {
        try
        {
            using var key = Registry.LocalMachine.OpenSubKey(@"HARDWARE\DESCRIPTION\System\BIOS");
            string? value = key?.GetValue("BIOSVersion") as string;
            if (!string.IsNullOrWhiteSpace(value))
                return value.Trim();
        }
        catch { }

        return string.Empty;
    }

    public string ReadWindowsVersion()
    {
        try
        {
            using var key = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
            string productName = (key?.GetValue("ProductName") as string)?.Trim() ?? "Windows";
            string? displayVersion = (key?.GetValue("DisplayVersion") as string)?.Trim();
            string? currentBuild = (key?.GetValue("CurrentBuild") as string)?.Trim()
                ?? (key?.GetValue("CurrentBuildNumber") as string)?.Trim();
            object? ubr = key?.GetValue("UBR");

            if (int.TryParse(currentBuild, out int buildNum) && buildNum >= 22000 &&
                productName.Contains("Windows 10", StringComparison.OrdinalIgnoreCase))
            {
                productName = productName.Replace("Windows 10", "Windows 11", StringComparison.OrdinalIgnoreCase);
            }

            string buildPart = !string.IsNullOrWhiteSpace(currentBuild)
                ? (ubr != null ? $"Build {currentBuild}.{ubr}" : $"Build {currentBuild}")
                : Environment.OSVersion.Version.ToString();

            return !string.IsNullOrWhiteSpace(displayVersion)
                ? $"{productName} {displayVersion} ({buildPart})"
                : $"{productName} ({buildPart})";
        }
        catch
        {
            return RuntimeInformation.OSDescription;
        }
    }

    public (string Version, string Commit) ReadApplicationVersion()
    {
        var assembly = Assembly.GetEntryAssembly() ?? typeof(HardwareDiagnosticsService).Assembly;
        string? info = assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion;
        if (!string.IsNullOrWhiteSpace(info))
        {
            int plusIdx = info.IndexOf('+');
            if (plusIdx >= 0)
            {
                string ver = info[..plusIdx];
                string commit = info[(plusIdx + 1)..];
                if (commit.Length > 8)
                    commit = commit[..8];
                return (ver, string.IsNullOrWhiteSpace(commit) ? "unknown" : commit);
            }
            return (info, "unknown");
        }

        string fallback = assembly.GetName().Version?.ToString(3) ?? "unknown";
        return (fallback, "unknown");
    }

    public string ReadCpuModel()
    {
        try
        {
            using var key = Registry.LocalMachine.OpenSubKey(@"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
            string? value = key?.GetValue("ProcessorNameString") as string;
            if (!string.IsNullOrWhiteSpace(value))
                return value.Trim();
        }
        catch { }

        return string.Empty;
    }

    public IReadOnlyList<string> ReadGpuModels()
    {
        var gpus = new List<string>();
        try
        {
            using var searcher = new ManagementObjectSearcher("SELECT Name FROM Win32_VideoController");
            using var results = searcher.Get();
            foreach (ManagementBaseObject item in results)
            {
                using (item)
                {
                    if (item["Name"] is string name && !string.IsNullOrWhiteSpace(name))
                        gpus.Add(name.Trim());
                }
            }
        }
        catch { }

        return gpus;
    }

    public (bool IsInitialized, bool ServiceRunning, string Status, string? Error) ReadDriverInfo()
    {
        string status = CpuDriverRuntime.Status;
        bool serviceRunning = false;
        string? error = null;

        try
        {
            var ops = new Win32PreySenseDriverDeviceOperations();
            serviceRunning = ops.IsServiceRunning(PreySenseDriverService.DefaultServiceName, out string? svcError);
            if (!serviceRunning && !string.IsNullOrWhiteSpace(svcError))
                error = svcError;
        }
        catch (Exception ex)
        {
            error = ex.Message;
        }

        bool isReady = status.Contains("ready", StringComparison.OrdinalIgnoreCase);
        if (!isReady && !status.Contains("not been initialized", StringComparison.OrdinalIgnoreCase))
            error ??= status;

        return (isReady, serviceRunning, status, error);
    }

    public bool? ProbeWmiClassExists(string wmiClass)
    {
        try
        {
            using var searcher = new ManagementObjectSearcher(AcerWmi.Namespace, $"SELECT __CLASS FROM {wmiClass}");
            using var results = searcher.Get();
            foreach (ManagementBaseObject item in results)
            {
                item.Dispose();
                return true;
            }
            return false;
        }
        catch (ManagementException ex) when (ex.ErrorCode is ManagementStatus.InvalidClass or ManagementStatus.InvalidNamespace)
        {
            return false;
        }
        catch
        {
            return null;
        }
    }

    public bool ReadCpuBoostPolicyAvailable() => WindowsCpuBoostPolicy.Read() is not null;

    public AdapterPowerLimitProfile? ReadAdapterPowerLimitProfile(string model) =>
        AdapterPowerLimitService.TryGetProfile(model, out var profile) ? profile : null;

    public bool HasNvidiaDisplayAdapter() => DeviceHelper.HasPresentDisplayDevice("VEN_10DE");

    public int? ReadNvidiaDisplayPowerState() => DeviceHelper.GetDisplayDevicePowerState("VEN_10DE");

    public int ReadConfiguredBatteryLimitPercent() => BatteryControl.GetBatteryLimit() == 1 ? 80 : 100;

    public IReadOnlyList<string> ReadRecentHardwareErrors()
    {
        var errors = new List<string>();
        try
        {
            var inMemory = AppLogger.GetRecentWarningsAndErrors(5);
            if (inMemory.Count > 0)
            {
                errors.AddRange(inMemory);
                return errors;
            }

            string? path = File.Exists(AppLogger.LogPath) ? AppLogger.LogPath : null;
            if (path is null)
            {
                string fallback = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "PreySense", "logs", RollingFileLogger.DefaultLogFileName);
                if (File.Exists(fallback))
                    path = fallback;
            }

            if (path is null)
                return errors;

            using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
            using var reader = new StreamReader(stream, Encoding.UTF8);
            var recent = new Queue<string>(8);
            while (reader.ReadLine() is string line)
            {
                if (line.Contains("[WRN]", StringComparison.Ordinal) ||
                    line.Contains("[ERR]", StringComparison.Ordinal) ||
                    line.Contains("[CRT]", StringComparison.Ordinal) ||
                    line.Contains("error", StringComparison.OrdinalIgnoreCase) ||
                    line.Contains("fail", StringComparison.OrdinalIgnoreCase))
                {
                    if (recent.Count >= 5)
                        recent.Dequeue();
                    recent.Enqueue(line.Trim());
                }
            }
            errors.AddRange(recent);
        }
        catch { }

        return errors;
    }
}
