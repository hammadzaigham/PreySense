using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
using PreySense.Core.Configuration;
using PreySense.Core.Diagnostics;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class AdapterPowerLimitDiagnosticsInitTests
{
    [TestInitialize]
    public void ResetEramDiscoveryCache() => AcerEramRegion.Reset();

    private sealed class FakePhysicalMemory : IPhysicalMemoryByteAccess
    {
        public Dictionary<ulong, byte> Bytes { get; } = new();
        public int WriteCount { get; private set; }

        public bool ReadPhysicalByte(ulong physicalAddress, out byte value) =>
            Bytes.TryGetValue(physicalAddress, out value);

        public bool WritePhysicalByte(ulong physicalAddress, byte value)
        {
            WriteCount++;
            Bytes[physicalAddress] = value;
            return true;
        }

        public void Dispose() { }
    }

    private sealed class FakeDiagnosticsProbe : IHardwareDiagnosticsProbe
    {
        public string Model { get; set; } = "Predator PHN16S-71";
        public AdapterPowerLimitProfile? AdapterProfile { get; set; }
        public EcDiagnosticsSnapshot EcSnapshot { get; set; } = new(BatteryCellVoltagesMv: Array.Empty<int>());
        public (bool IsInitialized, bool ServiceRunning, string Status, string? Error) DriverInfo { get; set; } =
            (true, true, "CPU driver is ready.", null);

        public string ReadManufacturer() => "Acer";
        public string ReadModel() => Model;
        public string ReadBiosVersion() => "V1.28";
        public string ReadWindowsVersion() => "Windows 11";
        public (string Version, string Commit) ReadApplicationVersion() => ("test", "deadbeef");
        public string ReadCpuModel() => "Test CPU";
        public IReadOnlyList<string> ReadGpuModels() => ["Test GPU"];
        public (bool IsInitialized, bool ServiceRunning, string Status, string? Error) ReadDriverInfo() => DriverInfo;
        public bool? ProbeWmiClassExists(string wmiClass) => true;
        public bool ReadCpuBoostPolicyAvailable() => true;
        public AdapterPowerLimitProfile? ReadAdapterPowerLimitProfile(string model) => AdapterProfile;
        public bool HasNvidiaDisplayAdapter() => false;
        public int? ReadNvidiaDisplayPowerState() => null;
        public int ReadConfiguredBatteryLimitPercent() => 100;
        public IReadOnlyList<string> ReadRecentHardwareErrors() => Array.Empty<string>();
        public string ReadMotherboard() => "FTYPE_ARX";
        public string ReadEcFirmwareVersion() => "1.08";
        public EcDiagnosticsSnapshot ReadEcDiagnostics(string model) => EcSnapshot;
    }

    [TestMethod]
    public async Task EnsureAdapterPowerLimitProbedAsync_DiagnosticsFirst_ReportsSupportedWithoutOpeningTuning()
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;

        using var vm = new MainViewModel(new MockHardwareService());
        vm.AdapterPowerLimitServiceFactory = () => new AdapterPowerLimitService(
            () => memory,
            () => "Predator PHN16S-71",
            () => new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08") { BoardProduct = "FTYPE_ARX" });

        // Fresh session: config load only — no Tuning / Mode Settings refresh.
        Assert.IsFalse(vm.HasProbedAdapterPowerLimitCapability);
        Assert.IsNull(vm.AdapterPowerLimitCapabilityState);
        vm.LoadAdapterPowerLimitFromConfig(230);
        Assert.IsFalse(vm.HasProbedAdapterPowerLimitCapability,
            "LoadAdapterPowerLimitFromConfig must not claim ACTP register capability.");

        // Same path Diagnostics uses before BuildHardwareContext.
        await vm.EnsureAdapterPowerLimitProbedAsync();

        Assert.IsTrue(vm.HasProbedAdapterPowerLimitCapability);
        Assert.IsTrue(vm.IsAdapterPowerLimitAvailable);
        Assert.IsNotNull(vm.AdapterPowerLimitCapabilityState);
        Assert.IsTrue(vm.AdapterPowerLimitCapabilityState.Value);
        Assert.AreEqual((byte)0x08, vm.AdapterPowerLimitReadbackCode);
        Assert.AreEqual(230, vm.AdapterPowerLimitReadbackWatts);
        Assert.AreEqual(0, memory.WriteCount, "Diagnostics-first probe must be read-only.");

        var probe = new FakeDiagnosticsProbe
        {
            AdapterProfile = AdapterPowerLimitService.SupportedProfiles[0],
            EcSnapshot = new EcDiagnosticsSnapshot(
                RawActpCode: 0x08,
                AdapterWattageWatts: 230,
                BatteryCellVoltagesMv: Array.Empty<int>(),
                PowerInlet: new EcPowerInletTelemetry(
                    Supported: true,
                    Inlet: PowerInletKind.Barrel,
                    RawSourceCode: 3,
                    RawSourceMirror: 3,
                    SourceMirrorMatches: true,
                    DecisionTraceCode: 0x17,
                    Port0Attached: false,
                    Port1Attached: false,
                    Contract: default))
        };

        var context = new DiagnosticHardwareContext
        {
            IsAdapterPowerLimitAvailable = vm.AdapterPowerLimitCapabilityState,
            ConfiguredAdapterLimitWatts = 230
        };
        var report = await new HardwareDiagnosticsService(probe).CollectAsync(context);

        Assert.AreEqual(DiagnosticCapabilityStatus.Supported,
            report.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit").Status);
        Assert.IsNotNull(report.BatteryAc?.BarrelAdapterPresetWritable);
        Assert.IsTrue(report.BatteryAc.BarrelAdapterPresetWritable.Value);
        Assert.AreEqual(230, report.BatteryAc?.EcActpPowerClassWatts);
        Assert.AreEqual((byte?)0x08, report.BatteryAc?.RawActpCode);
        Assert.AreEqual(0, memory.WriteCount);
    }

    [TestMethod]
    public async Task EnsureAdapterPowerLimitProbedAsync_IsSingleFlightAndTuningRefreshStaysConsistent()
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;

        using var vm = new MainViewModel(new MockHardwareService());
        vm.AdapterPowerLimitServiceFactory = () => new AdapterPowerLimitService(memory, "Predator PHN16S-71");

        var first = vm.EnsureAdapterPowerLimitProbedAsync();
        Assert.AreSame(first, vm.EnsureAdapterPowerLimitProbedAsync());
        await first;

        bool availableBeforeTuning = vm.IsAdapterPowerLimitAvailable;
        byte? codeBefore = vm.AdapterPowerLimitReadbackCode;

        // Opening Tuning refreshes without changing the ACTP slider.
        await vm.RefreshAdapterPowerLimitAsync();

        Assert.AreEqual(availableBeforeTuning, vm.IsAdapterPowerLimitAvailable);
        Assert.AreEqual(codeBefore, vm.AdapterPowerLimitReadbackCode);
        Assert.AreEqual(0, memory.WriteCount);
    }

    [TestMethod]
    public async Task EvaluateAcAdapterPowerLimit_UsesTriStateAndIgnoresGenericDriverInit()
    {
        var profile = AdapterPowerLimitService.SupportedProfiles[0];
        var probe = new FakeDiagnosticsProbe
        {
            AdapterProfile = profile,
            DriverInfo = (true, true, "CPU driver is ready.", null),
            EcSnapshot = new EcDiagnosticsSnapshot(
                RawActpCode: 0x08,
                BatteryCellVoltagesMv: Array.Empty<int>(),
                PowerInlet: new EcPowerInletTelemetry(
                    Supported: true,
                    Inlet: PowerInletKind.Barrel,
                    RawSourceCode: 3,
                    RawSourceMirror: 3,
                    SourceMirrorMatches: true,
                    DecisionTraceCode: 0,
                    Port0Attached: false,
                    Port1Attached: false,
                    Contract: default))
        };
        var service = new HardwareDiagnosticsService(probe);

        var unprobed = await service.CollectAsync(new DiagnosticHardwareContext
        {
            IsAdapterPowerLimitAvailable = null
        });
        Assert.AreEqual(DiagnosticCapabilityStatus.Unknown,
            unprobed.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit").Status);
        Assert.IsNull(unprobed.BatteryAc?.BarrelAdapterPresetWritable);
        StringAssert.Contains(unprobed.BatteryAc?.BarrelAdapterPresetStatus, "not been probed");

        var failed = await service.CollectAsync(new DiagnosticHardwareContext
        {
            IsAdapterPowerLimitAvailable = false
        });
        Assert.AreEqual(DiagnosticCapabilityStatus.Unavailable,
            failed.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit").Status);
        Assert.IsNotNull(failed.BatteryAc?.BarrelAdapterPresetWritable);
        Assert.IsFalse(failed.BatteryAc.BarrelAdapterPresetWritable.Value);
        StringAssert.Contains(failed.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit").Details,
            "ACTP register access is unavailable to the runtime");

        var ok = await service.CollectAsync(new DiagnosticHardwareContext
        {
            IsAdapterPowerLimitAvailable = true
        });
        Assert.AreEqual(DiagnosticCapabilityStatus.Supported,
            ok.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit").Status);
        Assert.IsNotNull(ok.BatteryAc?.BarrelAdapterPresetWritable);
        Assert.IsTrue(ok.BatteryAc.BarrelAdapterPresetWritable.Value);
    }

    [TestMethod]
    public async Task ReadOnlyPh1673Profile_CannotBecomeWritableThroughMissingContextOrDriverFallback()
    {
        Assert.IsTrue(AdapterPowerLimitService.TryGetReadOnlyDiagnosticProfile("Predator PH16-73", out _));

        var probe = new FakeDiagnosticsProbe
        {
            Model = "Predator PH16-73",
            AdapterProfile = null,
            DriverInfo = (true, true, "CPU driver is ready.", null),
            EcSnapshot = new EcDiagnosticsSnapshot(
                RawActpCode: 0x09,
                BatteryCellVoltagesMv: Array.Empty<int>(),
                PowerInlet: new EcPowerInletTelemetry(
                    Supported: true,
                    Inlet: PowerInletKind.Barrel,
                    RawSourceCode: 3,
                    RawSourceMirror: 3,
                    SourceMirrorMatches: true,
                    DecisionTraceCode: 0,
                    Port0Attached: false,
                    Port1Attached: false,
                    Contract: default))
        };

        var withNullCapability = await new HardwareDiagnosticsService(probe).CollectAsync(
            new DiagnosticHardwareContext { IsAdapterPowerLimitAvailable = null });
        Assert.AreEqual(DiagnosticCapabilityStatus.Unsupported,
            withNullCapability.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit").Status);
        Assert.IsNotNull(withNullCapability.BatteryAc?.BarrelAdapterPresetWritable);
        Assert.IsFalse(withNullCapability.BatteryAc.BarrelAdapterPresetWritable.Value);

        var withFalseCapability = await new HardwareDiagnosticsService(probe).CollectAsync(
            new DiagnosticHardwareContext { IsAdapterPowerLimitAvailable = false });
        Assert.AreEqual(DiagnosticCapabilityStatus.Unsupported,
            withFalseCapability.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit").Status);
        Assert.IsNotNull(withFalseCapability.BatteryAc?.BarrelAdapterPresetWritable);
        Assert.IsFalse(withFalseCapability.BatteryAc.BarrelAdapterPresetWritable.Value);
    }

    [TestMethod]
    public async Task EnsureAdapterPowerLimitProbedAsync_AccessFailure_RemainsRetryableWithoutOpeningTuning()
    {
        using var memory = new FakePhysicalMemory();
        // No ACTP byte seeded → register read fails while the model profile is still qualified.
        IPhysicalMemoryByteAccess? provider = null;

        using var vm = new MainViewModel(new MockHardwareService());
        vm.AdapterPowerLimitServiceFactory = () => new AdapterPowerLimitService(
            () => provider,
            () => "Predator PHN16S-71",
            () => new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08") { BoardProduct = "FTYPE_ARX" });

        await vm.EnsureAdapterPowerLimitProbedAsync();

        Assert.IsFalse(vm.HasProbedAdapterPowerLimitCapability,
            "Transient access failures must not permanently cache the ACTP probe.");
        Assert.IsFalse(vm.IsAdapterPowerLimitAvailable);
        Assert.IsNull(vm.AdapterPowerLimitCapabilityState);
        Assert.AreEqual(0, memory.WriteCount);

        var softFailReport = await new HardwareDiagnosticsService(new FakeDiagnosticsProbe
        {
            AdapterProfile = AdapterPowerLimitService.SupportedProfiles[0],
            DriverInfo = (true, true, "CPU driver is ready.", null)
        }).CollectAsync(new DiagnosticHardwareContext
        {
            IsAdapterPowerLimitAvailable = vm.AdapterPowerLimitCapabilityState
        });
        Assert.AreEqual(DiagnosticCapabilityStatus.Unknown,
            softFailReport.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit").Status);

        // Driver/memory becomes available — Diagnostics Ensure must recover without Tuning.
        memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;
        provider = memory;

        await vm.EnsureAdapterPowerLimitProbedAsync();

        Assert.IsTrue(vm.HasProbedAdapterPowerLimitCapability);
        Assert.IsTrue(vm.IsAdapterPowerLimitAvailable);
        Assert.IsNotNull(vm.AdapterPowerLimitCapabilityState);
        Assert.IsTrue(vm.AdapterPowerLimitCapabilityState.Value);
        Assert.AreEqual((byte)0x08, vm.AdapterPowerLimitReadbackCode);
        Assert.AreEqual(0, memory.WriteCount);

        var recovered = await new HardwareDiagnosticsService(new FakeDiagnosticsProbe
        {
            AdapterProfile = AdapterPowerLimitService.SupportedProfiles[0],
            EcSnapshot = new EcDiagnosticsSnapshot(
                RawActpCode: 0x08,
                AdapterWattageWatts: 230,
                BatteryCellVoltagesMv: Array.Empty<int>(),
                PowerInlet: new EcPowerInletTelemetry(
                    Supported: true,
                    Inlet: PowerInletKind.Barrel,
                    RawSourceCode: 3,
                    RawSourceMirror: 3,
                    SourceMirrorMatches: true,
                    DecisionTraceCode: 0x17,
                    Port0Attached: false,
                    Port1Attached: false,
                    Contract: default))
        }).CollectAsync(new DiagnosticHardwareContext
        {
            IsAdapterPowerLimitAvailable = vm.AdapterPowerLimitCapabilityState,
            ConfiguredAdapterLimitWatts = 230
        });
        Assert.AreEqual(DiagnosticCapabilityStatus.Supported,
            recovered.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit").Status);
    }

    [TestMethod]
    public async Task EnsureAdapterPowerLimitProbedAsync_UnsupportedModel_CachesDefinitiveFailure()
    {
        using var vm = new MainViewModel(new MockHardwareService());
        vm.AdapterPowerLimitServiceFactory = () => new AdapterPowerLimitService(
            () => null,
            () => "Generic Laptop",
            () => null);

        await vm.EnsureAdapterPowerLimitProbedAsync();

        Assert.IsTrue(vm.HasProbedAdapterPowerLimitCapability);
        Assert.IsFalse(vm.IsAdapterPowerLimitAvailable);
        Assert.IsNotNull(vm.AdapterPowerLimitCapabilityState);
        Assert.IsFalse(vm.AdapterPowerLimitCapabilityState.Value);

        var again = vm.EnsureAdapterPowerLimitProbedAsync();
        Assert.IsTrue(again.IsCompleted);
        await again;
        Assert.IsFalse(vm.IsAdapterPowerLimitAvailable);
    }

    [TestMethod]
    public async Task ApplyPersistedAdapterPowerLimit_IdentityMiss_DoesNotPermanentlyCacheUnsupported()
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;
        FanReferenceIdentity? identity = null; // startup before fan/EC identity is ready

        string path = Path.Combine(Path.GetTempPath(), $"PreySense-Actp-{Guid.NewGuid():N}.json");
        try
        {
            var store = new ConfigurationService(path);
            store.Update(cfg => cfg.Tuning.AdapterPowerLimitWatts = 230);

            using var vm = new MainViewModel(new MockHardwareService());
            vm.TuningConfigurationStore = store;
            vm.AdapterPowerLimitServiceFactory = () => new AdapterPowerLimitService(
                () => memory,
                () => "Predator PHN16S-71",
                () => identity);

            vm.ApplyPersistedAdapterPowerLimit();

            Assert.IsFalse(vm.HasProbedAdapterPowerLimitCapability,
                "Persisted ACTP restore must not treat a transient identity miss as definitive unsupported.");
            Assert.IsFalse(vm.IsAdapterPowerLimitAvailable);
            Assert.IsNull(vm.AdapterPowerLimitCapabilityState);
            Assert.AreEqual(0, memory.WriteCount);

            identity = new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08") { BoardProduct = "FTYPE_ARX" };

            await vm.EnsureAdapterPowerLimitProbedAsync();

            Assert.IsTrue(vm.HasProbedAdapterPowerLimitCapability);
            Assert.IsTrue(vm.IsAdapterPowerLimitAvailable);
            Assert.IsNotNull(vm.AdapterPowerLimitCapabilityState);
            Assert.IsTrue(vm.AdapterPowerLimitCapabilityState.Value);
            Assert.AreEqual((byte)0x08, vm.AdapterPowerLimitReadbackCode);
            Assert.AreEqual(0, memory.WriteCount);
        }
        finally
        {
            try { File.Delete(path); } catch { /* best-effort temp cleanup */ }
        }
    }

    [TestMethod]
    public void ApplyPersistedAdapterPowerLimit_RestoresConfirmed330W_AndBlocksUnconfirmedLegacyConfig()
    {
        using var memory = new FakePhysicalMemory();
        var identity = new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08") { BoardProduct = "FTYPE_ARX" };

        string path = Path.Combine(Path.GetTempPath(), $"PreySense-ActpRestore-{Guid.NewGuid():N}.json");
        try
        {
            memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;
            var store = new ConfigurationService(path);
            // Version 0 without AdapterPowerLimitConfirmedWatts must still block auto-raising to 330 W.
            store.Update(cfg =>
            {
                cfg.Tuning.AdapterPowerLimitWatts = 330;
                cfg.Tuning.AdapterPowerPresetVersion = 0;
                cfg.Tuning.AdapterPowerLimitConfirmedWatts = null;
            });

            using var vm = new MainViewModel(new MockHardwareService());
            vm.TuningConfigurationStore = store;
            vm.AdapterPowerLimitServiceFactory = () => new AdapterPowerLimitService(
                () => memory,
                () => "Predator PHN16S-71",
                () => identity);

            vm.ApplyPersistedAdapterPowerLimit();
            Assert.AreEqual(0, memory.WriteCount, "Unconfirmed Version 0 330 W config must stay gated.");
            Assert.AreEqual((byte)0x08, memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress]);

            // Explicit user confirmation restores 330 W cleanly on startup/resume.
            store.Update(cfg =>
            {
                cfg.Tuning.AdapterPowerPresetVersion = 1;
                cfg.Tuning.AdapterPowerLimitConfirmedWatts = 330;
            });
            vm.ApplyPersistedAdapterPowerLimit();
            Assert.AreEqual(1, memory.WriteCount);
            Assert.AreEqual((byte)0x09, memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress]);
            Assert.AreEqual(330, vm.AdapterPowerLimitReadbackWatts);

            // Version >= 1 saved 330 W configs (prior to AdapterPowerLimitConfirmedWatts field) also restore cleanly.
            memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;
            store.Update(cfg => cfg.Tuning.AdapterPowerLimitConfirmedWatts = null);
            vm.ApplyPersistedAdapterPowerLimit();
            Assert.AreEqual(2, memory.WriteCount);
            Assert.AreEqual((byte)0x09, memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress]);
        }
        finally
        {
            try { File.Delete(path); } catch { /* best-effort temp cleanup */ }
        }
    }
}
