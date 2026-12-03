using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
using PreySense.Core.Diagnostics;
using PreySense.Core.Hardware;

namespace PreySense.Tests;

[TestClass]
public class ZpcActpDiagnosticsTests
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

    private sealed class FakePh1673DiagnosticsProbe : IHardwareDiagnosticsProbe
    {
        public string Model { get; set; } = "Predator PH16-73";
        public string BiosVersion { get; set; } = "V1.53";
        public string EcFirmwareVersion { get; set; } = "1.05";
        public AdapterPowerLimitProfile? AdapterProfile { get; set; }
        public EcDiagnosticsSnapshot EcSnapshot { get; set; } = new(BatteryCellVoltagesMv: Array.Empty<int>());

        public string ReadManufacturer() => "Acer";
        public string ReadModel() => Model;
        public string ReadBiosVersion() => BiosVersion;
        public string ReadWindowsVersion() => "Windows 11 Home 24H2";
        public (string Version, string Commit) ReadApplicationVersion() => ("3.4.0", "test1234");
        public string ReadCpuModel() => "Intel Core Ultra 9 275HX";
        public IReadOnlyList<string> ReadGpuModels() => ["NVIDIA GeForce RTX 5080 Laptop GPU"];
        public (bool IsInitialized, bool ServiceRunning, string Status, string? Error) ReadDriverInfo() =>
            (true, true, "CPU driver is ready.", null);
        public bool? ProbeWmiClassExists(string wmiClass) => true;
        public bool ReadCpuBoostPolicyAvailable() => true;
        public AdapterPowerLimitProfile? ReadAdapterPowerLimitProfile(string model) => AdapterProfile;
        public bool HasNvidiaDisplayAdapter() => true;
        public int? ReadNvidiaDisplayPowerState() => 1;
        public int ReadConfiguredBatteryLimitPercent() => 80;
        public IReadOnlyList<string> ReadRecentHardwareErrors() => Array.Empty<string>();
        public string ReadMotherboard() => "Emira_ARX";
        public string ReadEcFirmwareVersion() => EcFirmwareVersion;
        public EcDiagnosticsSnapshot ReadEcDiagnostics(string model) => EcSnapshot;
    }

    private static void SeedPredatorErm4(FakePhysicalMemory mem)
    {
        ReadOnlySpan<byte> signature = "Predator"u8;
        for (int i = 0; i < signature.Length; i++)
            mem.Bytes[AcerErm4Table.Phn16s71Base + (ulong)i] = signature[i];
    }

    private static void SeedEubcSource(FakePhysicalMemory mem, byte source, byte mirror, byte pd0, byte pd1)
    {
        ulong eubc = EcDiagnosticsReader.Phn16s71EramBase + EcDiagnosticsReader.EubcOffsetFromEram;
        mem.Bytes[eubc + 0x4D] = source;
        mem.Bytes[eubc + 0x4A] = mirror;
        mem.Bytes[eubc + 0x16] = pd0;
        mem.Bytes[eubc + 0x27] = pd1;
        mem.Bytes[eubc + 0x4C] = 0x17;
        foreach (ulong off in new ulong[] { 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49 })
        {
            if (!mem.Bytes.ContainsKey(eubc + off))
                mem.Bytes[eubc + off] = 0;
        }
    }

    private static void SeedEubcUsbCPort1(FakePhysicalMemory mem, ushort currentRaw, ushort voltageRaw, byte tcpWatts)
    {
        SeedEubcSource(mem,
            source: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            mirror: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            pd0: 0,
            pd1: 0x89);
        ulong eubc = EcDiagnosticsReader.Phn16s71EramBase + EcDiagnosticsReader.EubcOffsetFromEram;
        mem.Bytes[eubc + 0x42] = (byte)(currentRaw >> 8);
        mem.Bytes[eubc + 0x43] = (byte)(currentRaw & 0xFF);
        mem.Bytes[eubc + 0x46] = (byte)(voltageRaw >> 8);
        mem.Bytes[eubc + 0x47] = (byte)(voltageRaw & 0xFF);
        mem.Bytes[eubc + 0x49] = tcpWatts;
    }

    [TestMethod]
    public void ReadActpDiagnostic_Ph1673PreservesRawCodeWithoutClaimingPhn16s71Wattage()
    {
        using var mem = new FakePhysicalMemory();
        mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = 0x09;

        // PH16-73 (ZPC EC 1.05): raw code 0x09 is preserved, wattage decode stays null (unverified).
        var ph1673 = EcDiagnosticsReader.ReadActpDiagnostic(mem, EcDiagnosticsReader.Phn16s71EramBase, "Predator PH16-73");
        Assert.AreEqual((byte?)0x09, ph1673.Code);
        Assert.IsNull(ph1673.Watts, "PH16-73 must not claim PHN16S-71 ACTP wattage decode as verified.");

        // PHN16-71 (Compass): also remains unverified.
        var compass = EcDiagnosticsReader.ReadActpDiagnostic(mem, EcDiagnosticsReader.Phn16s71EramBase, "Predator PHN16-71");
        Assert.AreEqual((byte?)0x09, compass.Code);
        Assert.IsNull(compass.Watts);

        // PHN16S-71: verified Quanta ACTP table still decodes 0x09 -> 330 W with zero regression.
        var phn16s71 = EcDiagnosticsReader.ReadActpDiagnostic(mem, EcDiagnosticsReader.Phn16s71EramBase, "Predator PHN16S-71");
        Assert.AreEqual((byte?)0x09, phn16s71.Code);
        Assert.AreEqual(330, phn16s71.Watts);
    }

    [TestMethod]
    public void Ph1673_HasReadOnlyDiagnosticProfile_ButRejectsAllWritableActpOperations()
    {
        Assert.IsFalse(AdapterPowerLimitService.TryGetProfile("Predator PH16-73", out _));
        Assert.IsFalse(AdapterPowerLimitService.HasVerifiedQuantaActpDecode("Predator PH16-73"));

        Assert.IsTrue(AdapterPowerLimitService.TryGetReadOnlyDiagnosticProfile("Predator PH16-73", out var roProfile));
        Assert.AreEqual("PH16-73", roProfile.ModelId);
        Assert.AreEqual(0xFE80056DUL, roProfile.ActpPhysicalAddress);
        Assert.AreEqual((ushort)0x012E, roProfile.BootPolicyWattageXramAddress);
        Assert.AreEqual((ushort)0x05DE, roProfile.ChargerInputCurrentXramAddress);

        using var mem = new FakePhysicalMemory();
        SeedPredatorErm4(mem);
        SeedEubcSource(mem, source: 3, mirror: 3, pd0: 0, pd1: 0); // Barrel active
        mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = 0x09;

        var service = new AdapterPowerLimitService(mem, "Predator PH16-73");
        Assert.IsFalse(service.CheckCapability(out _));
        Assert.IsFalse(service.ReadPreset().Success);
        Assert.IsFalse(service.ApplyPreset(230).Success);
        Assert.IsFalse(service.TryReconcileConfiguredBarrelPreset(230).Success);
        Assert.AreEqual(0, mem.WriteCount, "PH16-73 must never write to EC ACTP.");

        // Barrel inlet active still reports CanApply = false because no verified writable profile exists.
        var barrelApplicability = service.GetBarrelPresetApplicability();
        Assert.IsFalse(barrelApplicability.CanApply);
        Assert.AreEqual(PowerInletKind.Barrel, barrelApplicability.Inlet);
        StringAssert.Contains(barrelApplicability.Reason, "Read-only");

        // USB-C PD inlet active also reports CanApply = false and preserves UsbCPd inlet kind.
        SeedEubcUsbCPort1(mem, currentRaw: 500, voltageRaw: 400, tcpWatts: 100);
        var usbCApplicability = service.GetBarrelPresetApplicability();
        Assert.IsFalse(usbCApplicability.CanApply);
        Assert.AreEqual(PowerInletKind.UsbCPd, usbCApplicability.Inlet);
    }

    [TestMethod]
    public void TryReadZpcActpDiagnostic_ReportsRawActpBootPolicyChargerAndInlet_ReadOnly()
    {
        using var mem = new FakePhysicalMemory();
        mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = 0x09;

        // Without Predator ERM4 signature, probe stays gated.
        Assert.IsFalse(EcDiagnosticsReader.TryReadZpcActpDiagnostic(
            mem, "Predator PH16-73", null, null, out _));

        // Non-ZPC model (PHN16S-71) is not a read-only ZPC diagnostic profile.
        SeedPredatorErm4(mem);
        Assert.IsFalse(EcDiagnosticsReader.TryReadZpcActpDiagnostic(
            mem, "Predator PHN16S-71", null, null, out _));

        // Seed issue #94 PH16-73 live values: ACTP=0x09, XRAM 0x012E=330 W, XRAM 0x05DE=8064, Barrel inlet.
        SeedEubcSource(mem, source: 3, mirror: 3, pd0: 0, pd1: 0);
        bool ok = EcDiagnosticsReader.TryReadZpcActpDiagnostic(
            mem,
            "Predator PH16-73",
            readXramBe16: addr => addr == 0x012E ? (true, (ushort)330) : (false, (ushort)0),
            readXramLe16: addr => addr == 0x05DE ? (true, (ushort)8064) : (false, (ushort)0),
            out var snap);

        Assert.IsTrue(ok);
        Assert.AreEqual("PH16-73", snap.ModelId);
        Assert.AreEqual(0xFE80056DUL, snap.ActpPhysicalAddress);
        Assert.AreEqual((byte?)0x09, snap.RawActpCode);
        Assert.AreEqual(330, snap.BootPolicyAdapterWatts);
        Assert.AreEqual(8064, snap.ChargerInputCurrentRegister);
        Assert.IsNotNull(snap.PowerInlet);
        Assert.AreEqual(PowerInletKind.Barrel, snap.PowerInlet.Value.Inlet);
        Assert.IsFalse(snap.IsWritable, "ZPC ACTP diagnostic probe must always be read-only.");
        StringAssert.Contains(snap.Status, "0x09");
        StringAssert.Contains(snap.Status, "unverified decode");
        StringAssert.Contains(snap.Status, "330 W");
        StringAssert.Contains(snap.Status, "8064");
        StringAssert.Contains(snap.Status, "writes disabled");
        Assert.AreEqual(0, mem.WriteCount);

        // Switch to USB-C PD inlet and verify probe reflects USB-C cleanly.
        SeedEubcUsbCPort1(mem, currentRaw: 500, voltageRaw: 400, tcpWatts: 100);
        Assert.IsTrue(EcDiagnosticsReader.TryReadZpcActpDiagnostic(
            mem,
            "Predator PH16-73",
            readXramBe16: addr => addr == 0x012E ? (true, (ushort)330) : (false, (ushort)0),
            readXramLe16: addr => addr == 0x05DE ? (true, (ushort)8064) : (false, (ushort)0),
            out var usbSnap));
        Assert.AreEqual(PowerInletKind.UsbCPd, usbSnap.PowerInlet?.Inlet);
        Assert.IsFalse(usbSnap.IsWritable);
        StringAssert.Contains(usbSnap.Status, "USB-C PD");
    }

    [TestMethod]
    public async Task HardwareDiagnostics_Ph1673OnBarrel_ReportsNonWritableAndUnverifiedActpDecode()
    {
        var probe = new FakePh1673DiagnosticsProbe
        {
            Model = "Predator PH16-73",
            AdapterProfile = null, // No verified writable ACTP profile
            EcSnapshot = new EcDiagnosticsSnapshot(
                RawActpCode: 0x09,
                AdapterWattageWatts: null,
                FirmwareCalculatedAdapterWatts: 330,
                ChargerInputCurrentRegister: 8064,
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

        var service = new HardwareDiagnosticsService(probe);
        var report = await service.CollectAsync();

        Assert.AreEqual("Barrel adapter", report.BatteryAc?.ActivePowerInlet);
        Assert.IsFalse(report.BatteryAc?.BarrelAdapterPresetWritable,
            "PH16-73 without a verified ACTP profile must never report Barrel ACTP Preset Writable = Yes.");
        Assert.AreEqual((byte?)0x09, report.BatteryAc?.RawActpCode);
        Assert.IsNull(report.BatteryAc?.EcActpPowerClassWatts);
        Assert.AreEqual(330, report.BatteryAc?.FirmwareCalculatedAdapterWatts);
        Assert.AreEqual(8064, report.BatteryAc?.ChargerInputCurrentRegister);

        var acCap = report.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit");
        Assert.AreEqual(DiagnosticCapabilityStatus.Unsupported, acCap.Status);
        StringAssert.Contains(acCap.Details, "Read-only diagnostics only");
        StringAssert.Contains(acCap.Details, "0xFE80056D");

        string markdown = HardwareDiagnosticsService.FormatMarkdownReport(report);
        StringAssert.Contains(markdown, "| Barrel ACTP Preset Writable | No (Read-only");
        StringAssert.Contains(markdown, "| EC ACTP Class / Fw Barrel Label (0x012E boot/policy; not live ACTP) | Unverified decode (0x09) / 330 W |");
    }

    [TestMethod]
    public async Task HardwareDiagnostics_Phn16s71OnBarrel_RemainsWritableWithVerifiedDecode()
    {
        var probe = new FakePh1673DiagnosticsProbe
        {
            Model = "Predator PHN16S-71",
            BiosVersion = "V1.28",
            EcFirmwareVersion = "1.08",
            AdapterProfile = AdapterPowerLimitService.SupportedProfiles[0],
            EcSnapshot = new EcDiagnosticsSnapshot(
                RawActpCode: 0x08,
                AdapterWattageWatts: 230,
                FirmwareCalculatedAdapterWatts: 230,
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

        var service = new HardwareDiagnosticsService(probe);
        var report = await service.CollectAsync();

        Assert.IsTrue(report.BatteryAc?.BarrelAdapterPresetWritable);
        Assert.AreEqual(230, report.BatteryAc?.EcActpPowerClassWatts);
        string markdown = HardwareDiagnosticsService.FormatMarkdownReport(report);
        StringAssert.Contains(markdown, "| Barrel ACTP Preset Writable | Yes (Barrel ACTP preset may be applied) |");
        StringAssert.Contains(markdown, "| EC ACTP Class / Fw Barrel Label (0x012E boot/policy; not live ACTP) | 230 W (0x08) / 230 W |");
    }
}
