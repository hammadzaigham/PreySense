using System;
using System.Collections.Generic;
using System.Linq;
using System.Runtime.InteropServices;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Driver;
using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class PantherLakeI51QualificationTests
{
    // Coherent 256-byte ERM4 dump observed identically across Quiet (0x00), Balanced (0x01),
    // and Turbo (0x05) on Predator PHN16S-I51 (FPACE_PTB, BIOS V1.04, EC 1.02, issue #104).
    private const string Phn16sI51Erm4Hex =
        "50-72-65-64-61-74-6F-72-20-48-65-6C-69-6F-73-20-4E-65-6F-20-31-36-53-20-41-49-FF-FF-FF-FF-FF-FF-" +
        "50-72-65-64-61-74-6F-72-20-50-48-4E-31-36-53-2D-49-35-31-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-" +
        "FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-" +
        "FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-" +
        "FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-02-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-" +
        "19-28-1C-50-00-00-19-FF-23-32-1C-50-0F-00-23-FF-23-3C-1C-50-0F-0F-23-FF-23-46-1C-50-0F-1E-23-FF-" +
        "19-37-1C-50-00-00-19-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-" +
        "FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-FF-BB-BB";

    private sealed class FakePantherLakeDriverOps : IPreySenseDriverDeviceOperations, IPhysicalMemoryByteAccess
    {
        public Dictionary<ulong, uint> PciRegisters { get; } = new();
        public Dictionary<uint, ulong> MsrRegisters { get; } = new();
        public Dictionary<ulong, uint> PhysicalDwords { get; } = new();
        public Dictionary<ulong, byte> PhysicalBytes { get; } = new();
        public Dictionary<ushort, byte> Port2eRegisters { get; } = new();
        public Dictionary<ushort, byte> Port4eRegisters { get; } = new();
        public List<uint> RecordedIoctls { get; } = new();

        private ushort _lastIndex2e;
        private ushort _lastIndex4e;

        public bool IsOpen { get; private set; }
        public void OpenDevice(string devicePath) => IsOpen = true;
        public void CloseDevice() => IsOpen = false;
        public bool ServiceExists(string serviceName) => true;
        public bool IsServiceRunning(string serviceName, out string? statusDetail) { statusDetail = "Running"; return true; }
        public bool TryCreateService(string serviceName, string displayName, string binaryPath, out string? errorMessage) { errorMessage = null; return true; }
        public bool TryStartService(string serviceName, out string? errorMessage) { errorMessage = null; return true; }
        public bool TryStopService(string serviceName, out string? errorMessage) { errorMessage = null; return true; }
        public bool TryDeleteService(string serviceName, out string? errorMessage) { errorMessage = null; return true; }
        public string? QueryServiceBinaryPath(string serviceName) => null;
        public void Dispose() => CloseDevice();

        public void SeedBytes(ulong baseAddress, byte[] data)
        {
            for (int i = 0; i < data.Length; i++)
                PhysicalBytes[baseAddress + (ulong)i] = data[i];
        }

        public bool ReadPhysicalByte(ulong physicalAddress, out byte value) =>
            PhysicalBytes.TryGetValue(physicalAddress, out value);

        public bool WritePhysicalByte(ulong physicalAddress, byte value)
        {
            PhysicalBytes[physicalAddress] = value;
            return true;
        }

        public bool DeviceIoControl(uint ioControlCode, ReadOnlySpan<byte> inBuffer, Span<byte> outBuffer, out uint bytesReturned)
        {
            RecordedIoctls.Add(ioControlCode);
            bytesReturned = 0;

            switch (ioControlCode)
            {
                case 0x800064A0 when inBuffer.Length == 8 && outBuffer.Length == 4:
                {
                    ulong key = MemoryMarshal.Read<ulong>(inBuffer);
                    uint val = PciRegisters.GetValueOrDefault(key);
                    MemoryMarshal.Write(outBuffer, in val);
                    bytesReturned = 4;
                    return true;
                }
                case PreySenseDriverBackend.IOCTL_MSR_READ when inBuffer.Length == 4 && outBuffer.Length == 8:
                {
                    uint msr = MemoryMarshal.Read<uint>(inBuffer);
                    if (!MsrRegisters.TryGetValue(msr, out ulong val)) return false;
                    MemoryMarshal.Write(outBuffer, in val);
                    bytesReturned = 8;
                    return true;
                }
                case PreySenseDriverBackend.IOCTL_MSR_WRITE when inBuffer.Length == 12:
                {
                    uint msr = MemoryMarshal.Read<uint>(inBuffer[..4]);
                    MsrRegisters[msr] = MemoryMarshal.Read<ulong>(inBuffer[4..12]);
                    return true;
                }
                case PreySenseDriverBackend.IOCTL_PHYS_READ when inBuffer.Length == 8 && outBuffer.Length == 1:
                {
                    ulong addr = MemoryMarshal.Read<ulong>(inBuffer);
                    if (!PhysicalBytes.TryGetValue(addr, out byte b)) return false;
                    outBuffer[0] = b;
                    bytesReturned = 1;
                    return true;
                }
                case PreySenseDriverBackend.IOCTL_PHYS_READ when inBuffer.Length == 8 && outBuffer.Length == 4:
                {
                    ulong addr = MemoryMarshal.Read<ulong>(inBuffer);
                    if (!PhysicalDwords.TryGetValue(addr, out uint dw)) return false;
                    MemoryMarshal.Write(outBuffer, in dw);
                    bytesReturned = 4;
                    return true;
                }
                case PreySenseDriverBackend.IOCTL_PHYS_WRITE when inBuffer.Length == 12:
                {
                    ulong addr = MemoryMarshal.Read<ulong>(inBuffer[..8]);
                    PhysicalDwords[addr] = MemoryMarshal.Read<uint>(inBuffer[8..12]);
                    return true;
                }
                case PreySenseDriverBackend.IOCTL_PORT_WRITE when inBuffer.Length == 5:
                {
                    ushort port = MemoryMarshal.Read<ushort>(inBuffer[..2]);
                    byte val = inBuffer[4];
                    if (port == 0x2E) _lastIndex2e = val;
                    else if (port == 0x4E) _lastIndex4e = val;
                    return true;
                }
                case PreySenseDriverBackend.IOCTL_PORT_READ when inBuffer.Length == 2 && outBuffer.Length == 1:
                {
                    ushort port = MemoryMarshal.Read<ushort>(inBuffer);
                    outBuffer[0] = port switch
                    {
                        0x2F => Port2eRegisters.GetValueOrDefault(_lastIndex2e, (byte)0xFF),
                        0x4F => Port4eRegisters.GetValueOrDefault(_lastIndex4e, (byte)0xFF),
                        _ => 0xFF
                    };
                    bytesReturned = 1;
                    return true;
                }
                default:
                    return false;
            }
        }
    }

    [TestInitialize]
    [TestCleanup]
    public void ResetDiscoveryState()
    {
        AcerErm4Table.Reset();
        AcerEramRegion.Reset();
    }

    [TestMethod]
    public void Phn16sI51_Erm4Snapshot_QualifiesAllFiveModesAndGpuOffsets()
    {
        byte[] erm4 = Convert.FromHexString(Phn16sI51Erm4Hex.Replace("-", string.Empty));
        Assert.HasCount(256, erm4);

        using var ops = new FakePantherLakeDriverOps();
        ops.SeedBytes(AcerErm4Table.Phn16s71Base, erm4);
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + AcerEramRegion.ActpOffset] = 0x08;
        ops.MsrRegisters[CpuPowerLimitController.MSR_RAPL_POWER_UNIT] = (10UL << 16) | 3UL; // 1/8 W, 1/1024 s
        ops.MsrRegisters[CpuPowerLimitController.MSR_PKG_POWER_LIMIT] =
            (70UL * 8UL) | CpuPowerLimitController.MSR_610_PL1_ENABLE_BIT | (0x62UL << 17) |
            ((80UL * 8UL) << 32) | CpuPowerLimitController.MSR_610_PL2_ENABLE_BIT;

        using var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out string? err), err);

        AcerErm4Table.SetBase(AcerErm4Table.Phn16s71Base);
        Assert.IsTrue(AcerErm4Table.HasPredatorSignature(ops, AcerErm4Table.Phn16s71Base));
        Assert.IsTrue(AcerEramRegion.TryResolveVerified(ops, "Predator PHN16S-I51", out ulong eramBase, out _));
        Assert.AreEqual(AcerEramRegion.Phn16s71Base, eramBase);

        var calibration = new DriverFactoryCalibration(backend, ops);
        var defaults = calibration.Capture(gpuBaselineWatts: 70);
        Assert.IsTrue(calibration.CapturedGpuProfiles);
        Assert.AreEqual(70, calibration.StaticCpuPl1Watts);
        Assert.AreEqual(80, calibration.StaticCpuPl2Watts);

        Assert.AreEqual((55, 80, 28, 70), (defaults["Eco"].CpuPl1Watts, defaults["Eco"].CpuPl2Watts, defaults["Eco"].TauSeconds, defaults["Eco"].GpuWatts));
        Assert.AreEqual((40, 80, 28, 70), (defaults["Quiet"].CpuPl1Watts, defaults["Quiet"].CpuPl2Watts, defaults["Quiet"].TauSeconds, defaults["Quiet"].GpuWatts));
        Assert.AreEqual((50, 80, 28, 85), (defaults["Balanced"].CpuPl1Watts, defaults["Balanced"].CpuPl2Watts, defaults["Balanced"].TauSeconds, defaults["Balanced"].GpuWatts));
        Assert.AreEqual((60, 80, 28, 100), (defaults["Performance"].CpuPl1Watts, defaults["Performance"].CpuPl2Watts, defaults["Performance"].TauSeconds, defaults["Performance"].GpuWatts));
        Assert.AreEqual((70, 80, 28, 115), (defaults["Turbo"].CpuPl1Watts, defaults["Turbo"].CpuPl2Watts, defaults["Turbo"].TauSeconds, defaults["Turbo"].GpuWatts));
    }

    [TestMethod]
    public void Phn16sI51_B002MchbarAndPackageRapl_TracksQuietAndTurboModeLimits()
    {
        using var ops = new FakePantherLakeDriverOps();
        ops.PciRegisters[0] = 0xB0028086u;
        ops.PciRegisters[0x48UL << 32] = 0xFEDC8001u;
        ops.PciRegisters[0x4CUL << 32] = 0x80000002u; // Above-4 GiB bits 41:17 -> 0x2FEDC0000UL
        ops.MsrRegisters[CpuPowerLimitController.MSR_RAPL_POWER_UNIT] = (10UL << 16) | 3UL;
        ops.MsrRegisters[CpuPowerLimitController.MSR_PKG_POWER_LIMIT] =
            (70UL * 8UL) | CpuPowerLimitController.MSR_610_PL1_ENABLE_BIT | (0x62UL << 17) |
            ((80UL * 8UL) << 32) | CpuPowerLimitController.MSR_610_PL2_ENABLE_BIT;
        ops.MsrRegisters[CpuPowerLimitController.MSR_PLATFORM_POWER_LIMIT] =
            (310UL * 8UL) | CpuPowerLimitController.MSR_610_PL1_ENABLE_BIT |
            ((310UL * 8UL) << 32) | CpuPowerLimitController.MSR_610_PL2_ENABLE_BIT;

        using var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out string? err), err);
        Assert.IsTrue(backend.TryReadMchbar(out ulong mchbar));
        Assert.AreEqual(0x2FEDC0000UL, mchbar);

        var controller = new CpuPowerLimitController(backend);

        // Quiet (0x00): DSDT _Q30 writes ERM4 M1 (40/80 W) to MCHBAR +0x59A0/+0x59A4 with ~0.03 s Tau (0x05).
        ops.PhysicalDwords[mchbar + CpuPowerLimitController.MMIO_PL1_OFFSET] =
            (40U * 8U) | CpuPowerLimitController.MMIO_ENABLE_BIT | (0x05U << 17);
        ops.PhysicalDwords[mchbar + CpuPowerLimitController.MMIO_PL2_OFFSET] =
            (80U * 8U) | CpuPowerLimitController.MMIO_ENABLE_BIT;

        var quietMmio = controller.ReadMmioPowerLimits(mchbar);
        Assert.IsTrue(quietMmio.Success);
        Assert.AreEqual(40, quietMmio.Pl1Watts);
        Assert.AreEqual(80, quietMmio.Pl2Watts);
        Assert.AreEqual(0.03, CpuPowerLimitConfiguration.DecodeTauSeconds(quietMmio.Pl1TauRaw));
        Assert.IsFalse(quietMmio.MmioLocked);

        // Turbo (0x05): DSDT _Q30 writes ERM4 M4 (70/80 W) to MCHBAR +0x59A0/+0x59A4.
        ops.PhysicalDwords[mchbar + CpuPowerLimitController.MMIO_PL1_OFFSET] =
            (70U * 8U) | CpuPowerLimitController.MMIO_ENABLE_BIT | (0x05U << 17);

        var turboMmio = controller.ReadMmioPowerLimits(mchbar);
        Assert.IsTrue(turboMmio.Success);
        Assert.AreEqual(70, turboMmio.Pl1Watts);
        Assert.AreEqual(80, turboMmio.Pl2Watts);
        Assert.IsFalse(turboMmio.MmioLocked);

        var pkgMsr = controller.ReadMsrPowerLimits();
        Assert.IsTrue(pkgMsr.Success);
        Assert.AreEqual((70, 80, false), (pkgMsr.Pl1Watts, pkgMsr.Pl2Watts, pkgMsr.MsrLocked));

        var psysMsr = controller.ReadMsrPlatformPowerLimits();
        Assert.IsTrue(psysMsr.Success);
        Assert.AreEqual((310, 310, false), (psysMsr.Pl1Watts, psysMsr.Pl2Watts, psysMsr.MsrLocked));

        Assert.IsFalse(ops.RecordedIoctls.Any(code => code is PreySenseDriverBackend.IOCTL_PHYS_WRITE or PreySenseDriverBackend.IOCTL_MSR_WRITE));
    }

    [TestMethod]
    public void Phn16sI51_EramPowerAndHybridStagingBytes_RemainGuardedAsOutOfRange()
    {
        byte[] erm4 = Convert.FromHexString(Phn16sI51Erm4Hex.Replace("-", string.Empty));
        using var ops = new FakePantherLakeDriverOps();
        ops.SeedBytes(AcerErm4Table.Phn16s71Base, erm4);
        // Raw ERAM +0x14..+0x17 observed unchanged across Quiet (0x00), Balanced (0x01), and Turbo (0x05).
        ops.SeedBytes(AcerEramRegion.Phn16s71Base + 0x14, [0x30, 0x02, 0x80, 0x02]);
        // Raw ERAM +0xA4..+0xA5 (0x05A4) observed in both Quiet and Turbo.
        ops.SeedBytes(AcerEramRegion.Phn16s71Base + 0xA4, [0x78, 0x07]);

        Assert.IsTrue(EcDiagnosticsReader.TryReadEramUInt16Be(ops, AcerEramRegion.Phn16s71Base + 0x14, out ushort rawPl1));
        Assert.IsTrue(EcDiagnosticsReader.TryReadEramUInt16Be(ops, AcerEramRegion.Phn16s71Base + 0x16, out ushort rawPl2));
        Assert.IsTrue(EcDiagnosticsReader.TryReadEramUInt16Be(ops, AcerEramRegion.Phn16s71Base + 0xA4, out ushort raw05A4));
        Assert.AreEqual((ushort)0x3002, rawPl1);
        Assert.AreEqual((ushort)0x8002, rawPl2);
        Assert.AreEqual((ushort)0x7807, raw05A4);

        Assert.AreEqual(EramPowerReadingStatus.OutOfRange, EcDiagnosticsReader.TryDecodeEramPowerWatts(rawPl1, out double? pl1W));
        Assert.AreEqual(EramPowerReadingStatus.OutOfRange, EcDiagnosticsReader.TryDecodeEramPowerWatts(rawPl2, out double? pl2W));
        Assert.AreEqual(EramPowerReadingStatus.OutOfRange, EcDiagnosticsReader.TryDecodeEramPowerWatts(raw05A4, out double? p05a4W));
        Assert.IsNull(pl1W);
        Assert.IsNull(pl2W);
        Assert.IsNull(p05a4W);
    }

    [TestMethod]
    public void Phn16sI51_NonIteSuperIo_IsRejectedAndKeepsEc2iGated()
    {
        using var ops = new FakePantherLakeDriverOps();
        // Observed Probe v1.3.3 values on PHN16S-I51 (FPACE_PTB EC 1.02): 0x2E/0x2F=0x1367, 0x4E/0x4F=0xFFFF.
        ops.Port2eRegisters[0x20] = 0x13;
        ops.Port2eRegisters[0x21] = 0x67;
        ops.Port4eRegisters[0x20] = 0xFF;
        ops.Port4eRegisters[0x21] = 0xFF;

        using var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out string? err), err);
        Assert.IsFalse(backend.TryReadIteEcChipId(out ushort chipId, out _, out _));
        Assert.AreEqual((ushort)0, chipId);

        byte[] fanTable = new byte[132];
        Assert.IsFalse(backend.TryReadIteEcXramBytes(0x0800, fanTable, out string detail));
        StringAssert.Contains(detail, "No supported ITE EC2I Super I/O chip detected");
    }

    [TestMethod]
    public void Phn16sI51_VerifiedEramThermalAndEubcBarrelInlet_DecodeWithoutEc2i()
    {
        byte[] erm4 = Convert.FromHexString(Phn16sI51Erm4Hex.Replace("-", string.Empty));
        using var ops = new FakePantherLakeDriverOps();
        ops.SeedBytes(AcerErm4Table.Phn16s71Base, erm4);
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x4E] = 0x10; // VGAF = 1 (Awake)
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x55] = 0x00; // Stage 0
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x58] = 40;   // CTMP = 40 C
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x59] = 36;   // GTMP = 36 C
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x5C] = 0x00;
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x5D] = 0x00; // CPUF = 0 RPM
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x6A] = 0x00;
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x6B] = 0x00; // GPUF = 0 RPM
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x6D] = 0x08; // ACTP = 0x08 (read-only raw code)

        ulong eubc = AcerEramRegion.Phn16s71Base + EcDiagnosticsReader.EubcOffsetFromEram;
        ops.PhysicalBytes[eubc + 0x16] = 0x00;
        ops.PhysicalBytes[eubc + 0x27] = 0x00;
        ops.SeedBytes(eubc + 0x40, new byte[10]); // Port0/1 V/I, TCP0/1, mirror
        ops.PhysicalBytes[eubc + 0x4A] = EcPowerInletTelemetrySelection.SourceBarrel;
        ops.PhysicalBytes[eubc + 0x4C] = 0x00;
        ops.PhysicalBytes[eubc + 0x4D] = EcPowerInletTelemetrySelection.SourceBarrel;

        AcerErm4Table.SetBase(AcerErm4Table.Phn16s71Base);
        Assert.IsTrue(EcDiagnosticsReader.TryReadThermalTelemetryEram(ops, "Predator PHN16S-I51", out var thermal));
        Assert.IsTrue(thermal.DgpuActive);
        Assert.AreEqual(40, thermal.CpuTempC);
        Assert.AreEqual(36, thermal.GpuTempC);
        Assert.AreEqual(0, thermal.CpuRpm);
        Assert.AreEqual(0, thermal.GpuRpm);
        Assert.AreEqual(0, thermal.FanStage);

        Assert.IsTrue(EcDiagnosticsReader.TryReadPowerInletTelemetry(ops, "Predator PHN16S-I51", out var inlet));
        Assert.IsTrue(inlet.Supported);
        Assert.AreEqual(PowerInletKind.Barrel, inlet.Inlet);
        Assert.AreEqual("Barrel adapter", EcPowerInletTelemetrySelection.FormatInletLabel(inlet.Inlet, inlet.Contract));
    }

    [TestMethod]
    public void Phn16sI51_SnapshotAndCombinedB002Transaction_RespectStaticFloorAndGatedFields()
    {
        byte[] erm4 = Convert.FromHexString(Phn16sI51Erm4Hex.Replace("-", string.Empty));
        using var ops = new FakePantherLakeDriverOps();
        ops.PciRegisters[0] = 0xB0028086u;
        ops.PciRegisters[0x48UL << 32] = 0xFEDC8001u;
        ops.PciRegisters[0x4CUL << 32] = 0x80000002u; // 0x2FEDC0000UL
        ops.Port2eRegisters[0x20] = 0x13;
        ops.Port2eRegisters[0x21] = 0x67;
        ops.Port4eRegisters[0x20] = 0xFF;
        ops.Port4eRegisters[0x21] = 0xFF;

        ops.SeedBytes(AcerErm4Table.Phn16s71Base, erm4);
        ops.SeedBytes(AcerEramRegion.Phn16s71Base + 0x14, [0x30, 0x02, 0x80, 0x02]);
        ops.SeedBytes(AcerEramRegion.Phn16s71Base + 0xA4, [0x78, 0x07]);
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x4E] = 0x10;
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x55] = 0x00;
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x58] = 40;
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x59] = 36;
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x5C] = 0x00;
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x5D] = 0x00;
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x6A] = 0x00;
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x6B] = 0x00;
        ops.PhysicalBytes[AcerEramRegion.Phn16s71Base + 0x6D] = 0x08;

        ulong eubc = AcerEramRegion.Phn16s71Base + EcDiagnosticsReader.EubcOffsetFromEram;
        ops.PhysicalBytes[eubc + 0x16] = 0x00;
        ops.PhysicalBytes[eubc + 0x27] = 0x00;
        ops.SeedBytes(eubc + 0x40, new byte[10]);
        ops.PhysicalBytes[eubc + 0x4A] = EcPowerInletTelemetrySelection.SourceBarrel;
        ops.PhysicalBytes[eubc + 0x4C] = 0x00;
        ops.PhysicalBytes[eubc + 0x4D] = EcPowerInletTelemetrySelection.SourceBarrel;

        ops.MsrRegisters[CpuPowerLimitController.MSR_RAPL_POWER_UNIT] = (10UL << 16) | 3UL;
        ops.MsrRegisters[CpuPowerLimitController.MSR_PKG_POWER_LIMIT] =
            (70UL * 8UL) | CpuPowerLimitController.MSR_610_PL1_ENABLE_BIT | (0x62UL << 17) |
            ((80UL * 8UL) << 32) | CpuPowerLimitController.MSR_610_PL2_ENABLE_BIT;

        using var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out string? err), err);
        Assert.IsTrue(backend.TryReadMchbar(out ulong mchbar));
        ops.PhysicalDwords[mchbar + CpuPowerLimitController.MMIO_PL1_OFFSET] =
            (50U * 8U) | CpuPowerLimitController.MMIO_ENABLE_BIT | (0x05U << 17);
        ops.PhysicalDwords[mchbar + CpuPowerLimitController.MMIO_PL2_OFFSET] =
            (80U * 8U) | CpuPowerLimitController.MMIO_ENABLE_BIT;

        const string model = "Predator PHN16S-I51";
        var identity = new FanReferenceIdentity(model, "V1.04", "1.02") { BoardProduct = "FPACE_PTB" };
        var snapshot = EcDiagnosticsReader.ReadSnapshot(backend, model);
        Assert.IsNull(snapshot.EcChipId);
        Assert.AreEqual("ERAM MMIO (0xFE800500)", snapshot.AccessMechanism);
        Assert.AreEqual((byte?)0x08, snapshot.RawActpCode);
        Assert.IsNull(snapshot.AdapterWattageWatts);
        Assert.AreEqual((ushort)0x3002, snapshot.EcRequestedPl1Raw);
        Assert.AreEqual((ushort)0x8002, snapshot.EcRequestedPl2Raw);
        Assert.AreEqual(EramPowerReadingStatus.OutOfRange, snapshot.EcRequestedPl1Status);
        Assert.AreEqual(EramPowerReadingStatus.OutOfRange, snapshot.EcRequestedPl2Status);
        Assert.IsNull(snapshot.EcRequestedPl1Watts);
        Assert.IsNull(snapshot.EcRequestedPl2Watts);
        Assert.AreEqual(0x7807, snapshot.HybridPeciLimit05A4Raw);
        Assert.AreEqual(PowerInletKind.Barrel, snapshot.PowerInlet?.Inlet);

        Assert.IsNull(FanHardwareProfileRegistry.TryResolve(identity));
        var actp = new AdapterPowerLimitService(() => backend, () => model, () => identity);
        Assert.IsNull(actp.CurrentProfile);
        Assert.IsFalse(actp.ApplyPreset(330, ratedAdapterConfirmed: true).Success);
        Assert.DoesNotContain(PreySenseDriverBackend.IOCTL_PHYS_WRITE, ops.RecordedIoctls);

        var controller = new CpuPowerLimitController(backend);
        var quietApply = controller.ExecuteCombinedTransaction(
            mchbar,
            pl1Watts: 40,
            pl2Watts: 80,
            pl2Enable: true,
            tauSeconds: 28,
            staticPl1FloorWatts: 70,
            staticPl2FloorWatts: 80);
        Assert.IsTrue(quietApply.Success, quietApply.Status);
        Assert.IsFalse(quietApply.MsrUpdated);
        Assert.IsTrue(quietApply.MmioUpdated);
        Assert.AreEqual(40, controller.ReadMmioPowerLimits(mchbar).Pl1Watts);
        Assert.AreEqual(70, controller.ReadMsrPowerLimits().Pl1Watts);

        var aboveFloorApply = controller.ExecuteCombinedTransaction(
            mchbar,
            pl1Watts: 90,
            pl2Watts: 100,
            pl2Enable: true,
            tauSeconds: 28,
            staticPl1FloorWatts: 70,
            staticPl2FloorWatts: 80);
        Assert.IsTrue(aboveFloorApply.Success, aboveFloorApply.Status);
        Assert.IsTrue(aboveFloorApply.MsrUpdated);
        Assert.IsTrue(aboveFloorApply.MmioUpdated);
        Assert.AreEqual(90, controller.ReadMmioPowerLimits(mchbar).Pl1Watts);
        Assert.AreEqual(100, controller.ReadMmioPowerLimits(mchbar).Pl2Watts);
        Assert.AreEqual(90, controller.ReadMsrPowerLimits().Pl1Watts);
        Assert.AreEqual(100, controller.ReadMsrPowerLimits().Pl2Watts);
    }
}
