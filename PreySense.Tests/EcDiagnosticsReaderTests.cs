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
}
