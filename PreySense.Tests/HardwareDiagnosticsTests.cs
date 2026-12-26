using System.Drawing;
using PreySense.Core.Diagnostics;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Gpu;

namespace PreySense.Tests;

[TestClass]
public class HardwareDiagnosticsTests
{
    [TestMethod]
    public void MissingPcfDriverIsDistinctFromGpuTelemetryAndFactoryProfiles()
    {
        var probe = new FakeDiagnosticsProbe { HasNvidia = true, NvidiaPowerState = 1 };
        string reason = GpuPowerCap.DescribePcfUnavailable(-6, "Missing");
        var report = new HardwareDiagnosticsService(probe).Collect(new DiagnosticHardwareContext
        {
            IsModeGpuPowerTuningAvailable = true,
            GpuPowerCapUnavailableReason = reason
        });
        var cap = report.Capabilities.Single(c => c.Key == "GpuPowerLimit");
        Assert.AreEqual(DiagnosticCapabilityStatus.Unavailable, cap.Status);
        Assert.AreEqual(reason, cap.Details);
        Assert.AreNotEqual(reason, report.GpuDisplay!.GpuPowerRange);
    }

    [TestMethod]
    public void AdapterCapabilityDoesNotOverrideFailedRuntimeRegisterQualification()
    {
        var report = new HardwareDiagnosticsService(new FakeDiagnosticsProbe()).Collect(
            new DiagnosticHardwareContext { IsAdapterPowerLimitAvailable = false });

        Assert.AreEqual(DiagnosticCapabilityStatus.Unavailable,
            report.Capabilities.Single(capability => capability.Key == "AcAdapterPowerLimit").Status);
        Assert.IsFalse(report.BatteryAc?.BarrelAdapterPresetWritable);
    }

    [TestMethod]
    public void Collect_RecognizesI51PlatformAlongsideIndependentHardwareEvidence()
    {
        var probe = new FakeDiagnosticsProbe
        {
            Model = "Predator PHN16S-I51",
            Motherboard = "FPACE_PTB",
            BiosVersion = "V1.04",
            EcFirmwareVersion = "1.02",
            AdapterProfile = null,
            MsrPowerLimits = (70, 80, false),
            MmioPowerLimits = (40, 80, false),
            EcSnapshot = new(
                AccessMechanism: "ERAM MMIO (0xFE800500)",
                CpuTemperatureC: 36,
                GpuTemperatureC: 34,
                RawActpCode: 0x08,
                EcRequestedPl1Raw: 0x3002,
                EcRequestedPl2Raw: 0x8002,
                EcRequestedPl1Status: EramPowerReadingStatus.OutOfRange,
                EcRequestedPl2Status: EramPowerReadingStatus.OutOfRange,
                HybridPeciLimit05A4Raw: 0x7807)
        };
        var context = new DiagnosticHardwareContext
        {
            FactoryModeLimitSource = "ERM4",
            FactoryModeLimits = [new("Quiet", 40, 80), new("Turbo", 70, 80)],
            FanControlDetailsSummary = "WMI Boost",
            FanControlBackend = "PercentageBoost (WMI Boost)",
            NativeFanTableSupported = false
        };

        var report = new HardwareDiagnosticsService(probe).Collect(context);
        Assert.AreEqual("FPACE_PTB (recognized platform)", report.EcCompatibilityProfile);
        Assert.AreEqual(report.EcCompatibilityProfile, report.LightingEc!.EcCompatibilityProfile);
        Assert.AreEqual(70, report.CpuPower!.MsrPl1Watts);
        Assert.AreEqual(40, report.CpuPower.MmioPl1Watts);
        Assert.AreEqual("ERM4", report.CpuPower.FactoryModeLimitSource);
        Assert.IsNull(report.CpuPower.EcRequestedPl1Watts);
        Assert.IsNull(report.CpuPower.EcRequestedPl2Watts);
        Assert.AreEqual("PercentageBoost (WMI Boost)", report.FansThermal!.FanControlBackend);
        Assert.AreEqual("Unsupported", report.FansThermal.NativeFanControlStatus);
        Assert.IsNull(report.FansThermal.FactoryMaxCpuRpm);
        Assert.IsFalse(report.BatteryAc!.BarrelAdapterPresetWritable);
        Assert.AreEqual((byte)0x08, report.BatteryAc.RawActpCode);
        Assert.IsNull(report.BatteryAc.EcActpPowerClassWatts);

        string markdown = HardwareDiagnosticsService.FormatMarkdownReport(report);
        StringAssert.Contains(markdown, "| EC Compatibility Profile | FPACE_PTB (recognized platform) |");
        StringAssert.Contains(markdown, "Out of range (raw 0x3002) / Out of range (raw 0x8002)");
        StringAssert.Contains(markdown, "Out of range (raw 0x7807; EC staging only)");
    }

    [TestMethod]
    [DataRow(" phn16s-i51 ", " fpace_ptb ", "FPACE_PTB (recognized platform)")]
    [DataRow("Predator PHN16S-I51", "Unknown", "Unverified / Generic")]
    [DataRow("PHN16S-I51X", "FPACE_PTB", "Unverified / Generic")]
    public void Collect_PlatformIdentityDoesNotDependOnDriverOrFirmwareVersion(
        string model, string board, string expectedProfile)
    {
        var probe = new FakeDiagnosticsProbe
        {
            Model = model,
            Motherboard = board,
            BiosVersion = "V1.05",
            EcFirmwareVersion = "Unknown",
            DriverInfo = (false, false, "CPU driver unavailable.", null),
            AdapterProfile = null
        };

        var report = new HardwareDiagnosticsService(probe).Collect();

        Assert.AreEqual(expectedProfile, report.EcCompatibilityProfile);
        Assert.IsNull(report.CpuPower!.MmioPl1Watts);
        Assert.IsNull(report.CpuPower.FactoryModeLimitSource);
        Assert.IsFalse(report.BatteryAc!.BarrelAdapterPresetWritable);
    }

    private sealed class FakeDiagnosticsProbe : IHardwareDiagnosticsProbe
    {
        public string Manufacturer { get; set; } = "Acer";
        public string Model { get; set; } = "Predator PHN16S-71";
        public string BiosVersion { get; set; } = "V1.28";
        public string Motherboard { get; set; } = "Unknown";
        public string EcFirmwareVersion { get; set; } = "Unknown";
        public string WindowsVersion { get; set; } = "Windows 11 Home 24H2 (Build 26100.1)";
        public (string Version, string Commit) AppVersion { get; set; } = ("3.2.1", "abc12345");
        public string CpuModel { get; set; } = "Intel Core Ultra 9 275HX";
        public IReadOnlyList<string> GpuModels { get; set; } = new[] { "Intel Graphics", "NVIDIA GeForce RTX 5070 Ti Laptop GPU" };
        public (bool IsInitialized, bool ServiceRunning, string Status, string? Error) DriverInfo { get; set; } = (true, true, "CPU driver is ready.", null);
        public bool? GamingWmiExists { get; set; } = true;
        public bool? BatteryWmiExists { get; set; } = true;
        public bool CpuBoostPolicyAvailable { get; set; } = true;
        public AdapterPowerLimitProfile? AdapterProfile { get; set; } = AdapterPowerLimitService.SupportedProfiles[0];
        public bool HasNvidia { get; set; } = true;
        public int? NvidiaPowerState { get; set; } = 1;
        public int BatteryLimitPercent { get; set; } = 80;
        public IReadOnlyList<string> RecentErrors { get; set; } = Array.Empty<string>();

        public EcDiagnosticsSnapshot? EcSnapshot { get; set; }
        public (int? Pl1Watts, int? Pl2Watts, bool? Locked) MsrPowerLimits { get; set; }
        public (int? Pl1Watts, int? Pl2Watts, bool? Locked) MmioPowerLimits { get; set; }
        public bool QueriedActiveGpu { get; private set; }

        public EcDiagnosticsSnapshot ReadEcDiagnostics(string model) =>
            EcSnapshot ?? new(BatteryCellVoltagesMv: Array.Empty<int>());
        public (string? VbiosVersion, string? PanelName, string? CurrentRefreshRate, IReadOnlyList<int> SupportedRates, int? DefaultPowerLimitWatts, int? EnforcedPowerLimitWatts, string? PowerRange)
            ReadGpuDisplayDetails(bool dgpuActive)
        {
            QueriedActiveGpu = dgpuActive;
            return dgpuActive ? ("1.0", null, null, [], 115, 59, "45-140 W (NVML)") : default;
        }

        public string ReadManufacturer() => Manufacturer;
        public string ReadModel() => Model;
        public string ReadBiosVersion() => BiosVersion;
        public string ReadMotherboard() => Motherboard;
        public string ReadEcFirmwareVersion() => EcFirmwareVersion;
        public string ReadWindowsVersion() => WindowsVersion;
        public (string Version, string Commit) ReadApplicationVersion() => AppVersion;
        public string ReadCpuModel() => CpuModel;
        public IReadOnlyList<string> ReadGpuModels() => GpuModels;
        public (bool IsInitialized, bool ServiceRunning, string Status, string? Error) ReadDriverInfo() => DriverInfo;
        public bool? ProbeWmiClassExists(string wmiClass) =>
            wmiClass.Contains("Battery", StringComparison.OrdinalIgnoreCase) ? BatteryWmiExists : GamingWmiExists;
        public bool ReadCpuBoostPolicyAvailable() => CpuBoostPolicyAvailable;
        public AdapterPowerLimitProfile? ReadAdapterPowerLimitProfile(string model) => AdapterProfile;
        public bool HasNvidiaDisplayAdapter() => HasNvidia;
        public int? ReadNvidiaDisplayPowerState() => NvidiaPowerState;
        public int ReadConfiguredBatteryLimitPercent() => BatteryLimitPercent;
        public IReadOnlyList<string> ReadRecentHardwareErrors() => RecentErrors;
        public (int? Pl1Watts, int? Pl2Watts, bool? Locked) ReadMsrCpuPowerLimits() => MsrPowerLimits;
        public (int? Pl1Watts, int? Pl2Watts, bool? Locked) ReadMmioCpuPowerLimits() => MmioPowerLimits;
    }

    [TestMethod]
    public void InternalPanelMatchRequiresTheExactMonitorInstance()
    {
        const string actual = @"DISPLAY\SDC41AB\4&ABC&0&UID123_0";
        const string panel = @"\\?\DISPLAY#SDC41AB#4&ABC&0&UID123#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        const string differentMonitor = @"\\?\DISPLAY#SDC41AB#4&ABC&0&UID456#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        Assert.IsTrue(PreySense.Helpers.DisplayManager.IsSameMonitor(actual, panel));
        Assert.IsFalse(PreySense.Helpers.DisplayManager.IsSameMonitor(actual, differentMonitor));
    }

    private sealed class SpyNoWriteHardwareService : IHardwareService
    {
        public int WriteCalls { get; private set; }

        public PowerSourceKind GetPowerSource() => PowerSourceKind.Ac;
        public byte CurrentPowerMode => 1;
        public bool SetPowerMode(byte mode) { WriteCalls++; return true; }
        public event EventHandler<byte>? PowerModeChanged { add { } remove { } }
        public bool SetFanMode(byte cpuMode, byte gpuMode) { WriteCalls++; return true; }
        public bool SetFanSpeeds(byte cpuPercentage, byte gpuPercentage) { WriteCalls++; return true; }
        public int GetBatteryChargeLimit() => 1;
        public bool SetBatteryChargeLimit(int limitMode) { WriteCalls++; return true; }
        public int? GetGpuMuxMode() => 1;
        public bool SetGpuMuxMode(int muxMode) { WriteCalls++; return true; }
        public bool IsBiosDiscreteGpuActive => false;
        public bool IsDdsAvailable => true;
        public bool IsDdsSupported() => true;
        public DdsStatus? GetDdsStatus() => null;
        public bool HasDdsBlockers() => false;
        public (bool Success, string Message) SetDdsMode(DdsDisplayMode mode) { WriteCalls++; return (true, string.Empty); }
        public void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4) => WriteCalls++;
        public void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4, byte brightness) => WriteCalls++;
        public void SetRgbHardwareEffect(int mode, byte r, byte g, byte b, byte brightness, byte speed, byte direction) => WriteCalls++;
        public void SetCoverLogoLighting(int mode, Color color, byte brightness, byte speed, bool enabled = true) => WriteCalls++;
        public bool SetLcdOverdrive(bool enable) { WriteCalls++; return true; }
        public void SetKbdBacklightTimeoutSeconds(int seconds) => WriteCalls++;
        public int GetUsbChargingLevel() => 0;
        public void SetUsbChargingLevel(int percent) => WriteCalls++;
        public int GetDisplayRefreshRate() => 240;
        public bool SetDisplayRefreshRate(int hz) { WriteCalls++; return true; }
        public List<int> GetSupportedRefreshRates() => new() { 60, 240 };
    }

    [TestMethod]
    public void BoostPolicyDisplaysAvailablePowerSourceWhenTheOtherReadFails()
    {
        Assert.AreEqual("AC: Enabled / Battery: Unavailable", SystemHardwareDiagnosticsProbe.FormatCpuBoostPolicy(1, null));
        Assert.AreEqual("AC: Unavailable / Battery: Disabled", SystemHardwareDiagnosticsProbe.FormatCpuBoostPolicy(null, 0));
        Assert.AreEqual("Enabled", SystemHardwareDiagnosticsProbe.FormatCpuBoostPolicy(1, 1));
        Assert.AreEqual("Unavailable", SystemHardwareDiagnosticsProbe.FormatCpuBoostPolicy(null, null));
    }

    [TestMethod]
    public async Task CollectAsync_PreservesIndependentGpuSourcesAndDoesNotQueryAsleepGpu()
    {
        var probe = new FakeDiagnosticsProbe();
        var service = new HardwareDiagnosticsService(probe);
        var context = new DiagnosticHardwareContext
        {
            FactoryGpuPowerLimitWatts = 70,
            ConfiguredGpuPowerLimitWatts = 65,
            EnforcedGpuPowerLimitWatts = 90,
            FactoryModeLimits = [new("Balanced", 55, 60)],
            FactoryModeLimitSource = "ERM4"
        };
        var report = await service.CollectAsync(context);
        Assert.AreEqual(70, report.GpuDisplay!.FactoryGpuPowerLimitWatts);
        Assert.AreEqual(65, report.GpuDisplay.ConfiguredGpuPowerLimitWatts);
        Assert.AreEqual(59, report.GpuDisplay.EnforcedGpuPowerLimitWatts);
        Assert.AreEqual(115, report.GpuDisplay.VbiosDefaultPowerLimitWatts);
        Assert.AreEqual("45-140 W (NVML)", report.GpuDisplay.GpuPowerRange);
        Assert.Contains("| Balanced | 55 W | 60 W |", HardwareDiagnosticsService.FormatMarkdownReport(report));

        probe.NvidiaPowerState = 4;
        report = await service.CollectAsync();
        Assert.IsFalse(probe.QueriedActiveGpu);
        Assert.IsNull(report.GpuDisplay!.GpuPowerRange);
        Assert.AreEqual("dGPU asleep", report.GpuDisplay.GpuPowerRangeStatus);
        Assert.IsNull(report.CpuPower!.FactoryModeLimits);
    }

    [TestMethod]
    public async Task CollectAsync_SeparatesFanSourcesAndUsesEcPwmAndTimeoutRegisters()
    {
        var table = PreySense.Mode.FactoryFanReference.GetTable(1, 0);
        var probe = new FakeDiagnosticsProbe
        {
            EcSnapshot = new(
                ActiveFanStage: 4,
                CpuTemperatureC: 65,
                CpuFanRpm: 2530,
                GpuFanRpm: 2410,
                BatteryCellVoltagesMv: Array.Empty<int>(),
                BacklightRegisters: new(true, true, 1, 37, 60, 48, false))
        };
        var service = new HardwareDiagnosticsService(probe);
        var report = await service.CollectAsync(new DiagnosticHardwareContext
        {
            BundledFanTable = table,
            LiveFanTable = table,
            FanAppliedCpuPercent = 10,
            CpuTemperatureC = 80,
            GpuTemperatureC = 48,
            NativeFanTableSupported = true,
            NativeFanTableActive = true,
            ConfiguredRgbBrightness = 37,
            BacklightTimeoutSeconds = 45,
            UsesEcBacklightBrightness = true
        });
        var fans = report.FansThermal!;
        Assert.AreEqual("Live EC XRAM", fans.LiveTableSourceStatus);
        Assert.AreEqual(65, fans.VerifiedCpuTemperatureC);
        Assert.AreEqual(48, fans.VerifiedGpuTemperatureC);
        Assert.AreEqual("CPU 65 °C (EC CTMP) / GPU 48 °C", fans.VerifiedTemperaturesSummary);
        Assert.AreEqual("Enabled", fans.NativeFanControlStatus);
        Assert.AreEqual(2530, fans.CurrentCpuRpm);
        Assert.AreEqual(table.FactoryTargetRpm(4), fans.StageTargetCpuRpm);
        Assert.AreEqual(table.EstimateCustomTargetRpm(4, 10), fans.RequestedCpuRpm);
        Assert.AreEqual("Synchronized", report.LightingEc!.BrightnessSyncStatus);
        Assert.AreEqual(45, report.LightingEc.BacklightTimeoutSeconds);
        Assert.AreEqual(60, report.LightingEc.EcTimeoutSeconds);
    }

    [TestMethod]
    public void Sanitizer_Redacts_Pii_Paths_Serials_And_Keys()
    {
        string raw =
            @"Failed loading C:\Users\AliceSmith\AppData\Local\PreySense\preysense.json on DESKTOP-99XYZ " +
            @"with steamgriddb_api_key=sgdb_secret_1234567890, Authorization: Bearer tok_abc123XYZ, " +
            @"SerialNumber=NHQ12AA00123456789, MachineGuid=12345678-1234-1234-1234-1234567890ab, user AliceSmith.";

        string sanitized = DiagnosticReportSanitizer.Sanitize(
            raw,
            userName: "AliceSmith",
            machineName: "DESKTOP-99XYZ",
            userProfilePath: @"C:\Users\AliceSmith",
            localAppDataPath: @"C:\Users\AliceSmith\AppData\Local",
            appDataPath: @"C:\Users\AliceSmith\AppData\Roaming");

        Assert.IsFalse(sanitized.Contains("AliceSmith", StringComparison.OrdinalIgnoreCase));
        Assert.IsFalse(sanitized.Contains("DESKTOP-99XYZ", StringComparison.OrdinalIgnoreCase));
        Assert.IsFalse(sanitized.Contains("sgdb_secret_1234567890", StringComparison.Ordinal));
        Assert.IsFalse(sanitized.Contains("tok_abc123XYZ", StringComparison.Ordinal));
        Assert.IsFalse(sanitized.Contains("NHQ12AA00123456789", StringComparison.Ordinal));
        Assert.IsFalse(sanitized.Contains("12345678-1234-1234-1234-1234567890ab", StringComparison.Ordinal));
    }

    [TestMethod]
    public async Task FormatMarkdownReport_Excludes_Sensitive_Data_And_Renders_Sections()
    {
        var probe = new FakeDiagnosticsProbe
        {
            RecentErrors = new[]
            {
                @"Error at C:\Users\JohnDoe\Documents\preysense.json api_key=MYSECRETKEY999 SerialNumber=SN987654321"
            }
        };

        var service = new HardwareDiagnosticsService(probe);
        var report = await service.CollectAsync(new DiagnosticHardwareContext
        {
            IsHardwareTuningEnabled = true,
            IsAdapterPowerLimitAvailable = true,
            IsModeGpuPowerTuningAvailable = true,
            GpuPowerCapSummary = "45–140 W",
            ActiveGpuMuxMode = 1,
            GpuMuxModeName = "Automatic",
            IsDdsAvailable = true,
            IsRgbAvailable = true,
            LightingDeviceSummaries = new[] { "Per-Key RGB Keyboard" },
            FanControlStateSummary = "FirmwareAuto"
        });

        string markdown = HardwareDiagnosticsService.FormatMarkdownReport(report);

        Assert.Contains("## PreySense Hardware Diagnostics", markdown);
        Assert.Contains("### Interfaces & Capabilities", markdown);
        Assert.Contains("### Initialization Failures & Errors", markdown);
        Assert.Contains("Predator PHN16S-71", markdown);
        Assert.IsFalse(markdown.Contains("JohnDoe", StringComparison.OrdinalIgnoreCase));
        Assert.IsFalse(markdown.Contains("MYSECRETKEY999", StringComparison.Ordinal));
        Assert.IsFalse(markdown.Contains("SN987654321", StringComparison.Ordinal));
    }

    [TestMethod]
    public async Task CollectAsync_Distinguishes_Supported_Unsupported_Unavailable_Unknown()
    {
        // Case 1: Supported & Unavailable (dGPU asleep, driver missing)
        var probeUnavailable = new FakeDiagnosticsProbe
        {
            DriverInfo = (false, false, "Driver service blocked", "Access denied (0x5)"),
            GamingWmiExists = true,
            BatteryWmiExists = false,
            CpuBoostPolicyAvailable = true,
            AdapterProfile = AdapterPowerLimitService.SupportedProfiles[0],
            HasNvidia = true,
            NvidiaPowerState = 4 // D4 asleep
        };

        var report1 = await new HardwareDiagnosticsService(probeUnavailable).CollectAsync(new DiagnosticHardwareContext
        {
            IsHardwareTuningEnabled = false,
            IsAdapterPowerLimitAvailable = false,
            IsModeGpuPowerTuningAvailable = null,
            IsRgbAvailable = false,
            IsDdsAvailable = true
        });

        var caps1 = report1.Capabilities.ToDictionary(c => c.Key, c => c.Status);
        Assert.AreEqual(DiagnosticCapabilityStatus.Supported, caps1["EmbeddedController"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unavailable, caps1["CpuBoostAndPowerLimits"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unavailable, caps1["GpuPowerLimit"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unavailable, caps1["AcAdapterPowerLimit"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Supported, caps1["FanControl"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unsupported, caps1["KeyboardLighting"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unsupported, caps1["BatteryChargeLimit"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unavailable, caps1["MuxDds"]);
        Assert.IsGreaterThan(0, report1.Failures.Count);

        // Case 2: Unknown & Unsupported
        var probeUnknown = new FakeDiagnosticsProbe
        {
            DriverInfo = (false, false, "CPU driver has not been initialized.", null),
            GamingWmiExists = null,
            BatteryWmiExists = null,
            CpuBoostPolicyAvailable = false,
            AdapterProfile = null,
            HasNvidia = false
        };

        var report2 = await new HardwareDiagnosticsService(probeUnknown).CollectAsync(context: null);
        var caps2 = report2.Capabilities.ToDictionary(c => c.Key, c => c.Status);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unknown, caps2["EmbeddedController"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unknown, caps2["CpuBoostAndPowerLimits"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unsupported, caps2["GpuPowerLimit"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unsupported, caps2["AcAdapterPowerLimit"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unknown, caps2["FanControl"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unknown, caps2["KeyboardLighting"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unknown, caps2["BatteryChargeLimit"]);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unsupported, caps2["MuxDds"]);
    }

    [TestMethod]
    public async Task CollectAsync_Performs_Zero_Hardware_Writes()
    {
        var spyHw = new SpyNoWriteHardwareService();
        var probe = new FakeDiagnosticsProbe();
        var service = new HardwareDiagnosticsService(probe);

        _ = await service.CollectAsync(new DiagnosticHardwareContext
        {
            IsHardwareTuningEnabled = true,
            IsDdsAvailable = spyHw.IsDdsAvailable,
            ActiveGpuMuxMode = spyHw.GetGpuMuxMode(),
            IsBiosDiscreteGpuActive = spyHw.IsBiosDiscreteGpuActive
        });

        Assert.AreEqual(0, spyHw.WriteCalls);
    }

    [TestMethod]
    public async Task CollectAsync_Uses_CapabilityStates_And_GpuDiagnosticsSummary()
    {
        var probe = new FakeDiagnosticsProbe
        {
            HasNvidia = true,
            NvidiaPowerState = 1
        };
        var service = new HardwareDiagnosticsService(probe);

        // Pending GPU + Detecting Keyboard Lighting
        var pendingReport = await service.CollectAsync(new DiagnosticHardwareContext
        {
            IsGpuDetectionPending = true,
            GpuDiagnosticsSummary = "Detecting GPU capabilities",
            KeyboardLightingCapabilityState = CapabilitySupportState.Detecting,
            SupportedPerformanceModes = new[] { "Eco", "Balanced", "Performance" }
        });

        var pendingCaps = pendingReport.Capabilities.ToDictionary(c => c.Key);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unknown, pendingCaps["MuxDds"].Status);
        Assert.AreEqual("Detecting GPU capabilities", pendingCaps["MuxDds"].Details);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unknown, pendingCaps["KeyboardLighting"].Status);
        CollectionAssert.AreEqual(new[] { "Eco", "Balanced", "Performance" }, pendingReport.SupportedPerformanceModes.ToArray());

        // Resolved DDS + BIOS MUX and Supported Keyboard Lighting
        var resolvedReport = await service.CollectAsync(new DiagnosticHardwareContext
        {
            IsGpuDetectionPending = false,
            IsDdsHardwareSupported = true,
            IsBiosMuxHardwareSupported = true,
            GpuDiagnosticsSummary = "NVIDIA DDS + BIOS MUX",
            KeyboardLightingCapabilityState = CapabilitySupportState.Supported,
            LightingDeviceSummaries = new[] { "Per-Key RGB Keyboard" }
        });

        var resolvedCaps = resolvedReport.Capabilities.ToDictionary(c => c.Key);
        Assert.AreEqual(DiagnosticCapabilityStatus.Supported, resolvedCaps["MuxDds"].Status);
        Assert.AreEqual("NVIDIA DDS + BIOS MUX", resolvedCaps["MuxDds"].Details);
        Assert.AreEqual(DiagnosticCapabilityStatus.Supported, resolvedCaps["KeyboardLighting"].Status);
        Assert.AreEqual("Per-Key RGB Keyboard", resolvedCaps["KeyboardLighting"].Details);

        // Unsupported DDS/MUX and Unsupported Keyboard Lighting
        var unsupportedReport = await service.CollectAsync(new DiagnosticHardwareContext
        {
            IsGpuDetectionPending = false,
            IsDdsHardwareSupported = false,
            IsBiosMuxHardwareSupported = false,
            GpuDiagnosticsSummary = "No switchable display MUX",
            KeyboardLightingCapabilityState = CapabilitySupportState.Unsupported
        });

        var unsupportedCaps = unsupportedReport.Capabilities.ToDictionary(c => c.Key);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unsupported, unsupportedCaps["MuxDds"].Status);
        Assert.AreEqual("No switchable display MUX", unsupportedCaps["MuxDds"].Details);
        Assert.AreEqual(DiagnosticCapabilityStatus.Unsupported, unsupportedCaps["KeyboardLighting"].Status);
    }

    [TestMethod]
    public async Task CollectAsync_PreservesLegitimateZerosAndPopulatesTimeoutOwnerAndTelemetryBackend()
    {
        var probe = new FakeDiagnosticsProbe
        {
            EcSnapshot = new EcDiagnosticsSnapshot(
                AccessMechanism: "EC MMIO",
                EcChipId: "ITE IT5570",
                UmasFlag: false,
                CpuFanRpm: 0,
                GpuFanRpm: 0,
                ActiveFanStage: 0,
                VgafDgpuActive: false,
                RawActpCode: 0x08,
                AdapterWattageWatts: 230,
                FirmwareCalculatedAdapterWatts: 230,
                EcRequestedPl1Watts: 65,
                EcRequestedPl2Watts: 140,
                PlatformPeciLimit08C2Raw: 0x0960,
                PlatformPeciLimit08C4Raw: 0x0960,
                PlatformPeciLimit08C6Raw: 0x0918,
                HybridPeciLimit05A4Raw: 0x0918,
                ChargerInputCurrentRegister: 5632,
                HybridPowerThrottled: false,
                BatteryVoltageMv: 15400,
                BatteryCellVoltagesMv: new[] { 3850, 3850, 3850, 3850 },
                BatteryCurrentMa: 0,
                BatteryTemperatureC: 30.0,
                BacklightRegisters: new EcBacklightRegisters(
                    EnabledFlag: true,
                    ActiveFlag: false,
                    BrightnessStep: 0,
                    PwmBrightnessPercent: 0,
                    ConfiguredTimeoutSeconds: 0,
                    RemainingCountdownSeconds: 0,
                    WakeReloadFlag: false))
        };
        var service = new HardwareDiagnosticsService(probe);
        var report = await service.CollectAsync(new DiagnosticHardwareContext
        {
            BacklightTimeoutSeconds = 0,
            BacklightTimeoutOwner = "Always On",
            ConfiguredRgbBrightness = 0
        });

        Assert.AreEqual(0, report.FansThermal?.CurrentCpuRpm);
        Assert.AreEqual(0, report.FansThermal?.CurrentGpuRpm);
        Assert.AreEqual(0, report.BatteryAc?.BatteryCurrentMa);
        Assert.AreEqual(0, report.LightingEc?.EcPwmBrightness);
        Assert.AreEqual(0, report.LightingEc?.EcTimeoutSeconds);
        Assert.IsFalse(report.GpuDisplay?.EcVgafDgpuActive);
        Assert.AreEqual("Always On", report.LightingEc?.BacklightTimeoutOwner);
        Assert.IsTrue(report.TelemetryBackend?.Contains("EC MMIO", StringComparison.Ordinal));

        string markdown = HardwareDiagnosticsService.FormatMarkdownReport(report);
        Assert.IsTrue(markdown.Contains("Always On", StringComparison.Ordinal));
        Assert.IsTrue(markdown.Contains("Telemetry Backend", StringComparison.Ordinal));
        Assert.IsTrue(markdown.Contains("EC Compatibility Profile", StringComparison.Ordinal));
        Assert.AreEqual(5632, report.BatteryAc?.ChargerInputCurrentRegister);
        Assert.AreEqual(0x0960, report.BatteryAc?.PlatformPeciLimit08C2Raw);
        Assert.IsTrue(markdown.Contains("Platform PECI staging 0x08C2", StringComparison.Ordinal));
        Assert.IsTrue(markdown.Contains("Host MSR 0x65C PLATFORM", StringComparison.Ordinal));
        Assert.IsTrue(markdown.Contains("firmware table units; not proven wall amps", StringComparison.Ordinal));
    }

    [TestMethod]
    public async Task CollectAsync_UsbCInlet_SeparatesContractFromBarrelActpAndMsr()
    {
        var contract = new UsbCPdContractTelemetry(1, 20.0, 5.0, 100, true);
        var probe = new FakeDiagnosticsProbe
        {
            EcSnapshot = new(
                RawActpCode: 0x08,
                AdapterWattageWatts: 230,
                EcRequestedPl1Watts: 40,
                EcRequestedPl2Watts: 50,
                ChargerInputCurrentRegister: 1728,
                HybridPowerThrottled: false,
                BatteryCurrentMa: 0,
                BatteryCellVoltagesMv: Array.Empty<int>(),
                PowerInlet: new EcPowerInletTelemetry(
                    Supported: true,
                    Inlet: PowerInletKind.UsbCPd,
                    RawSourceCode: 2,
                    RawSourceMirror: 2,
                    SourceMirrorMatches: true,
                    DecisionTraceCode: 0x17,
                    Port0Attached: false,
                    Port1Attached: true,
                    Contract: contract))
        };
        var service = new HardwareDiagnosticsService(probe);
        var report = await service.CollectAsync(new DiagnosticHardwareContext
        {
            ConfiguredAdapterLimitWatts = 230,
            IsAdapterPowerLimitAvailable = true
        });

        Assert.AreEqual("USB-C PD (Port 1, 100 W contract)", report.BatteryAc?.ActivePowerInlet);
        Assert.IsTrue(report.BatteryAc?.UsbCContractSummary?.Contains("100 W negotiated contract", StringComparison.Ordinal));
        Assert.IsTrue(report.BatteryAc?.BarrelAdapterPresetWritable,
            "Predator ACTP remains writable while USB-C is the active inlet.");
        Assert.AreEqual(230, report.BatteryAc?.EcActpPowerClassWatts);
        Assert.AreEqual(40.0, report.BatteryAc?.EcRequestedPl1Watts);
        Assert.AreEqual(50.0, report.BatteryAc?.EcRequestedPl2Watts);

        string markdown = HardwareDiagnosticsService.FormatMarkdownReport(report);
        Assert.IsTrue(markdown.Contains("Active Power Inlet", StringComparison.Ordinal));
        Assert.IsTrue(markdown.Contains("USB-C Negotiated Contract", StringComparison.Ordinal));
        Assert.IsTrue(markdown.Contains("not instantaneous draw", StringComparison.Ordinal));
        Assert.IsTrue(markdown.Contains("Barrel ACTP Preset Writable", StringComparison.Ordinal));
        Assert.IsTrue(markdown.Contains("Host MSR 0x65C PLATFORM", StringComparison.Ordinal));
        Assert.IsTrue(markdown.Contains("Fw Barrel Label (0x012E", StringComparison.Ordinal));
        Assert.IsTrue(markdown.Contains("EC-Requested CPU PL1 / PL2", StringComparison.Ordinal));
    }

    [TestMethod]
    public async Task CollectAsync_OutOfRangeEramPower_PreservesRawBytesAndOmitsInvalidWatts()
    {
        var probe = new FakeDiagnosticsProbe
        {
            EcSnapshot = new(
                EcRequestedPl1Watts: null,
                EcRequestedPl2Watts: null,
                HybridPeciLimit05A4Raw: 0x7807,
                EcRequestedPl1Raw: 0x3002,
                EcRequestedPl2Raw: 0x8002,
                EcRequestedPl1Status: EramPowerReadingStatus.OutOfRange,
                EcRequestedPl2Status: EramPowerReadingStatus.OutOfRange)
        };
        var service = new HardwareDiagnosticsService(probe);
        var report = await service.CollectAsync();

        Assert.IsNull(report.CpuPower?.EcRequestedPl1Watts);
        Assert.IsNull(report.CpuPower?.EcRequestedPl2Watts);
        Assert.AreEqual((ushort)0x3002, report.CpuPower?.EcRequestedPl1Raw);
        Assert.AreEqual((ushort)0x8002, report.CpuPower?.EcRequestedPl2Raw);
        Assert.AreEqual(0x7807, report.BatteryAc?.HybridPeciLimit05A4Raw);
        Assert.AreEqual(EramPowerReadingStatus.OutOfRange, report.CpuPower?.EcRequestedPl1Status);
        Assert.AreEqual(EramPowerReadingStatus.OutOfRange, report.CpuPower?.EcRequestedPl2Status);

        string markdown = HardwareDiagnosticsService.FormatMarkdownReport(report);
        Assert.IsTrue(markdown.Contains("Out of range (raw 0x3002) / Out of range (raw 0x8002)", StringComparison.Ordinal));
        Assert.IsTrue(markdown.Contains("Out of range (raw 0x7807; EC staging only)", StringComparison.Ordinal));
        Assert.IsFalse(markdown.Contains("1536", StringComparison.Ordinal));
        Assert.IsFalse(markdown.Contains("4096", StringComparison.Ordinal));
        Assert.IsFalse(markdown.Contains("3840", StringComparison.Ordinal));
    }
}
