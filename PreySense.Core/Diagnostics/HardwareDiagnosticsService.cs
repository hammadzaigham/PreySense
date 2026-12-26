using System.Globalization;
using System.IO;
using System.Management;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32;
using PreySense.Battery;
using PreySense.Core.Configuration;
using PreySense.Core.Driver;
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
    string ReadMotherboard() => "Unknown";
    string ReadEcFirmwareVersion() => "Unknown";
    EcDiagnosticsSnapshot ReadEcDiagnostics(string model) =>
        new(BatteryCellVoltagesMv: Array.Empty<int>());
    (int? Pl1Watts, int? Pl2Watts, bool? Locked) ReadMsrCpuPowerLimits() => default;
    (int? Pl1Watts, int? Pl2Watts, bool? Locked) ReadMsrPlatformPowerLimits() => default;
    (int? Pl1Watts, int? Pl2Watts, bool? Locked) ReadMmioCpuPowerLimits() => default;
    (int? Pl1Watts, int? Pl2Watts, double? TauSeconds, bool? Pl1Enabled, bool? Pl2Enabled, bool? Locked) ReadMsrCpuPowerDetails()
    {
        var basic = ReadMsrCpuPowerLimits();
        return (basic.Pl1Watts, basic.Pl2Watts, null, null, null, basic.Locked);
    }
    (int? Pl1Watts, int? Pl2Watts, double? TauSeconds, bool? Pl1Enabled, bool? Pl2Enabled, bool? Locked) ReadMmioCpuPowerDetails()
    {
        var basic = ReadMmioCpuPowerLimits();
        return (basic.Pl1Watts, basic.Pl2Watts, null, null, null, basic.Locked);
    }
    string ReadCpuBoostPolicyName() => ReadCpuBoostPolicyAvailable() ? "Unknown" : "Unavailable";
    (int? DesignMwh, int? FullChargeMwh, int? CycleCount) ReadBatteryHealthInfo() => default;
    (string? VbiosVersion, string? PanelName, string? CurrentRefreshRate, IReadOnlyList<int> SupportedRates, int? DefaultPowerLimitWatts, int? EnforcedPowerLimitWatts, string? PowerRange) ReadGpuDisplayDetails(bool dgpuActive) => default;
    AcerEcHidBacklight.Status? ReadEcHidKeyboardBacklightStatus() => null;
    string? ReadMacanFanTable() => null;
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
        string boostPolicyName = _probe.ReadCpuBoostPolicyName();
        bool cpuBoostAvailable = boostPolicyName != "Unavailable";
        var adapterProfile = _probe.ReadAdapterPowerLimitProfile(model);
        bool hasNvidia = _probe.HasNvidiaDisplayAdapter();
        int? nvidiaPowerState = hasNvidia ? _probe.ReadNvidiaDisplayPowerState() : null;
        int batteryLimitPercent = _probe.ReadConfiguredBatteryLimitPercent();

        var modes = context?.SupportedPerformanceModes is { Count: > 0 } ctxModes
            ? ctxModes.ToArray()
            : ProfileManager.SourceProfileNames.ToArray();

        string motherboard = SanitizeOrFallback(_probe.ReadMotherboard(), "Unknown");
        string ecFwVersion = SanitizeOrFallback(_probe.ReadEcFirmwareVersion(), "Unknown");
        var identity = new FanReferenceIdentity(model, biosVersion, ecFwVersion) { BoardProduct = motherboard };
        bool isMacan = context?.IsMockHardware != true && MacanFanReference.Matches(identity);
        var ecSnap = context?.IsMockHardware == true
            ? new EcDiagnosticsSnapshot(BatteryCellVoltagesMv: Array.Empty<int>())
            : _probe.ReadEcDiagnostics(model);
        var msrLimits = driverInfo.IsInitialized ? _probe.ReadMsrCpuPowerDetails() : default;
        var mmioLimits = driverInfo.IsInitialized ? _probe.ReadMmioCpuPowerDetails() : default;
        var platformMsr = driverInfo.IsInitialized ? _probe.ReadMsrPlatformPowerLimits() : default;
        var batteryHealth = _probe.ReadBatteryHealthInfo();
        bool dgpuActive = hasNvidia && nvidiaPowerState == 1;
        var gpuDisplayDetails = _probe.ReadGpuDisplayDetails(dgpuActive);
        var ecHidKbd = context?.IsMockHardware == true ? null : _probe.ReadEcHidKeyboardBacklightStatus();
        string telemetryBackend = BuildTelemetryBackendSummary(ecSnap, hasGamingWmi, hasNvidia, driverInfo.IsInitialized);
        string ecProfile = ResolveEcCompatibilityProfile(identity, context);

        var capabilities = new List<DiagnosticCapabilityItem>
        {
            EvaluateEmbeddedController(hasGamingWmi, context),
            EvaluateCpuBoostAndPowerLimits(driverInfo, cpuBoostAvailable, context),
            EvaluateGpuPowerLimit(hasNvidia, nvidiaPowerState, context),
            EvaluateAcAdapterPowerLimit(model, adapterProfile, driverInfo, context),
            EvaluateFanControl(hasGamingWmi, context),
            EvaluateKeyboardLighting(context),
            EvaluateBatteryChargeLimit(hasBatteryWmi, batteryLimitPercent, context),
            EvaluateMuxDds(hasNvidia, nvidiaPowerState, context)
        };

        var allIssues = CollectFailures(driverInfo, hasGamingWmi, context);
        var runtimeWarnings = allIssues.Where(f => IsRuntimeLatencyOrTransientWarning(f)).ToArray();
        var failures = allIssues.Where(f => !IsRuntimeLatencyOrTransientWarning(f)).ToArray();

        var cpuPowerSection = BuildCpuPowerSection(driverInfo, cpuBoostAvailable, boostPolicyName, msrLimits, mmioLimits, ecSnap, context);
        var gpuDisplaySection = BuildGpuDisplaySection(hasNvidia, nvidiaPowerState, ecSnap, gpuDisplayDetails, context);
        var fansThermalSection = BuildFansThermalSection(ecSnap, telemetryBackend, context);
        if (isMacan)
            fansThermalSection = fansThermalSection with { MacanLiveTable = _probe.ReadMacanFanTable() };
        var batteryAcSection = BuildBatteryAcSection(model, adapterProfile, batteryLimitPercent, batteryHealth, ecSnap, platformMsr, context);
        if (isMacan && adapterProfile is null)
        {
            int? macanWatts = ecSnap.RawActpCode is >= 0x07 and <= 0x0B
                ? AdapterPowerLimitService.DecodePhn16s71ActpWatts(ecSnap.RawActpCode.Value)
                : null;
            batteryAcSection = batteryAcSection with
            {
                BarrelAdapterPresetStatus = "Macan ACTP at XRAM 0x056D (read-only)",
                EcActpPowerClassWatts = macanWatts
            };
        }
        var lightingEcSection = BuildLightingEcSection(ecFwVersion, ecProfile, ecSnap, ecHidKbd, context);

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
            GeneratedAtUtc: DateTimeOffset.UtcNow,
            Motherboard: motherboard,
            EcFirmwareVersion: ecFwVersion,
            ActivePerformanceMode: context?.ActivePerformanceMode ?? "Unknown",
            PowerSource: context?.PowerSource ?? "Unknown",
            RuntimeWarnings: runtimeWarnings,
            CpuPower: cpuPowerSection,
            GpuDisplay: gpuDisplaySection,
            FansThermal: fansThermalSection,
            BatteryAc: batteryAcSection,
            LightingEc: lightingEcSection,
            TelemetryBackend: telemetryBackend,
            EcCompatibilityProfile: ecProfile);
    }

    private static bool IsRuntimeLatencyOrTransientWarning(string message) =>
        message.Contains("Slow EC", StringComparison.OrdinalIgnoreCase) ||
        message.Contains("[WRN]", StringComparison.Ordinal);

    private static CpuPowerDiagnosticsSection BuildCpuPowerSection(
        (bool IsInitialized, bool ServiceRunning, string Status, string? Error) driverInfo,
        bool cpuBoostAvailable,
        string boostPolicyName,
        (int? Pl1Watts, int? Pl2Watts, double? TauSeconds, bool? Pl1Enabled, bool? Pl2Enabled, bool? Locked) msrLimits,
        (int? Pl1Watts, int? Pl2Watts, double? TauSeconds, bool? Pl1Enabled, bool? Pl2Enabled, bool? Locked) mmioLimits,
        EcDiagnosticsSnapshot ec,
        DiagnosticHardwareContext? context)
    {
        var interfaces = new List<string>(2);
        if (driverInfo.IsInitialized) interfaces.Add("MSR / MMIO (PreySenseDriver)");
        if (cpuBoostAvailable) interfaces.Add("Windows Power Plan (Boost Policy)");
        return new CpuPowerDiagnosticsSection(
            ConfiguredPl1Watts: context?.ConfiguredPl1Watts,
            ConfiguredPl2Watts: context?.ConfiguredPl2Watts,
            ConfiguredTauSeconds: context?.ConfiguredTauSeconds,
            EcRequestedPl1Watts: ec.EcRequestedPl1Watts,
            EcRequestedPl2Watts: ec.EcRequestedPl2Watts,
            MsrPl1Watts: msrLimits.Pl1Watts,
            MsrPl2Watts: msrLimits.Pl2Watts,
            MsrLocked: msrLimits.Locked,
            MmioPl1Watts: mmioLimits.Pl1Watts,
            MmioPl2Watts: mmioLimits.Pl2Watts,
            MmioLocked: mmioLimits.Locked,
            CpuBoostPolicy: boostPolicyName,
            SoftwarePl1Range: context?.SupportedPl1Range,
            SoftwarePl2Range: context?.SupportedPl2Range,
            SoftwareTauRange: context?.SupportedTauRange,
            FactoryModeLimits: context?.FactoryModeLimits,
            FactoryModeLimitSource: context?.FactoryModeLimitSource,
            AvailableInterfaces: interfaces.Count > 0 ? string.Join(", ", interfaces) : "Unavailable",
            MsrTauSeconds: msrLimits.TauSeconds,
            MmioTauSeconds: mmioLimits.TauSeconds,
            MsrPl1Enabled: msrLimits.Pl1Enabled,
            MsrPl2Enabled: msrLimits.Pl2Enabled,
            MmioPl1Enabled: mmioLimits.Pl1Enabled,
            MmioPl2Enabled: mmioLimits.Pl2Enabled,
            EcRequestedPl1Raw: ec.EcRequestedPl1Raw,
            EcRequestedPl2Raw: ec.EcRequestedPl2Raw,
            EcRequestedPl1Status: ec.EcRequestedPl1Status,
            EcRequestedPl2Status: ec.EcRequestedPl2Status);
    }

    private static GpuDisplayDiagnosticsSection BuildGpuDisplaySection(
        bool hasNvidia,
        int? nvidiaPowerState,
        EcDiagnosticsSnapshot ec,
        (string? VbiosVersion, string? PanelName, string? CurrentRefreshRate, IReadOnlyList<int> SupportedRates, int? DefaultPowerLimitWatts, int? EnforcedPowerLimitWatts, string? PowerRange) details,
        DiagnosticHardwareContext? context)
    {
        string ddsText = context?.IsDdsHardwareSupported == true || context?.IsDdsAvailable == true
            ? "Supported"
            : context?.IsDdsHardwareSupported == false ? "Unsupported" : "Unknown";
        string muxText = context?.IsBiosMuxHardwareSupported == true
            ? "Supported"
            : context?.IsBiosMuxHardwareSupported == false ? "Unsupported" : "Unknown";
        string? supportedRates = details.SupportedRates is { Count: > 0 } ir
            ? string.Join(", ", ir.Select(r => $"{r} Hz"))
            : null;
        return new GpuDisplayDiagnosticsSection(
            CurrentGpuMode: context?.GpuMuxModeName,
            AvailableModes: context?.AvailableGpuModesSummary,
            GpuPowerRange: context?.GpuPowerCapSummary ?? details.PowerRange,
            GpuPowerRangeStatus: !hasNvidia ? "Unsupported" : nvidiaPowerState is > 1 ? "dGPU asleep"
                : nvidiaPowerState != 1 ? "dGPU power state unknown" : "Unavailable",
            VbiosDefaultPowerLimitWatts: details.DefaultPowerLimitWatts,
            FactoryGpuPowerLimitWatts: context?.FactoryGpuPowerLimitWatts,
            ConfiguredGpuPowerLimitWatts: context?.ConfiguredGpuPowerLimitWatts,
            EnforcedGpuPowerLimitWatts: details.EnforcedPowerLimitWatts ?? context?.EnforcedGpuPowerLimitWatts,
            VbiosVersion: details.VbiosVersion ?? (hasNvidia && nvidiaPowerState != 1 ? "dGPU asleep" : null),
            DdsCapability: ddsText,
            BiosMuxCapability: muxText,
            EcVgafDgpuActive: ec.VgafDgpuActive,
            DisplayPanel: details.PanelName,
            CurrentRefreshRate: details.CurrentRefreshRate,
            SupportedRefreshRates: supportedRates);
    }

    private static FansThermalDiagnosticsSection BuildFansThermalSection(
        EcDiagnosticsSnapshot ec,
        string telemetryBackend,
        DiagnosticHardwareContext? context)
    {
        int? verifiedCpu = ec.CpuTemperatureC is > 0 ? ec.CpuTemperatureC : context?.CpuTemperatureC is > 0 ? context.CpuTemperatureC : null;
        int? verifiedGpu = ec.GpuTemperatureC is > 0 ? ec.GpuTemperatureC : context?.GpuTemperatureC is > 0 ? context.GpuTemperatureC : null;
        var temps = new List<string>(2);
        if (ec.CpuTemperatureC is int ect and > 0) temps.Add($"CPU {ect} °C (EC CTMP)");
        else if (context?.CpuTemperatureC is int ct and > 0) temps.Add($"CPU {ct} °C");
        if (ec.GpuTemperatureC is int egt and > 0) temps.Add($"GPU {egt} °C (EC GTMP)");
        else if (context?.GpuTemperatureC is int gt and > 0) temps.Add($"GPU {gt} °C");
        string? coolBoost = context?.CoolBoostSupported switch
        {
            true => context.CoolBoostEnabled == true ? "Supported (On)" : "Supported (Off)",
            false => "Unsupported",
            _ => null
        };
        var factory = context?.BundledFanTable;
        var live = context?.LiveFanTable;
        int? stage = ec.ActiveFanStage;
        bool stageKnown = stage is >= 0 and < 12;
        string liveStatus = live is not null ? "Live EC XRAM"
            : context?.NativeFanTableActive == true ? "Native table active (snapshot unavailable)"
            : "Unavailable";
        string? nativeStatus = context?.NativeFanTableSupported switch
        {
            true => context.NativeFanTableActive ? "Enabled" : "Disabled",
            false => "Unsupported",
            _ => null
        };
        int? RequestedRpm(bool gpu)
        {
            if (!stageKnown || live is null)
                return null;
            int? applied = gpu ? context?.FanAppliedGpuPercent : context?.FanAppliedCpuPercent;
            return applied is int percent
                ? live.EstimateCustomTargetRpm(stage!.Value, percent, gpu)
                : live.FactoryTargetRpm(stage!.Value, gpu);
        }
        return new FansThermalDiagnosticsSection(
            FanControlBackend: context?.FanControlBackend,
            FactoryReferenceSource: context?.FanFactoryReferenceSource,
            CoolingVariant: context?.FanCoolingVariantBit is int variant ? $"Variant {variant}" : null,
            CoolingVariantBit: context?.FanCoolingVariantBit,
            CoolingVariantSource: context?.FanCoolingVariantSource ?? FanVariantSource.None,
            CoolingVariantRawDetails: context?.FanVariantDetectionSource,
            FactoryMaxCpuRpm: context?.FanFactoryMaxCpuRpm,
            FactoryMaxGpuRpm: context?.FanFactoryMaxGpuRpm,
            MeasuredMaxCpuRpm: context?.FanMeasuredMaxCpuRpm,
            MeasuredMaxGpuRpm: context?.FanMeasuredMaxGpuRpm,
            ActiveFanStage: ec.ActiveFanStage,
            CurrentCpuRpm: ec.CpuFanRpm,
            CurrentGpuRpm: ec.GpuFanRpm,
            StageTargetCpuRpm: stageKnown ? factory?.FactoryTargetRpm(stage!.Value) : null,
            StageTargetGpuRpm: stageKnown ? factory?.FactoryTargetRpm(stage!.Value, gpu: true) : null,
            RequestedCpuRpm: RequestedRpm(false),
            RequestedGpuRpm: RequestedRpm(true),
            SupportedFanModes: context?.SupportedFanModes,
            CoolBoostStatus: coolBoost,
            LiveTableSourceStatus: liveStatus,
            NativeFanControlStatus: nativeStatus,
            VerifiedTemperaturesSummary: temps.Count > 0 ? string.Join(" / ", temps) : null,
            TelemetryBackend: telemetryBackend,
            ConfiguredFanBackend: context?.ConfiguredFanBackend ?? context?.FanControlBackend)
        {
            VerifiedCpuTemperatureC = verifiedCpu,
            VerifiedGpuTemperatureC = verifiedGpu
        };
    }

    private static BatteryAcDiagnosticsSection BuildBatteryAcSection(
        string model,
        AdapterPowerLimitProfile? adapterProfile,
        int batteryLimitPercent,
        (int? DesignMwh, int? FullChargeMwh, int? CycleCount) batteryHealth,
        EcDiagnosticsSnapshot ec,
        (int? Pl1Watts, int? Pl2Watts, bool? Locked) hostPlatformMsr,
        DiagnosticHardwareContext? context)
    {
        double? healthPct = batteryHealth.DesignMwh is > 0 && batteryHealth.FullChargeMwh is > 0
            ? Math.Round(batteryHealth.FullChargeMwh.Value * 100.0 / batteryHealth.DesignMwh.Value, 1)
            : null;
        int? cellDiffMv = ec.BatteryCellVoltagesMv is { Count: >= 2 } cells
            ? cells.Max() - cells.Min()
            : null;
        string? inletLabel = null;
        string? usbContract = null;
        bool? barrelWritable = null;
        string? barrelStatus = null;
        bool hasReadOnlyActpProfile = AdapterPowerLimitService.TryGetReadOnlyDiagnosticProfile(model, out var roActpProfile);

        if (ec.PowerInlet is { Supported: true } inlet)
        {
            inletLabel = EcPowerInletTelemetrySelection.FormatInletLabel(inlet.Inlet, inlet.Contract);
            if (inlet.Inlet == PowerInletKind.UsbCPd)
            {
                var c = inlet.Contract;
                usbContract = c.IsValid
                    ? $"Port {c.ActivePort}: {c.VoltageVolts:0.##} V / {c.CurrentAmps:0.###} A / {c.NegotiatedWatts} W negotiated contract (not instantaneous draw)"
                    : $"Invalid / unavailable ({c.InvalidReason ?? "inconsistent"})";
            }
        }

        if (adapterProfile is null)
        {
            barrelWritable = false;
            bool usbCActive = ec.PowerInlet is { Supported: true, Inlet: PowerInletKind.UsbCPd };
            if (hasReadOnlyActpProfile)
            {
                barrelStatus = usbCActive
                    ? $"Read-only {roActpProfile.PlatformName} ACTP diagnostics only (no verified writable profile); USB-C PD active"
                    : $"Read-only {roActpProfile.PlatformName} ACTP diagnostics only (no verified writable profile)";
            }
            else
            {
                barrelStatus = usbCActive
                    ? "No verified ACTP / ProjectHook profile for this model (read-only); USB-C PD active"
                    : "No verified ACTP / ProjectHook profile for this model (read-only)";
            }
        }
        else if (context is null || context.IsAdapterPowerLimitAvailable is null)
        {
            // Standalone Collect, or UI-backed collection before EnsureAdapterPowerLimitProbedAsync.
            // Never treat a missing probe as writable.
            barrelWritable = null;
            barrelStatus = context is null
                ? "ACTP runtime capability not supplied"
                : "ACTP capability has not been probed yet";
        }
        else if (context.IsAdapterPowerLimitAvailable == false)
        {
            barrelWritable = false;
            barrelStatus = "ACTP register access is unavailable to the runtime";
        }
        else
        {
            // Available == true after a completed ACTP register probe.
            var applicability = AdapterPowerLimitService.EvaluateBarrelPresetApplicability(
                adapterProfile, ec.PowerInlet);
            barrelWritable = applicability.CanApply;
            barrelStatus = applicability.Reason;
        }

        return new BatteryAcDiagnosticsSection(
            FactoryAdapterWatts: adapterProfile?.FactoryDefaultWatts,
            ConfiguredAdapterLimitWatts: context?.ConfiguredAdapterLimitWatts,
            RawActpCode: ec.RawActpCode,
            EcActpPowerClassWatts: adapterProfile is not null && ec.RawActpCode is byte code &&
                AdapterPowerLimitService.TryDecodeCode(adapterProfile.Presets, code, out int watts)
                    ? watts : ec.AdapterWattageWatts,
            FirmwareCalculatedAdapterWatts: ec.FirmwareCalculatedAdapterWatts,
            ChargerInputCurrentRegister: ec.ChargerInputCurrentRegister,
            PlatformPeciLimit08C2Raw: ec.PlatformPeciLimit08C2Raw,
            PlatformPeciLimit08C4Raw: ec.PlatformPeciLimit08C4Raw,
            PlatformPeciLimit08C6Raw: ec.PlatformPeciLimit08C6Raw,
            HybridPeciLimit05A4Raw: ec.HybridPeciLimit05A4Raw,
            HostMsr65cPl1Watts: hostPlatformMsr.Pl1Watts,
            HostMsr65cPl2Watts: hostPlatformMsr.Pl2Watts,
            HostMsr65cLocked: hostPlatformMsr.Locked,
            HybridPowerThrottled: ec.HybridPowerThrottled,
            BatteryChargeLimitPercent: batteryLimitPercent,
            DesignCapacityMwh: batteryHealth.DesignMwh,
            FullChargeCapacityMwh: batteryHealth.FullChargeMwh,
            BatteryHealthPercent: healthPct,
            BatteryTemperatureC: ec.BatteryTemperatureC,
            BatteryVoltageMv: ec.BatteryVoltageMv,
            BatteryCurrentMa: ec.BatteryCurrentMa,
            CellVoltagesMv: ec.BatteryCellVoltagesMv is { Count: > 0 } list ? list : null,
            CellVoltageDifferenceMv: cellDiffMv,
            CycleCount: batteryHealth.CycleCount,
            ActivePowerInlet: inletLabel,
            UsbCContractSummary: usbContract,
            BarrelAdapterPresetWritable: barrelWritable,
            BarrelAdapterPresetStatus: barrelStatus,
            EcRequestedPl1Watts: ec.EcRequestedPl1Watts,
            EcRequestedPl2Watts: ec.EcRequestedPl2Watts,
            EcRequestedPl1Raw: ec.EcRequestedPl1Raw,
            EcRequestedPl2Raw: ec.EcRequestedPl2Raw,
            EcRequestedPl1Status: ec.EcRequestedPl1Status,
            EcRequestedPl2Status: ec.EcRequestedPl2Status);
    }

    private static string BuildTelemetryBackendSummary(
        EcDiagnosticsSnapshot ec,
        bool? hasGamingWmi,
        bool hasNvidia,
        bool driverInitialized)
    {
        var backends = new List<string>(4);
        if (!string.IsNullOrWhiteSpace(ec.AccessMechanism))
            backends.Add(ec.AccessMechanism);
        if (hasGamingWmi == true)
            backends.Add("WMI");
        if (hasNvidia)
            backends.Add("NVML");
        if (driverInitialized)
            backends.Add("MSR / MMIO");
        return backends.Count > 0 ? string.Join(" / ", backends) : "Unavailable";
    }

    private static string ResolveEcCompatibilityProfile(
        FanReferenceIdentity identity,
        DiagnosticHardwareContext? context)
    {
        if (!string.IsNullOrWhiteSpace(context?.EcCompatibilityProfile))
            return context.EcCompatibilityProfile;

        if (identity.Model is string model && identity.BoardProduct is string board &&
            AcerModel.RecognizePlatform(model, board) is string platform)
            return $"{platform} (recognized platform)";

        var resolution = FanReferenceResolver.Resolve(identity);
        return resolution.HasVerifiedReference || resolution.HasReadOnlyPreview
            ? resolution.ReferenceSource : "Unverified / Generic";
    }

    private static LightingEcDiagnosticsSection BuildLightingEcSection(
        string ecFwVersion,
        string ecProfile,
        EcDiagnosticsSnapshot ec,
        AcerEcHidBacklight.Status? ecHidKbd,
        DiagnosticHardwareContext? context)
    {
        var regs = ec.BacklightRegisters;
        int? ecHidBri = ecHidKbd?.Brightness;
        int? ecCompareBri = regs?.PwmBrightnessPercent ?? ecHidBri;
        string? syncStatus = null;
        if (context?.UsesEcBacklightBrightness == false)
            syncStatus = "Separate RGB transport";
        else if (ecCompareBri is int ecBri && context?.ConfiguredRgbBrightness is int cfgBri)
        {
            syncStatus = ecBri == cfgBri ? "Synchronized" : $"Mismatch (EC {ecBri}% vs Config {cfgBri}%)";
        }
        string? timeoutOwner = context?.BacklightTimeoutOwner
            ?? (context?.BacklightTimeoutSeconds == 0 ? "Always On" : null);
        return new LightingEcDiagnosticsSection(
            EcChipId: ec.EcChipId,
            EcFirmwareVersion: ecFwVersion,
            EcAccessMechanism: ec.AccessMechanism,
            UmasFlag: ec.UmasFlag,
            LightingDevices: context?.LightingDeviceSummaries,
            SupportedTransports: context?.LightingTransportsSummary,
            EcReportedBrightness: ecHidBri,
            ConfiguredRgbBrightness: context?.ConfiguredRgbBrightness,
            BrightnessSourceLabel: context?.BrightnessSourceLabel,
            BacklightTimeoutSeconds: context?.BacklightTimeoutSeconds,
            BrightnessSyncStatus: syncStatus,
            EcBrightnessStep: regs?.BrightnessStep,
            EcPwmBrightness: regs?.PwmBrightnessPercent,
            EcBacklightEnabled: regs?.EnabledFlag ?? ecHidKbd?.Enabled,
            EcBacklightActive: regs?.ActiveFlag,
            EcTimeoutSeconds: regs?.ConfiguredTimeoutSeconds ?? ecHidKbd?.TimeoutSeconds,
            EcRemainingCountdownSeconds: regs?.RemainingCountdownSeconds,
            EcWakeReloadFlag: regs?.WakeReloadFlag,
            BacklightTimeoutOwner: timeoutOwner,
            EcCompatibilityProfile: ecProfile);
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
        if (hasNvidia && context?.GpuPowerCapUnavailableReason is { Length: > 0 } reason &&
            nvidiaPowerState is null or 1)
            return new("GpuPowerLimit", DiagnosticCapabilityStatus.Unavailable, DiagnosticReportSanitizer.Sanitize(reason));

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
        string model,
        AdapterPowerLimitProfile? profile,
        (bool IsInitialized, bool ServiceRunning, string Status, string? Error) driverInfo,
        DiagnosticHardwareContext? context)
    {
        if (profile is null)
        {
            if (AdapterPowerLimitService.TryGetReadOnlyDiagnosticProfile(model, out var roProfile))
            {
                return new("AcAdapterPowerLimit", DiagnosticCapabilityStatus.Unsupported,
                    $"Read-only diagnostics only ({roProfile.PlatformName}, {roProfile.RegisterName} @ 0x{roProfile.ActpPhysicalAddress:X8}, boot policy 0x{roProfile.BootPolicyWattageXramAddress:X4}, charger 0x{roProfile.ChargerInputCurrentXramAddress:X4}); live ACTP apply and restoration remain unverified");
            }

            return new("AcAdapterPowerLimit", DiagnosticCapabilityStatus.Unsupported,
                "No verified Quanta ACTP / Compal ProjectHook firmware profile (model is a hint; family expansion needs community probe evidence)");
        }

        string profileDetail =
            $"{profile.PlatformName} ({profile.RegisterName} @ 0x{profile.PhysicalAddress:X8}); EC preset register only — electrical draw / PSYS not verified";

        // ACTP support requires verified register access, not merely a generic PreySense driver.
        if (context?.IsAdapterPowerLimitAvailable == true)
            return new("AcAdapterPowerLimit", DiagnosticCapabilityStatus.Supported, profileDetail);

        if (context?.IsAdapterPowerLimitAvailable == false)
        {
            string reason = driverInfo.IsInitialized
                ? "ACTP register access is unavailable to the runtime"
                : "driver unavailable";
            return new("AcAdapterPowerLimit", DiagnosticCapabilityStatus.Unavailable, $"{profileDetail}; {reason}");
        }

        if (context is not null)
        {
            return new("AcAdapterPowerLimit", DiagnosticCapabilityStatus.Unknown,
                $"{profileDetail}; ACTP capability has not been probed");
        }

        // Standalone Collect without ViewModel context: do not infer support from driver init alone.
        return new("AcAdapterPowerLimit", DiagnosticCapabilityStatus.Unknown,
            $"{profileDetail}; ACTP runtime capability not supplied");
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
        sb.AppendLine($"| Motherboard | {EscapeMarkdownCell(report.Motherboard)} |");
        sb.AppendLine($"| BIOS / EC Firmware | {EscapeMarkdownCell(report.BiosVersion)} / {EscapeMarkdownCell(report.EcFirmwareVersion)} |");
        sb.AppendLine($"| Active Mode / Power Source | {EscapeMarkdownCell(report.ActivePerformanceMode)} / {EscapeMarkdownCell(report.PowerSource)} |");
        sb.AppendLine($"| Windows Version | {EscapeMarkdownCell(report.WindowsVersion)} |");
        sb.AppendLine($"| CPU | {EscapeMarkdownCell(report.CpuModel)} |");
        sb.AppendLine($"| GPU | {EscapeMarkdownCell(string.Join(", ", report.GpuModels))} |");
        sb.AppendLine($"| Hardware Access Driver | {EscapeMarkdownCell(report.DriverStatus)} |");
        sb.AppendLine($"| Telemetry Backend | {EscapeMarkdownCell(report.TelemetryBackend ?? "—")} |");
        sb.AppendLine($"| EC Compatibility Profile | {EscapeMarkdownCell(report.EcCompatibilityProfile ?? "—")} |");
        sb.AppendLine($"| Supported Performance Modes | {EscapeMarkdownCell(string.Join(", ", report.SupportedPerformanceModes))} |");
        sb.AppendLine();

        if (report.CpuPower is { } cpu)
        {
            sb.AppendLine("### CPU & Power Limits");
            sb.AppendLine();
            sb.AppendLine("| Field | Value |");
            sb.AppendLine("| --- | --- |");
            sb.AppendLine($"| Configured PL1 / PL2 / Tau | {FmtWatts(cpu.ConfiguredPl1Watts)} / {FmtWatts(cpu.ConfiguredPl2Watts)} / {(cpu.ConfiguredTauSeconds is int t ? CpuPowerLimitConfiguration.FormatTauSelection(t) : "Unavailable")} |");
            sb.AppendLine($"| EC-Requested PL1 / PL2 | {FormatEcRequestedPower(cpu.EcRequestedPl1Watts, cpu.EcRequestedPl1Raw, cpu.EcRequestedPl1Status)} / {FormatEcRequestedPower(cpu.EcRequestedPl2Watts, cpu.EcRequestedPl2Raw, cpu.EcRequestedPl2Status)} |");
            sb.AppendLine($"| MSR PL1 / PL2 / Tau (Enabled / Lock) | {FmtWatts(cpu.MsrPl1Watts)} / {FmtWatts(cpu.MsrPl2Watts)} / {(cpu.MsrTauSeconds is double mt ? $"{mt:0.##} s" : "—")} ({FmtEnablePair(cpu.MsrPl1Enabled, cpu.MsrPl2Enabled)} / {(cpu.MsrLocked is bool ml ? (ml ? "Locked" : "Unlocked") : "—")}) |");
            sb.AppendLine($"| MMIO PL1 / PL2 / Tau (Enabled / Lock) | {FmtWatts(cpu.MmioPl1Watts)} / {FmtWatts(cpu.MmioPl2Watts)} / {(cpu.MmioTauSeconds is double mmt ? $"{mmt:0.##} s" : "—")} ({FmtEnablePair(cpu.MmioPl1Enabled, cpu.MmioPl2Enabled)} / {(cpu.MmioLocked is bool mml ? (mml ? "Locked" : "Unlocked") : "—")}) |");
            sb.AppendLine($"| CPU Boost Policy | {EscapeMarkdownCell(cpu.CpuBoostPolicy ?? "—")} |");
            sb.AppendLine($"| Software Adjustment Range | {EscapeMarkdownCell(cpu.SoftwarePl1Range ?? "—")} / {EscapeMarkdownCell(cpu.SoftwareTauRange ?? "—")} |");
            sb.AppendLine($"| Available Interfaces | {EscapeMarkdownCell(cpu.AvailableInterfaces ?? "—")} |");
            sb.AppendLine();
        }

        if (report.CpuPower is { FactoryModeLimits.Count: > 0 } factory)
        {
            sb.AppendLine("#### Factory Mode Limits");
            sb.AppendLine($"Captured source: {EscapeMarkdownCell(factory.FactoryModeLimitSource ?? "Unknown")}. Capture power source and operating conditions were not recorded.");
            sb.AppendLine();
            sb.AppendLine("| Mode | PL1 | PL2 |");
            sb.AppendLine("| --- | ---: | ---: |");
            foreach (var mode in factory.FactoryModeLimits)
                sb.AppendLine($"| {EscapeMarkdownCell(mode.Mode)} | {FmtWatts(mode.Pl1Watts)} | {FmtWatts(mode.Pl2Watts)} |");
            sb.AppendLine();
        }

        if (report.GpuDisplay is { } gpu)
        {
            sb.AppendLine("### GPU & Display");
            sb.AppendLine();
            sb.AppendLine("| Field | Value |");
            sb.AppendLine("| --- | --- |");
            sb.AppendLine($"| Current / Available GPU Modes | {EscapeMarkdownCell(gpu.CurrentGpuMode ?? "—")} ({EscapeMarkdownCell(gpu.AvailableModes ?? "—")}) |");
            sb.AppendLine($"| GPU Power Range | {EscapeMarkdownCell(gpu.GpuPowerRange ?? gpu.GpuPowerRangeStatus ?? "Unavailable")} |");
            sb.AppendLine($"| Factory GPU Limit | {FmtWatts(gpu.FactoryGpuPowerLimitWatts)} |");
            sb.AppendLine($"| Configured GPU Limit | {FmtWatts(gpu.ConfiguredGpuPowerLimitWatts)} |");
            sb.AppendLine($"| Enforced GPU Limit | {FmtWatts(gpu.EnforcedGpuPowerLimitWatts)} |");
            sb.AppendLine($"| vBIOS Default GPU Limit | {FmtWatts(gpu.VbiosDefaultPowerLimitWatts)} |");
            sb.AppendLine($"| vBIOS Version | {EscapeMarkdownCell(gpu.VbiosVersion ?? "—")} |");
            sb.AppendLine($"| DDS / BIOS MUX | {EscapeMarkdownCell(gpu.DdsCapability ?? "—")} / {EscapeMarkdownCell(gpu.BiosMuxCapability ?? "—")} |");
            sb.AppendLine($"| EC VGAF (dGPU Power State) | {(gpu.EcVgafDgpuActive is bool v ? (v ? "Awake (1)" : "Asleep (0)") : "—")} |");
            if (gpu.DisplayPanel is { } panel)
                sb.AppendLine($"| Display Panel ID | {EscapeMarkdownCell(panel)} |");
            if (gpu.CurrentRefreshRate is { } currentRate)
                sb.AppendLine($"| Current Refresh Rate | {EscapeMarkdownCell(currentRate)} |");
            if (gpu.SupportedRefreshRates is { } supportedRates)
                sb.AppendLine($"| Supported Refresh Rates | {EscapeMarkdownCell(supportedRates)} |");
            sb.AppendLine();
        }

        if (report.FansThermal is { } fans)
        {
            sb.AppendLine("### Fans & Thermal");
            sb.AppendLine();
            sb.AppendLine("| Field | Value |");
            sb.AppendLine("| --- | --- |");
            sb.AppendLine($"| Factory Reference Source | {EscapeMarkdownCell(fans.FactoryReferenceSource ?? "Unavailable")} |");
            sb.AppendLine($"| Configured / Active Fan Backend | {EscapeMarkdownCell(fans.ConfiguredFanBackend ?? "—")} / {EscapeMarkdownCell(fans.FanControlBackend ?? "—")} |");
            sb.AppendLine($"| Reference Source | {EscapeMarkdownCell(fans.FactoryReferenceSource ?? "—")} |");
            sb.AppendLine($"| Cooling Variant | {EscapeMarkdownCell(fans.CoolingVariant ?? "—")} ({EscapeMarkdownCell(fans.CoolingVariantRawDetails ?? "—")}) |");
            sb.AppendLine($"| Factory Max RPM (CPU / GPU) | {FmtRpm(fans.FactoryMaxCpuRpm)} / {FmtRpm(fans.FactoryMaxGpuRpm)} |");
            sb.AppendLine($"| Measured Max RPM (CPU / GPU) | {FmtRpm(fans.MeasuredMaxCpuRpm)} / {FmtRpm(fans.MeasuredMaxGpuRpm)} |");
            sb.AppendLine($"| Active Stage / Current RPM | {(fans.ActiveFanStage is int st ? st.ToString(CultureInfo.InvariantCulture) : "—")} ({FmtRpm(fans.CurrentCpuRpm)} / {FmtRpm(fans.CurrentGpuRpm)}) |");
            sb.AppendLine($"| Factory Stage Target RPM | {FmtRpm(fans.StageTargetCpuRpm)} / {FmtRpm(fans.StageTargetGpuRpm)} |");
            sb.AppendLine($"| Requested RPM (estimated) | {FmtRpm(fans.RequestedCpuRpm)} / {FmtRpm(fans.RequestedGpuRpm)} |");
            sb.AppendLine($"| CoolBoost / Live Table / Firmware Fan Control | {EscapeMarkdownCell(fans.CoolBoostStatus ?? "—")} / {EscapeMarkdownCell(fans.LiveTableSourceStatus ?? "—")} / {EscapeMarkdownCell(fans.NativeFanControlStatus ?? "—")} |");
            if (fans.MacanLiveTable is { } macanTable)
                sb.AppendLine($"| Macan factory table readback | {EscapeMarkdownCell(macanTable)} |");
            sb.AppendLine($"| Verified Temperatures | {EscapeMarkdownCell(fans.VerifiedTemperaturesSummary ?? "—")} |");
            sb.AppendLine();
        }

        if (report.BatteryAc is { } bat)
        {
            sb.AppendLine("### Battery & AC Adapter");
            sb.AppendLine();
            sb.AppendLine("| Field | Value |");
            sb.AppendLine("| --- | --- |");
            sb.AppendLine($"| Active Power Inlet | {EscapeMarkdownCell(bat.ActivePowerInlet ?? "—")} |");
            sb.AppendLine($"| USB-C Negotiated Contract | {EscapeMarkdownCell(bat.UsbCContractSummary ?? "—")} |");
            sb.AppendLine($"| Factory / Configured Barrel Adapter Limit | {FmtWatts(bat.FactoryAdapterWatts)} / {FmtWatts(bat.ConfiguredAdapterLimitWatts)} |");
            sb.AppendLine($"| Barrel ACTP Preset Writable | {(bat.BarrelAdapterPresetWritable is bool bw ? (bw ? "Yes" : "No") : "—")} ({EscapeMarkdownCell(bat.BarrelAdapterPresetStatus ?? "—")}) |");
            string actpClassText = bat.EcActpPowerClassWatts is int aw
                ? $"{aw} W"
                : bat.RawActpCode is not null
                    ? "Unverified decode"
                    : "—";
            sb.AppendLine($"| EC ACTP Class / Fw Barrel Label (0x012E boot/policy; not live ACTP) | {actpClassText} ({(bat.RawActpCode is byte rc ? $"0x{rc:X2}" : "—")}) / {FmtWatts(bat.FirmwareCalculatedAdapterWatts)} |");
            sb.AppendLine($"| Charger InputCurrent staging (0x05DE) | {(bat.ChargerInputCurrentRegister is int ic ? $"{ic} (firmware table units; not proven wall amps)" : "—")} |");
            sb.AppendLine($"| EC-Requested CPU PL1 / PL2 | {FormatEcRequestedPower(bat.EcRequestedPl1Watts, bat.EcRequestedPl1Raw, bat.EcRequestedPl1Status)} / {FormatEcRequestedPower(bat.EcRequestedPl2Watts, bat.EcRequestedPl2Raw, bat.EcRequestedPl2Status)} |");
            static string FmtPeciStaging(int? raw)
            {
                if (raw is not int r)
                    return "—";
                if (r is >= 0 and <= ushort.MaxValue &&
                    EcDiagnosticsReader.TryDecodeEramPowerWatts((ushort)r, out double? watts) == EramPowerReadingStatus.Valid &&
                    watts is double w)
                {
                    return $"{w:0.#} W (raw 0x{r:X4}; EC staging only)";
                }
                return $"Out of range (raw 0x{r:X4}; EC staging only)";
            }
            sb.AppendLine($"| Platform PECI staging 0x08C2 / 0x08C4 / 0x08C6 (requested by EC) | {FmtPeciStaging(bat.PlatformPeciLimit08C2Raw)} / {FmtPeciStaging(bat.PlatformPeciLimit08C4Raw)} / {FmtPeciStaging(bat.PlatformPeciLimit08C6Raw)} |");
            sb.AppendLine($"| Hybrid PECI staging 0x05A4 (requested by EC) | {FmtPeciStaging(bat.HybridPeciLimit05A4Raw)} |");
            string host65c = bat.HostMsr65cPl1Watts is int || bat.HostMsr65cPl2Watts is int
                ? $"{FmtWatts(bat.HostMsr65cPl1Watts)} / {FmtWatts(bat.HostMsr65cPl2Watts)} ({(bat.HostMsr65cLocked is bool lk ? (lk ? "Locked" : "Unlocked") : "—")}; host MSR readback — not proof of EC enforcement)"
                : "— (unread)";
            sb.AppendLine($"| Host MSR 0x65C PLATFORM PL1 / PL2 | {host65c} |");
            string hybridSupp = "—";
            if (bat.HybridPowerThrottled is bool ht)
            {
                hybridSupp = ht ? "Throttle active" : "Inactive";
                if (bat.BatteryCurrentMa is int baSupp && baSupp < -50)
                    hybridSupp += "; battery discharging (supplement)";
                else if (bat.BatteryCurrentMa is int baChg && baChg > 50)
                    hybridSupp += "; battery charging";
            }
            sb.AppendLine($"| Hybrid-Power / Battery Supplementation | {EscapeMarkdownCell(hybridSupp)} |");
            sb.AppendLine($"| Charge Limit | {(bat.BatteryChargeLimitPercent is int cl ? $"{cl}%" : "—")} |");
            sb.AppendLine($"| Design / Full Charge / Health | {(bat.DesignCapacityMwh is int dc ? $"{dc / 1000.0:F2} Wh" : "—")} / {(bat.FullChargeCapacityMwh is int fc ? $"{fc / 1000.0:F2} Wh" : "—")} / {(bat.BatteryHealthPercent is double hp ? $"{hp:F1}%" : "—")} |");
            sb.AppendLine($"| Battery Temp / Voltage / Current | {(bat.BatteryTemperatureC is double bt ? $"{bt:F1} °C" : "—")} / {(bat.BatteryVoltageMv is int bv ? $"{bv / 1000.0:F3} V" : "—")} / {(bat.BatteryCurrentMa is int ba ? $"{ba / 1000.0:F2} A" : "—")} |");
            sb.AppendLine($"| Cell Voltages / Max Diff / Cycle Count | {(bat.CellVoltagesMv is { Count: > 0 } cells ? string.Join(", ", cells.Select(c => $"{c / 1000.0:F3} V")) : "—")} ({(bat.CellVoltageDifferenceMv is int diff ? $"{diff} mV" : "—")}) / {(bat.CycleCount is int cc ? cc.ToString(CultureInfo.InvariantCulture) : "—")} |");
            sb.AppendLine();
        }

        if (report.LightingEc is { } lec)
        {
            sb.AppendLine("### Lighting & Embedded Controller");
            sb.AppendLine();
            sb.AppendLine("| Field | Value |");
            sb.AppendLine("| --- | --- |");
            sb.AppendLine($"| EC Chip / Firmware / Access | {EscapeMarkdownCell(lec.EcChipId ?? "—")} / {EscapeMarkdownCell(lec.EcFirmwareVersion ?? "—")} / {EscapeMarkdownCell(lec.EcAccessMechanism ?? "—")} |");
            sb.AppendLine($"| UMAS Flag (Read-Only) | {(lec.UmasFlag is bool um ? (um ? "1" : "0") : "—")} |");
            sb.AppendLine($"| Lighting Devices | {(lec.LightingDevices is { Count: > 0 } devs ? EscapeMarkdownCell(string.Join(", ", devs)) : "—")} |");
            sb.AppendLine($"| EC HID / Configured Brightness / Timeout | {(lec.EcReportedBrightness is int eb ? $"{eb}%" : "—")} / {(lec.ConfiguredRgbBrightness is int cb ? $"{cb}%" : "—")} / {(lec.BacklightTimeoutSeconds is int to ? (to == 0 ? "Always On" : $"{to} s") : "—")} |");
            if (lec.EcBrightnessStep is int step)
                sb.AppendLine($"| EC Step / PWM / Active / Countdown | {step} / 4, {(lec.EcPwmBrightness is int pwm ? $"{pwm}%" : "—")}, {(lec.EcBacklightActive is bool act ? (act ? "On" : "Off") : "—")}, {(lec.EcRemainingCountdownSeconds is int cd ? $"{cd} s" : "—")} |");
            sb.AppendLine($"| Timeout Owner | {EscapeMarkdownCell(lec.BacklightTimeoutOwner ?? "—")} |");
            sb.AppendLine($"| EC Backlight Timeout | {(lec.EcTimeoutSeconds is int ecTimeout ? (ecTimeout == 0 ? "Always On" : $"{ecTimeout} s") : "Unavailable")} |");
            sb.AppendLine($"| Brightness Sync Status | {EscapeMarkdownCell(lec.BrightnessSyncStatus ?? "—")} |");
            sb.AppendLine();
        }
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

    private static string FormatEcRequestedPower(double? watts, ushort? raw, EramPowerReadingStatus status)
    {
        if (watts is double w)
            return $"{w:0.#} W";
        if (status == EramPowerReadingStatus.OutOfRange || raw is not null)
            return raw is ushort r ? $"Out of range (raw 0x{r:X4})" : "Out of range";
        return "—";
    }

    private static string FmtWatts(int? watts) => watts is int w ? $"{w} W" : "—";
    private static string FmtEnablePair(bool? pl1, bool? pl2) =>
        $"{(pl1 is bool e1 ? (e1 ? "On" : "Off") : "—")}/{(pl2 is bool e2 ? (e2 ? "On" : "Off") : "—")}";
    private static string FmtWattsD(double? watts) => watts is double w ? string.Create(CultureInfo.InvariantCulture, $"{w:F1} W") : "—";
    private static string FmtRpm(int? rpm) => rpm is int r ? $"{r:N0} RPM" : "—";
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

        string fallback = assembly.GetName().Version is { } version ? ReleaseVersion.Format(version) : "unknown";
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
        new AdapterPowerLimitService(() => CpuDriverRuntime.Backend, () => model,
            () => new FanReferenceIdentity(model, ReadBiosVersion(), ReadEcFirmwareVersion())
            {
                BoardProduct = ReadMotherboard()
            }).CurrentProfile;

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
                    "PreySense", RollingFileLogger.DefaultLogFileName);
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

    public string ReadMotherboard() => ReadWmiString("SELECT Product FROM Win32_BaseBoard", "Product");

    public string ReadMacanFanTable() => MacanFanReference.ReadLiveTable(CpuDriverRuntime.Backend);

    public string ReadEcFirmwareVersion()
    {
        try
        {
            using var searcher = new ManagementObjectSearcher("SELECT EmbeddedControllerMajorVersion, EmbeddedControllerMinorVersion FROM Win32_BIOS");
            using var results = searcher.Get();
            foreach (ManagementBaseObject item in results)
            {
                using (item)
                {
                    if (item["EmbeddedControllerMajorVersion"] is byte maj &&
                        item["EmbeddedControllerMinorVersion"] is byte min &&
                        maj != 255 && min != 255)
                        return $"{maj}.{min:D2}";
                }
            }
        }
        catch { }
        return string.Empty;
    }

    public EcDiagnosticsSnapshot ReadEcDiagnostics(string model) =>
        EcDiagnosticsReader.ReadSnapshot(CpuDriverRuntime.Backend, model);

    public (int? Pl1Watts, int? Pl2Watts, bool? Locked) ReadMsrCpuPowerLimits() =>
        CpuDriverRuntime.PowerLimits?.ReadMsrPowerLimits() is { Success: true } snap
            ? (snap.Pl1Watts, snap.Pl2Watts, snap.MsrLocked)
            : default;

    public (int? Pl1Watts, int? Pl2Watts, bool? Locked) ReadMsrPlatformPowerLimits() =>
        CpuDriverRuntime.PowerLimits?.ReadMsrPlatformPowerLimits() is { Success: true } snap
            ? (snap.Pl1Watts, snap.Pl2Watts, snap.MsrLocked)
            : default;

    public (int? Pl1Watts, int? Pl2Watts, double? TauSeconds, bool? Pl1Enabled, bool? Pl2Enabled, bool? Locked) ReadMsrCpuPowerDetails() =>
        CpuDriverRuntime.PowerLimits?.ReadMsrPowerLimits() is { Success: true } snap
            ? (snap.Pl1Watts, snap.Pl2Watts, CpuPowerLimitConfiguration.DecodeTauSeconds(snap.Pl1TauRaw), snap.Pl1Enabled, snap.Pl2Enabled, snap.MsrLocked)
            : default;

    public (int? Pl1Watts, int? Pl2Watts, bool? Locked) ReadMmioCpuPowerLimits()
    {
        if (CpuDriverRuntime.Backend is not { IsInitialized: true } backend ||
            CpuDriverRuntime.PowerLimits is not { } pl ||
            !backend.TryReadMchbar(out ulong mchbar))
            return default;
        var snap = pl.ReadMmioPowerLimits(mchbar);
        return snap.Success ? (snap.Pl1Watts, snap.Pl2Watts, snap.MmioLocked) : default;
    }

    public (int? Pl1Watts, int? Pl2Watts, double? TauSeconds, bool? Pl1Enabled, bool? Pl2Enabled, bool? Locked) ReadMmioCpuPowerDetails()
    {
        if (CpuDriverRuntime.Backend is not { IsInitialized: true } backend ||
            CpuDriverRuntime.PowerLimits is not { } pl ||
            !backend.TryReadMchbar(out ulong mchbar))
            return default;
        var snap = pl.ReadMmioPowerLimits(mchbar);
        return snap.Success
            ? (snap.Pl1Watts, snap.Pl2Watts, CpuPowerLimitConfiguration.DecodeTauSeconds(snap.Pl1TauRaw), snap.Pl1Enabled, snap.Pl2Enabled, snap.MmioLocked)
            : default;
    }

    public string ReadCpuBoostPolicyName()
    {
        var (_, ac, dc) = WindowsCpuBoostPolicy.ReadAvailable();
        return FormatCpuBoostPolicy(ac, dc);
    }

    internal static string FormatCpuBoostPolicy(uint? ac, uint? dc)
    {
        static string Name(uint? mode) => mode switch
        {
            0 => "Disabled",
            1 => "Enabled",
            2 => "Aggressive",
            3 => "Efficient Enabled",
            4 => "Efficient Aggressive",
            5 => "Aggressive at Guaranteed",
            6 => "Efficient Aggressive at Guaranteed",
            null => "Unavailable",
            _ => $"Mode {mode}"
        };
        return ac == dc ? Name(ac) : $"AC: {Name(ac)} / Battery: {Name(dc)}";
    }

    public (int? DesignMwh, int? FullChargeMwh, int? CycleCount) ReadBatteryHealthInfo()
    {
        int? design = null;
        int? full = null;
        int? cycles = null;
        try
        {
            using var s1 = new ManagementObjectSearcher(@"root\WMI", "SELECT DesignedCapacity FROM BatteryStaticData");
            foreach (ManagementBaseObject item in s1.Get())
            {
                using (item)
                {
                    if (item["DesignedCapacity"] is uint d && d is > 0 and <= int.MaxValue) { design = (int)d; break; }
                }
            }
        }
        catch { }
        try
        {
            using var s2 = new ManagementObjectSearcher(@"root\WMI", "SELECT FullChargedCapacity FROM BatteryFullChargedCapacity");
            foreach (ManagementBaseObject item in s2.Get())
            {
                using (item)
                {
                    if (item["FullChargedCapacity"] is uint f && f is > 0 and <= int.MaxValue) { full = (int)f; break; }
                }
            }
        }
        catch { }
        try
        {
            using var s3 = new ManagementObjectSearcher(@"root\WMI", "SELECT CycleCount FROM BatteryCycleCount");
            foreach (ManagementBaseObject item in s3.Get())
            {
                using (item)
                {
                    if (item["CycleCount"] is uint c && c > 0) { cycles = (int)c; break; }
                }
            }
        }
        catch { }
        return (design, full, cycles);
    }

    public (string? VbiosVersion, string? PanelName, string? CurrentRefreshRate, IReadOnlyList<int> SupportedRates, int? DefaultPowerLimitWatts, int? EnforcedPowerLimitWatts, string? PowerRange) ReadGpuDisplayDetails(bool dgpuActive)
    {
        string? vbios = null;
        int? defaultLimitW = null;
        int? enforcedLimitW = null;
        string? powerRange = null;
        if (dgpuActive)
        {
            vbios = PreySense.Gpu.NvmlHelper.GetVbiosVersion(0);
            defaultLimitW = PreySense.Gpu.NvmlHelper.GetGpuDefaultPowerLimitWatts(0);
            if (PreySense.Gpu.NvmlHelper.GetPowerLimitRangeWatts() is { } range)
                powerRange = $"{range.Minimum:g}–{range.Maximum:g} W (NVML)";
            if (PreySense.Gpu.NvmlHelper.GetGpuPowerLimitWatts(0) is float enfW && enfW > 0)
                enforcedLimitW = (int)Math.Round(enfW);
        }
        var (panel, currentHz, rates) = DisplayManager.ReadInternalPanel();
        return (vbios, panel, currentHz > 0 ? $"{currentHz} Hz" : null, rates, defaultLimitW, enforcedLimitW, powerRange);
    }

    public AcerEcHidBacklight.Status? ReadEcHidKeyboardBacklightStatus()
    {
        try
        {
            using var ecHid = new AcerEcHidBacklight();
            return ecHid.TryGet(out var status) ? status : null;
        }
        catch
        {
            return null;
        }
    }

    private static string ReadWmiString(string query, string property)
    {
        try
        {
            using var searcher = new ManagementObjectSearcher(query);
            foreach (ManagementBaseObject item in searcher.Get())
            {
                using (item)
                {
                    if (item[property] is string val && !string.IsNullOrWhiteSpace(val))
                        return val.Trim();
                }
            }
        }
        catch { }
        return string.Empty;
    }
}
