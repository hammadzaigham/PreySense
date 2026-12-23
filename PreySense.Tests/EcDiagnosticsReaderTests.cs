using PreySense.Core.Hardware;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class EcDiagnosticsReaderTests
{
    private sealed class FakeEramMemory : IPhysicalMemoryByteAccess
    {
        private readonly Dictionary<ulong, byte> _bytes = new();
        public void WriteBe16(ulong addr, ushort val)
        {
            _bytes[addr] = (byte)(val >> 8);
            _bytes[addr + 1] = (byte)(val & 0xFF);
        }
        public void WriteLe16(ulong addr, ushort val)
        {
            _bytes[addr] = (byte)(val & 0xFF);
            _bytes[addr + 1] = (byte)(val >> 8);
        }
        public List<ulong> Reads { get; } = [];
        public bool ReadPhysicalByte(ulong physicalAddress, out byte value)
        {
            Reads.Add(physicalAddress);
            return _bytes.TryGetValue(physicalAddress, out value);
        }
        public bool WritePhysicalByte(ulong physicalAddress, byte value)
        {
            _bytes[physicalAddress] = value;
            return true;
        }
        public void Dispose() { }
    }

    [TestInitialize]
    public void ResetEramDiscoveryCache() => AcerEramRegion.Reset();

    [TestCleanup]
    public void ClearEramDiscoveryCache() => AcerEramRegion.Reset();

    [TestMethod]
    public void IsPhn16s71EramSupported_RequiresPredatorSignatureNotAdapterModelList()
    {
        var mem = new FakeEramMemory();
        // Nitro Quanta ACTP alone must not unlock Predator ERAM telemetry layout.
        mem.WritePhysicalByte(AcerEramRegion.Phn1671Base + AcerEramRegion.ActpOffset, 0x02);
        Assert.IsFalse(EcDiagnosticsReader.IsPhn16s71EramSupported(mem, "Nitro ANV15-41"));

        // Catalog Predator ERAM without signature remains gated.
        mem.WritePhysicalByte(AcerEramRegion.Phn16s71Base + AcerEramRegion.ActpOffset, 0x08);
        Assert.IsFalse(EcDiagnosticsReader.IsPhn16s71EramSupported(mem, "Predator PHN16S-71"));
    }

    [TestMethod]
    public void DecodeAdapterWattageFromActp_MatchesVerifiedTable()
    {
        Assert.AreEqual(65, EcDiagnosticsReader.DecodeAdapterWattageFromActp(0x00));
        Assert.AreEqual(135, EcDiagnosticsReader.DecodeAdapterWattageFromActp(0x02));
        Assert.AreEqual(280, EcDiagnosticsReader.DecodeAdapterWattageFromActp(0x05));
        Assert.AreEqual(180, EcDiagnosticsReader.DecodeAdapterWattageFromActp(0x07));
        Assert.AreEqual(230, EcDiagnosticsReader.DecodeAdapterWattageFromActp(0x08));
        Assert.AreEqual(330, EcDiagnosticsReader.DecodeAdapterWattageFromActp(0x09));
        Assert.AreEqual(140, EcDiagnosticsReader.DecodeAdapterWattageFromActp(0x0A));
        Assert.AreEqual(400, EcDiagnosticsReader.DecodeAdapterWattageFromActp(0x0B));
        Assert.IsNull(EcDiagnosticsReader.DecodeAdapterWattageFromActp(0xFF));
    }

    [TestMethod]
    [DataRow("Predator PHN16-71", null)]
    [DataRow("predator phn16-71 (retail)", null)]
    [DataRow("Predator PHN16S-71", 230)]
    public void ReadActpDiagnostic_PreservesRawCodeAndUsesOnlyApplicableWattage(string model, int? watts)
    {
        using var memory = new FakeEramMemory();
        ulong address = AcerEramRegion.Phn1671Base + AcerEramRegion.ActpOffset;
        memory.WritePhysicalByte(address, 0x08);

        Assert.AreEqual(((byte?)0x08, watts), EcDiagnosticsReader.ReadActpDiagnostic(memory, AcerEramRegion.Phn1671Base, model));
        Assert.AreEqual(((byte?)null, (int?)null), EcDiagnosticsReader.ReadActpDiagnostic(memory, AcerEramRegion.Phn16s71Base, model));
    }

    [TestMethod]
    public void TryReadEramUInt16BeAndLe_DecodesPl1AndBatteryFields()
    {
        var mem = new FakeEramMemory();
        mem.WriteBe16(AcerEramRegion.Phn16s71Base + 0x14, 0x02D0); // 90.0 W (720 * 0.125)
        mem.WriteLe16(AcerEramRegion.Phn16s71Base + 0x7A, 3042);   // 31.05 -> 31.1 C
        mem.WriteLe16(AcerEramRegion.Phn16s71Base + 0x82, 15392);  // 15392 mV

        Assert.IsTrue(EcDiagnosticsReader.TryReadEramUInt16Be(mem, AcerEramRegion.Phn16s71Base + 0x14, out ushort pl1Raw));
        Assert.AreEqual(90.0, pl1Raw * 0.125, 0.01);

        Assert.IsTrue(EcDiagnosticsReader.TryReadEramUInt16Le(mem, AcerEramRegion.Phn16s71Base + 0x7A, out ushort tempRaw));
        Assert.AreEqual(31.1, Math.Round(tempRaw / 10.0 - 273.15, 1), 0.1);

        Assert.IsTrue(EcDiagnosticsReader.TryReadEramUInt16Le(mem, AcerEramRegion.Phn16s71Base + 0x82, out ushort mvRaw));
        Assert.AreEqual((ushort)15392, mvRaw);
    }

    [TestMethod]
    public void TryReadThermalTelemetryEram_RequiresPredatorSignature_AndOmitsGtmpWhenVgafClear()
    {
        var mem = new FakeEramMemory();
        ulong baseAddr = AcerEramRegion.Phn16s71Base;
        // Without Predator ERM4 signature, thermal ERAM reads stay gated.
        mem.WritePhysicalByte(baseAddr + 0x4E, 0x20); // VGAF=0
        mem.WritePhysicalByte(baseAddr + 0x58, 62);
        mem.WritePhysicalByte(baseAddr + 0x59, 71);
        mem.WriteBe16(baseAddr + 0x5C, 2100);
        mem.WriteBe16(baseAddr + 0x6A, 2050);
        mem.WritePhysicalByte(baseAddr + 0x55, 2);
        Assert.IsFalse(EcDiagnosticsReader.TryReadThermalTelemetryEram(mem, "Predator PHN16S-71", out _));

        // Seed Predator signature at ERM4 (base - 0x100).
        WritePredatorSignature(mem, AcerErm4Table.Phn16s71Base);
        AcerEramRegion.Reset();
        Assert.IsTrue(EcDiagnosticsReader.TryReadThermalTelemetryEram(mem, "Predator PHN16S-71", out var asleep));
        Assert.AreEqual(62, asleep.CpuTempC);
        Assert.IsNull(asleep.GpuTempC);
        Assert.AreEqual(2100, asleep.CpuRpm);
        Assert.AreEqual(2050, asleep.GpuRpm);
        Assert.AreEqual(2, asleep.FanStage);
        Assert.IsFalse(asleep.DgpuActive);

        mem.WritePhysicalByte(baseAddr + 0x4E, 0x30); // VGAF=1
        Assert.IsTrue(EcDiagnosticsReader.TryReadThermalTelemetryEram(mem, "Predator PHN16S-71", out var awake));
        Assert.AreEqual(71, awake.GpuTempC);
        Assert.IsTrue(awake.DgpuActive);
    }

    private static readonly PreySense.Mode.FanReferenceIdentity Macan =
        new("Predator PHN16-73", "V1.28", "1.08") { BoardProduct = "Macan_ARX" };

    [TestMethod]
    public void MacanGpuTemperatureRequiresExactFirmwareAndVerifiedEramButDoesNotUseVgaf()
    {
        using var memory = new FakeEramMemory();
        const ulong gt = 0xFE800559;
        memory.WritePhysicalByte(gt, 72);
        Assert.IsFalse(EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan, out _));

        WritePredatorSignature(memory, AcerErm4Table.Phn16s71Base);
        Assert.IsFalse(EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan with { BiosVersion = "V1.26" }, out _));
        Assert.IsTrue(EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan, out var active));
        Assert.AreEqual(72, active);

        memory.WritePhysicalByte(gt, 0);
        Assert.IsTrue(EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan, out var inactive));
        Assert.IsNull(inactive, "An absent EC reading must keep the qualified temperature-only path selected.");
    }

    [TestMethod]
    public void MacanTemperatureReusesOnlyTheSignatureAndRetriesUnreadSamplesOnDemand()
    {
        using var memory = new FakeEramMemory();
        const ulong gt = 0xFE800559;
        WritePredatorSignature(memory, AcerErm4Table.Phn16s71Base);
        Assert.IsTrue(EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan, out var missing));
        Assert.IsNull(missing);
        Assert.HasCount(9, memory.Reads);

        memory.Reads.Clear();
        Assert.IsFalse(EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan with { BiosVersion = "V1.26" }, out _));
        memory.WritePhysicalByte(gt, 64);
        Assert.IsTrue(EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan, out var current));
        Assert.AreEqual(64, current);
        memory.WritePhysicalByte(gt, 0);
        Assert.IsTrue(EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan, out var idle));
        Assert.IsNull(idle);
        CollectionAssert.AreEqual(new[] { gt, gt }, memory.Reads);

        using var other = new FakeEramMemory();
        other.WritePhysicalByte(gt, 70);
        Assert.IsFalse(EcDiagnosticsReader.TryReadMacanGpuTemperature(other, Macan, out _));
        Assert.DoesNotContain(gt, other.Reads);

        memory.WritePhysicalByte(AcerErm4Table.Phn16s71Base, 0);
        AcerEramRegion.SetBase(AcerEramRegion.Phn16s71Base);
        Assert.IsFalse(AcerEramRegion.TryResolveVerified(memory, Macan.Model, out _, out _),
            "Telemetry evidence must not qualify the general ERAM resolver.");
        AcerEramRegion.Reset();
        Assert.IsFalse(EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan, out _));
    }

    [TestMethod]
    public void MacanSignatureRecoveryPreservesNegativeGeneralDiscovery()
    {
        using var memory = new FakeEramMemory();
        AcerEramRegion.SetBase(AcerEramRegion.Phn16s71Base);
        Assert.IsFalse(AcerEramRegion.TryResolveVerified(memory, Macan.Model, out _, out _));
        Assert.IsFalse(EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan, out _));

        WritePredatorSignature(memory, AcerErm4Table.Phn16s71Base);
        memory.WritePhysicalByte(0xFE800559, 67);
        Assert.IsTrue(EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan, out var sample));
        Assert.AreEqual(67, sample);

        memory.Reads.Clear();
        Assert.IsFalse(AcerEramRegion.TryResolveVerified(memory, Macan.Model, out _, out _));
        Assert.IsEmpty(memory.Reads);
    }

    [TestMethod]
    [DataRow(AcerEramRegion.Phn16s71Base, true)]
    [DataRow(AcerEramRegion.Phn1671Base, false)]
    public void MacanTemperatureCanReuseOnlyMatchingVerifiedDiscovery(ulong discoveredBase, bool matches)
    {
        using var memory = new FakeEramMemory();
        AcerEramRegion.SetBase(discoveredBase);
        WritePredatorSignature(memory, discoveredBase - 0x100);
        Assert.IsTrue(AcerEramRegion.TryResolveVerified(memory, Macan.Model, out _, out _));
        memory.Reads.Clear();
        memory.WritePhysicalByte(0xFE800559, 66);
        Assert.AreEqual(matches, EcDiagnosticsReader.TryReadMacanGpuTemperature(memory, Macan, out var sample));
        Assert.AreEqual(matches ? 66 : (int?)null, sample);
        CollectionAssert.AreEqual(new[] { matches ? 0xFE800559UL : 0xFE800400UL }, memory.Reads);
    }

    [TestMethod]
    public void TryReadPowerInletTelemetry_RequiresPredatorSignature_AndDecodesLivePort1Contract()
    {
        var mem = new FakeEramMemory();
        Assert.IsFalse(EcDiagnosticsReader.TryReadPowerInletTelemetry(mem, "Predator PHN16S-71", out _));

        WritePredatorSignature(mem, AcerErm4Table.Phn16s71Base);
        AcerEramRegion.Reset();
        ulong eubc = AcerEramRegion.Phn16s71Base + EcDiagnosticsReader.EubcOffsetFromEram;
        // Live-verified USB-C Port1 20 V / 5 A / 100 W snapshot shape.
        mem.WritePhysicalByte(eubc + 0x4D, EcPowerInletTelemetrySelection.SourceUsbCPort1);
        mem.WritePhysicalByte(eubc + 0x4A, EcPowerInletTelemetrySelection.SourceUsbCPort1);
        mem.WritePhysicalByte(eubc + 0x4C, 0x17);
        mem.WritePhysicalByte(eubc + 0x16, 0);
        mem.WritePhysicalByte(eubc + 0x27, 0x89);
        mem.WriteBe16(eubc + 0x40, 0);
        mem.WriteBe16(eubc + 0x42, 500);
        mem.WriteBe16(eubc + 0x44, 0);
        mem.WriteBe16(eubc + 0x46, 400);
        mem.WritePhysicalByte(eubc + 0x48, 0);
        mem.WritePhysicalByte(eubc + 0x49, 100);

        Assert.IsTrue(EcDiagnosticsReader.TryReadPowerInletTelemetry(mem, "Predator PHN16S-71", out var inlet));
        Assert.IsTrue(inlet.Supported);
        Assert.AreEqual(PowerInletKind.UsbCPd, inlet.Inlet);
        Assert.IsTrue(inlet.Contract.IsValid);
        Assert.AreEqual(1, inlet.Contract.ActivePort);
        Assert.AreEqual(100, inlet.Contract.NegotiatedWatts);
        Assert.AreEqual(20.0, inlet.Contract.VoltageVolts);
        Assert.AreEqual(5.0, inlet.Contract.CurrentAmps);
    }

    [TestMethod]
    public void TryReadPowerInletTelemetry_UnsupportedWithoutVerifiedPredatorEram()
    {
        var mem = new FakeEramMemory();
        ulong eubc = AcerEramRegion.Phn16s71Base + EcDiagnosticsReader.EubcOffsetFromEram;
        mem.WritePhysicalByte(eubc + 0x4D, 2);
        mem.WritePhysicalByte(eubc + 0x4A, 2);
        Assert.IsFalse(EcDiagnosticsReader.TryReadPowerInletTelemetry(mem, "Nitro ANV15-41", out var telemetry));
        Assert.IsFalse(telemetry.Supported);
    }

    [TestMethod]
    public void TryDecodeEramPowerWatts_DistinguishesValidOutOfRangeAndUnavailable()
    {
        Assert.AreEqual(EramPowerReadingStatus.Unavailable, EcDiagnosticsReader.TryDecodeEramPowerWatts(null, out double? missing));
        Assert.IsNull(missing);

        Assert.AreEqual(EramPowerReadingStatus.Valid, EcDiagnosticsReader.TryDecodeEramPowerWatts(0x02D0, out double? pl1Valid));
        Assert.AreEqual(90.0, pl1Valid);

        Assert.AreEqual(EramPowerReadingStatus.Valid, EcDiagnosticsReader.TryDecodeEramPowerWatts(0x0500, out double? pl2Valid));
        Assert.AreEqual(160.0, pl2Valid);

        // Panther Lake PHN16S-I51 unverified 0x3002 / 0x8002 (1536.2 / 4096.2 W) and 0xFFFF / 0x0000 must be OutOfRange.
        foreach (ushort invalidRaw in new ushort[] { 0x0000, 0x3002, 0x8002, 0xFFFF })
        {
            Assert.AreEqual(EramPowerReadingStatus.OutOfRange,
                EcDiagnosticsReader.TryDecodeEramPowerWatts(invalidRaw, out double? rejected),
                $"Expected OutOfRange for 0x{invalidRaw:X4}");
            Assert.IsNull(rejected);
        }
    }

    [TestMethod]
    public void AcerEramRegionAndEcDiagnosticsReader_AgreeOnVerifiedPredatorBasesAndRejectUnsignedEram()
    {
        foreach (ulong expectedBase in new[] { AcerEramRegion.Phn16s71Base, AcerEramRegion.Phn1671Base })
        {
            AcerEramRegion.Reset();
            var mem = new FakeEramMemory();
            mem.WritePhysicalByte(expectedBase + AcerEramRegion.ActpOffset, 0x08);
            WritePredatorSignature(mem, expectedBase - 0x100UL);

            Assert.IsTrue(AcerEramRegion.TryResolve(mem, out ulong regionBase, out _));
            Assert.IsTrue(EcDiagnosticsReader.TryResolveVerifiedPredatorEramBase(mem, null, out ulong diagBase, out _));
            Assert.AreEqual(expectedBase, regionBase);
            Assert.AreEqual(regionBase, diagBase);
        }

        // Without Predator ERM4 signature, AcerEramRegion may resolve a readable candidate but EcDiagnosticsReader must reject it.
        AcerEramRegion.Reset();
        var unsignedMem = new FakeEramMemory();
        unsignedMem.WritePhysicalByte(AcerEramRegion.Phn16s71Base + AcerEramRegion.ActpOffset, 0x08);
        Assert.IsTrue(AcerEramRegion.TryResolve(unsignedMem, out ulong fallbackBase, out _));
        Assert.AreEqual(AcerEramRegion.Phn16s71Base, fallbackBase);
        Assert.IsFalse(EcDiagnosticsReader.TryResolveVerifiedPredatorEramBase(unsignedMem, null, out _, out _));
    }

    [TestMethod]
    public void TryResolveVerified_CachesNegativeResultPerBackendAndModel()
    {
        AcerEramRegion.Reset();
        try
        {
            var mem = new CountingUnverifiedMemory();
            Assert.IsFalse(AcerEramRegion.TryResolveVerified(mem, "Unknown Model", out _, out _));
            int firstReads = mem.ReadCount;
            Assert.IsGreaterThan(0, firstReads);

            Assert.IsFalse(AcerEramRegion.TryResolveVerified(mem, "Unknown Model", out _, out _));
            Assert.AreEqual(firstReads, mem.ReadCount, "Repeated unverified check must use negative cache without re-probing memory.");

            AcerEramRegion.Reset();
            Assert.IsFalse(AcerEramRegion.TryResolveVerified(mem, "Unknown Model", out _, out _));
            Assert.IsGreaterThan(firstReads, mem.ReadCount, "Reset must clear the negative cache.");
        }
        finally
        {
            AcerEramRegion.Reset();
        }
    }

    private sealed class CountingUnverifiedMemory : IPhysicalMemoryByteAccess
    {
        public int ReadCount { get; private set; }
        public bool ReadPhysicalByte(ulong address, out byte value)
        {
            ReadCount++;
            value = 0;
            return false;
        }
        public bool WritePhysicalByte(ulong address, byte value) => false;
        public void Dispose() { }
    }

    private static void WritePredatorSignature(FakeEramMemory mem, ulong erm4Base)
    {
        // "Predator" ASCII at ERM4 base — AcerErm4Table.HasPredatorSignature scans this region.
        foreach (var (offset, ch) in new (ulong, byte)[]
                 {
                     (0, (byte)'P'), (1, (byte)'r'), (2, (byte)'e'), (3, (byte)'d'),
                     (4, (byte)'a'), (5, (byte)'t'), (6, (byte)'o'), (7, (byte)'r')
                 })
        {
            mem.WritePhysicalByte(erm4Base + offset, ch);
        }
    }
}
