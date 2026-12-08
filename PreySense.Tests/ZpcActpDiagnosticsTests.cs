using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
using PreySense.Core.Diagnostics;
using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class ZpcActpDiagnosticsTests
{
    [TestMethod]
    public void ReportUsesQualifiedZpcProfileForPresetDecodeAndNativeControlStatus()
    {
        var service = new AdapterPowerLimitService(() => null, () => "Predator PH16-73",
            () => new FanReferenceIdentity("Predator PH16-73", "V1.53", "1.05") { BoardProduct = "Emira_ARX" });
        var probe = new FakePh1673DiagnosticsProbe
        {
            AdapterProfile = service.CurrentProfile,
            EcSnapshot = new EcDiagnosticsSnapshot(BatteryCellVoltagesMv: [], RawActpCode: 0x08)
        };
        var report = new HardwareDiagnosticsService(probe).Collect(new DiagnosticHardwareContext
        {
            IsAdapterPowerLimitAvailable = true,
            NativeFanTableSupported = true,
            NativeFanTableActive = true
        });

        StringAssert.Contains(report.EcCompatibilityProfile, "ZPC");
        Assert.AreEqual(230, report.BatteryAc!.EcActpPowerClassWatts);
        Assert.IsTrue(report.BatteryAc.BarrelAdapterPresetWritable);
        Assert.AreEqual(DiagnosticCapabilityStatus.Supported,
            report.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit").Status);
        StringAssert.Contains(HardwareDiagnosticsService.FormatMarkdownReport(report),
            "Native table active (snapshot unavailable) / Enabled");
    }

    [TestMethod]
    public void ProductionProfiles_UseQualifiedFamilyAndDistinctPresetMappings()
    {
        var zpc = new AdapterPowerLimitService(() => null, () => "Predator PH16-73",
            () => new FanReferenceIdentity("Predator PH16-73", "V1.54", "1.05"));
        var compass = new AdapterPowerLimitService(() => null, () => "Predator PHN16-71",
            () => new FanReferenceIdentity("Predator PHN16-71", "V1.20", "1.05"));
        var unknown = new AdapterPowerLimitService(() => null, () => "Predator PH16-73",
            () => new FanReferenceIdentity("Predator PH16-73", "V1.53", "1.06"));
        Assert.AreEqual(330, zpc.GetFactoryDefaultWatts());
        Assert.AreEqual(230, compass.GetFactoryDefaultWatts());
        CollectionAssert.AreEqual(new byte[] { 7, 8, 9 }, zpc.GetSupportedPresets().Select(p => p.Code).ToArray());
        CollectionAssert.AreEqual(new byte[] { 8, 9 }, compass.GetSupportedPresets().Select(p => p.Code).ToArray());
        Assert.IsNull(unknown.CurrentProfile);

        var unverifiedBarrel = new EcPowerInletTelemetry(true, PowerInletKind.Barrel, 3, 2,
            false, null, false, false, default);
        Assert.IsTrue(AdapterPowerLimitService.EvaluateBarrelPresetApplicability(zpc.CurrentProfile, null).CanApply);
        Assert.AreEqual(PowerInletKind.Unknown, AdapterPowerLimitService.EvaluateBarrelPresetApplicability(zpc.CurrentProfile, unverifiedBarrel).Inlet);
        Assert.IsTrue(AdapterPowerLimitService.EvaluateBarrelPresetApplicability(zpc.CurrentProfile,
            unverifiedBarrel with { RawSourceMirror = 3, SourceMirrorMatches = true }).CanApply);
        var usb = unverifiedBarrel with { Inlet = PowerInletKind.UsbCPd, RawSourceCode = 2, SourceMirrorMatches = true };
        Assert.IsTrue(AdapterPowerLimitService.EvaluateBarrelPresetApplicability(zpc.CurrentProfile, usb).CanApply);
        Assert.IsTrue(AdapterPowerLimitService.EvaluateBarrelPresetApplicability(compass.CurrentProfile, usb).CanApply);
    }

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
        ulong eubc = AcerEramRegion.Phn16s71Base + EcDiagnosticsReader.EubcOffsetFromEram;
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
        ulong eubc = AcerEramRegion.Phn16s71Base + EcDiagnosticsReader.EubcOffsetFromEram;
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
        var ph1673 = EcDiagnosticsReader.ReadActpDiagnostic(mem, AcerEramRegion.Phn16s71Base, "Predator PH16-73");
        Assert.AreEqual((byte?)0x09, ph1673.Code);
        Assert.IsNull(ph1673.Watts, "PH16-73 must not claim PHN16S-71 ACTP wattage decode as verified.");

        // PHN16-71 (Compass): also remains unverified.
        var compass = EcDiagnosticsReader.ReadActpDiagnostic(mem, AcerEramRegion.Phn16s71Base, "Predator PHN16-71");
        Assert.AreEqual((byte?)0x09, compass.Code);
        Assert.IsNull(compass.Watts);

        // PHN16S-71: verified Quanta ACTP table still decodes 0x09 -> 330 W with zero regression.
        var phn16s71 = EcDiagnosticsReader.ReadActpDiagnostic(mem, AcerEramRegion.Phn16s71Base, "Predator PHN16S-71");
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
        Assert.IsFalse(roProfile.AllowWrites);
        CollectionAssert.AreEqual(
            new[] { new AdapterPowerPreset(0x07, 180, true), new AdapterPowerPreset(0x08, 230, true), new AdapterPowerPreset(0x09, 330, true) },
            roProfile.NominalPresets.ToArray());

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
    public void ZpcActpWriteCommandsRequireExplicitConsentAndAcceptedPreset()
    {
        Assert.IsTrue(ZpcFanValidation.IsActpWriteCommand(ZpcFanValidation.ValidateActpWriteFlag));
        Assert.IsTrue(ZpcFanValidation.IsActpWriteCommand(ZpcFanValidation.ApplyActpDownshiftFlag));
        Assert.IsTrue(ZpcFanValidation.IsActpWriteCommand(ZpcFanValidation.RecoverActpWriteFlag));
        Assert.IsFalse(ZpcFanValidation.IsActpWriteCommand(ZpcFanValidation.DiagnoseActpFlag));
        Assert.AreEqual(2, ZpcFanValidation.RunActpWriteCommand([ZpcFanValidation.ValidateActpWriteFlag, "180"]));
        Assert.AreEqual(2, ZpcFanValidation.RunActpWriteCommand(
            [ZpcFanValidation.ValidateActpWriteFlag, ZpcFanValidation.ConfirmFlag, "400"]));
        Assert.AreEqual(2, ZpcFanValidation.RunActpWriteCommand(
            [ZpcFanValidation.ValidateActpWriteFlag, ZpcFanValidation.ConfirmFlag, "330"]));
        Assert.AreEqual(2, ZpcFanValidation.RunActpWriteCommand([ZpcFanValidation.RecoverActpWriteFlag]));
        Assert.AreEqual(2, ZpcFanValidation.RunActpWriteCommand(
            [ZpcFanValidation.ApplyActpDownshiftFlag, "230"]));
    }

    [TestMethod]
    [DataRow(180, false)]
    [DataRow(230, true)]
    [DataRow(330, false)]
    [DataRow(400, false)]
    public void MacanProbeOnlyApplies230AndRestores330(int watts, bool expected)
    {
        using var memory = new FakePhysicalMemory();
        const ulong address = 0xFE80056D;
        memory.Bytes[address] = 0x09;
        ReadOnlyActpDiagnosticSnapshot Read() => ZpcSnapshot(memory.Bytes[address],
            memory.Bytes[address] == 0x08 ? 5632 : 8064) with { ModelId = "PHN16-73" };

        var result = AdapterPowerLimitService.ProbeZpcActp(memory, watts, Read, _ => { }, () => { },
            AdapterPowerLimitService.MacanActpProfile);

        Assert.AreEqual(expected, result.Applied);
        Assert.AreEqual(expected, result.Restored);
        Assert.AreEqual(expected ? 2 : 0, memory.WriteCount);
        Assert.AreEqual((byte)0x09, memory.Bytes[address]);
        Assert.IsFalse(AdapterPowerLimitService.IsSupportedHardware("Predator PHN16-73"));
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void ExperimentalZpcActp_AlwaysRestoresAfterStagingVerification(bool stagingFollowsPreset)
    {
        using var memory = new FakePhysicalMemory();
        const ulong address = 0xFE80056D;
        memory.Bytes[address] = 0x09;
        ReadOnlyActpDiagnosticSnapshot Read() => ZpcSnapshot(memory.Bytes[address],
            memory.Bytes[address] == 0x07 && stagingFollowsPreset ? 4480 : 8064);
        AdapterPowerLimitService.ZpcActpJournal? journal = null;

        var result = AdapterPowerLimitService.ProbeZpcActp(
            memory, 180, Read, saved =>
            {
                Assert.AreEqual(0, memory.WriteCount);
                journal = saved;
            }, () => { });

        Assert.IsNotNull(journal);
        Assert.AreEqual((byte)0x09, journal.BaselineCode);
        Assert.AreEqual((byte)0x07, journal.RequestedCode);
        Assert.AreEqual(stagingFollowsPreset, result.Applied);
        Assert.IsTrue(result.Restored);
        Assert.AreEqual(2, memory.WriteCount);
        Assert.AreEqual((byte)0x09, memory.Bytes[address]);
    }

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public void ExplicitZpcActpDownshift_LeavesJournalOnlyForVerifiedApplication(bool stagingMatches)
    {
        using var memory = new FakePhysicalMemory();
        const ulong address = 0xFE80056D;
        memory.Bytes[address] = 0x09;
        ReadOnlyActpDiagnosticSnapshot Read() => ZpcSnapshot(memory.Bytes[address],
            memory.Bytes[address] == 0x08 && stagingMatches ? 5632 : 8064);
        AdapterPowerLimitService.ZpcActpJournal? journal = null;

        var result = AdapterPowerLimitService.ApplyZpcActpDownshift(memory, 230, Read, saved =>
        {
            Assert.AreEqual(0, memory.WriteCount);
            journal = saved;
        }, () => { });

        Assert.IsNotNull(journal);
        Assert.AreEqual(stagingMatches, result.Applied);
        Assert.AreEqual(!stagingMatches, result.Restored);
        Assert.AreEqual(stagingMatches ? 1 : 2, memory.WriteCount);
        Assert.AreEqual(stagingMatches ? (byte)0x08 : (byte)0x09, memory.Bytes[address]);

        if (stagingMatches)
        {
            var recovery = AdapterPowerLimitService.RecoverZpcActp(memory, journal, Read, () => { });
            Assert.IsTrue(recovery.Restored);
            Assert.AreEqual(2, memory.WriteCount);
            Assert.AreEqual((byte)0x09, memory.Bytes[address]);
        }
    }

    [TestMethod]
    public void ExperimentalZpcActp_DoesNotRestoreWhenOtherOwnerChangesPresetBeforeWrite()
    {
        using var memory = new FakePhysicalMemory();
        const ulong address = 0xFE80056D;
        memory.Bytes[address] = 0x09;
        ReadOnlyActpDiagnosticSnapshot Read() => ZpcSnapshot(memory.Bytes[address],
            memory.Bytes[address] == 0x09 ? 8064 : 4480);

        var result = AdapterPowerLimitService.ProbeZpcActp(
            memory, 180, Read, _ => memory.Bytes[address] = 0x07, () => { });

        Assert.IsFalse(result.Applied);
        Assert.IsFalse(result.WriteAttempted);
        Assert.IsFalse(result.Restored);
        Assert.AreEqual((byte)0x07, memory.Bytes[address]);
        Assert.AreEqual(0, memory.WriteCount);
    }

    [TestMethod]
    public void ExperimentalZpcActp_DoesNotRestoreWithoutFactoryPolicyContext()
    {
        using var memory = new FakePhysicalMemory();
        const ulong address = 0xFE80056D;
        memory.Bytes[address] = 0x07;
        var result = AdapterPowerLimitService.RecoverZpcActp(
            memory, new(0x09, 0x07),
            () => ZpcSnapshot(0x07, 4480) with { BootPolicyAdapterWatts = 230 }, () => { });

        Assert.IsFalse(result.Restored);
        Assert.AreEqual(0, memory.WriteCount);
    }

    [TestMethod]
    public void ExperimentalZpcActp_SkipsRecoveryAfterAnotherOwnerChangesPreset()
    {
        using var memory = new FakePhysicalMemory();
        const ulong address = 0xFE80056D;
        memory.Bytes[address] = 0x08;

        var result = AdapterPowerLimitService.RecoverZpcActp(
            memory, new(0x09, 0x07), () => ZpcSnapshot(memory.Bytes[address], 5632), () => { });

        Assert.IsFalse(result.Restored);
        Assert.AreEqual(0, memory.WriteCount);
    }

    [TestMethod]
    public void ExperimentalZpcActp_RequiresMatchingBarrelInlet()
    {
        using var memory = new FakePhysicalMemory();
        var snapshot = ZpcSnapshot(0x09, 8064);
        snapshot = snapshot with { PowerInlet = snapshot.PowerInlet!.Value with { SourceMirrorMatches = false } };
        bool journalCreated = false;
        var result = AdapterPowerLimitService.ProbeZpcActp(
            memory, 180, () => snapshot, _ => journalCreated = true, () => { });

        Assert.IsFalse(result.Applied);
        Assert.IsFalse(journalCreated);
        Assert.AreEqual(0, memory.WriteCount);
    }

    private static ReadOnlyActpDiagnosticSnapshot ZpcSnapshot(byte code, int staging) =>
        new("PH16-73", "Emira_ARX", 0xFE80056D, code, 330, staging,
            new(true, PowerInletKind.Barrel, 3, 3, true, null, false, false, default),
            IsWritable: false, Status: string.Empty);

    [TestMethod]
    public void Phn1671_UsesCompassEramForReadOnlyActpDiagnostics()
    {
        const string model = "Predator PHN16-71";
        const ulong eramBase = 0xFE708500UL;
        const ulong actpAddress = eramBase + 0x6D;
        using var mem = new FakePhysicalMemory();
        mem.Bytes[actpAddress] = 0x08;
        mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = 0x09;

        Assert.IsTrue(AdapterPowerLimitService.TryGetReadOnlyDiagnosticProfile(model, out var profile));
        Assert.AreEqual(eramBase, profile.EramBaseAddress);
        Assert.AreEqual(actpAddress, profile.ActpPhysicalAddress);
        Assert.IsFalse(profile.AllowWrites);

        Assert.IsFalse(EcDiagnosticsReader.TryResolveVerifiedPredatorEramBase(mem, model, out _, out _));
        ReadOnlySpan<byte> signature = "Predator"u8;
        for (int i = 0; i < signature.Length; i++)
            mem.Bytes[eramBase - 0x100 + (ulong)i] = signature[i];
        AcerEramRegion.Reset();

        Assert.IsTrue(EcDiagnosticsReader.TryResolveVerifiedPredatorEramBase(mem, model, out ulong resolvedBase, out _));
        Assert.AreEqual(eramBase, resolvedBase);
        var (code, watts) = EcDiagnosticsReader.ReadActpDiagnostic(mem, resolvedBase, model);
        Assert.AreEqual((byte?)0x08, code);
        Assert.IsNull(watts);

        var service = new AdapterPowerLimitService(mem, model);
        Assert.IsFalse(service.CheckCapability(out _));
        Assert.IsFalse(service.GetBarrelPresetApplicability().CanApply);
        Assert.IsFalse(service.ApplyPreset(230).Success);
        Assert.IsFalse(service.TryReconcileConfiguredBarrelPreset(330).Success);
        Assert.AreEqual(0, mem.WriteCount);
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
        AcerEramRegion.Reset();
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
        var report = await service.CollectAsync(new DiagnosticHardwareContext
        {
            IsAdapterPowerLimitAvailable = true
        });

        Assert.IsTrue(report.BatteryAc?.BarrelAdapterPresetWritable);
        Assert.AreEqual(230, report.BatteryAc?.EcActpPowerClassWatts);
        Assert.AreEqual(DiagnosticCapabilityStatus.Supported,
            report.Capabilities.Single(c => c.Key == "AcAdapterPowerLimit").Status);
        string markdown = HardwareDiagnosticsService.FormatMarkdownReport(report);
        StringAssert.Contains(markdown, "| Barrel ACTP Preset Writable | Yes (Verify the ACTP register and applicable barrel charger staging.) |");
        StringAssert.Contains(markdown, "| EC ACTP Class / Fw Barrel Label (0x012E boot/policy; not live ACTP) | 230 W (0x08) / 230 W |");
    }
}
