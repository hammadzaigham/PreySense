using PreySense.Core.Hardware;

namespace PreySense.Tests;

[TestClass]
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
        public bool ReadPhysicalByte(ulong physicalAddress, out byte value) =>
            _bytes.TryGetValue(physicalAddress, out value);
        public bool WritePhysicalByte(ulong physicalAddress, byte value)
        {
            _bytes[physicalAddress] = value;
            return true;
        }
        public void Dispose() { }
    }

    [TestInitialize]
    public void ResetEramDiscoveryCache() => AcerEramRegion.Reset();

    [TestMethod]
    public void IsPhn16s71EramSupported_RequiresPredatorSignatureNotAdapterModelList()
    {
        var mem = new FakeEramMemory();
        // Nitro Quanta ACTP alone must not unlock Predator ERAM telemetry layout.
        mem.WritePhysicalByte(AcerEramRegion.Phn1671Base + AcerEramRegion.ActpOffset, 0x02);
        Assert.IsFalse(EcDiagnosticsReader.IsPhn16s71EramSupported(mem, "Nitro ANV15-41"));

        // Catalog Predator ERAM without signature remains gated.
        mem.WritePhysicalByte(EcDiagnosticsReader.Phn16s71EramBase + AcerEramRegion.ActpOffset, 0x08);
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
    public void TryReadEramUInt16BeAndLe_DecodesPl1AndBatteryFields()
    {
        var mem = new FakeEramMemory();
        mem.WriteBe16(EcDiagnosticsReader.Phn16s71EramBase + 0x14, 0x02D0); // 90.0 W (720 * 0.125)
        mem.WriteLe16(EcDiagnosticsReader.Phn16s71EramBase + 0x7A, 3042);   // 31.05 -> 31.1 C
        mem.WriteLe16(EcDiagnosticsReader.Phn16s71EramBase + 0x82, 15392);  // 15392 mV

        Assert.IsTrue(EcDiagnosticsReader.TryReadEramUInt16Be(mem, EcDiagnosticsReader.Phn16s71EramBase + 0x14, out ushort pl1Raw));
        Assert.AreEqual(90.0, pl1Raw * 0.125, 0.01);

        Assert.IsTrue(EcDiagnosticsReader.TryReadEramUInt16Le(mem, EcDiagnosticsReader.Phn16s71EramBase + 0x7A, out ushort tempRaw));
        Assert.AreEqual(31.1, Math.Round(tempRaw / 10.0 - 273.15, 1), 0.1);

        Assert.IsTrue(EcDiagnosticsReader.TryReadEramUInt16Le(mem, EcDiagnosticsReader.Phn16s71EramBase + 0x82, out ushort mvRaw));
        Assert.AreEqual((ushort)15392, mvRaw);
    }

    [TestMethod]
    public void TryReadThermalTelemetryEram_RequiresPredatorSignature_AndOmitsGtmpWhenVgafClear()
    {
        var mem = new FakeEramMemory();
        ulong baseAddr = EcDiagnosticsReader.Phn16s71EramBase;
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
