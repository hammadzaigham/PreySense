using System.Drawing;
using PreySense.Core.Diagnostics;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Gpu;

namespace PreySense.Tests;

[TestClass]
public class HardwareDiagnosticsTests
{
    private sealed class FakeDiagnosticsProbe : IHardwareDiagnosticsProbe
    {
        public string Manufacturer { get; set; } = "Acer";
        public string Model { get; set; } = "Predator PHN16S-71";
        public string BiosVersion { get; set; } = "V1.28";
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

        public string ReadManufacturer() => Manufacturer;
        public string ReadModel() => Model;
        public string ReadBiosVersion() => BiosVersion;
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
}
