using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class CpuProchotReadbackTests
{
    private sealed class Backend : ICpuDriverBackend
    {
        public bool IsInitialized => true;
        public ulong Target = (100UL << 16) | (5UL << 24);
        public bool Supported = true;
        public bool ReadMsr(uint address, out ulong value)
        {
            value = address == CpuProchotReadback.PlatformInfoMsr
                ? (Supported ? 1UL << 30 : 0UL)
                : Target;
            return true;
        }
        public bool WriteMsr(uint address, ulong value) => throw new AssertFailedException("Readback must not write.");
        public bool ReadPhysicalDword(ulong address, out uint value) => throw new AssertFailedException("Unexpected.");
        public bool WritePhysicalDword(ulong address, uint value) => throw new AssertFailedException("Unexpected.");
        public bool TryReadMchbar(out ulong address) { address = 0; return false; }
        public void Dispose() { }
    }

    [TestMethod]
    public void Decode_ActivationTemperatureIsTjMaxMinusOffset()
    {
        // TjMax 105, offset 8 → PROCHOT 97 (user PHN16S-71 example).
        ulong raw = (105UL << 16) | (8UL << 24);
        var snap = CpuProchotReadback.TryDecode(raw);
        Assert.IsNotNull(snap);
        Assert.AreEqual(105, snap!.Value.TjMaxCelsius);
        Assert.AreEqual(8, snap.Value.OffsetCelsius);
        Assert.AreEqual(97, snap.Value.ActivationTemperatureCelsius);
        Assert.AreEqual(92, IntelCpuTemperature.ResolveImmediateRawTempC(snap.Value.ActivationTemperatureCelsius));
    }

    [TestMethod]
    public void Read_RequiresProgrammableOffsetSupport()
    {
        var backend = new Backend { Supported = false, Target = (105UL << 16) | (8UL << 24) };
        Assert.IsNull(CpuProchotReadback.Read(backend));

        backend.Supported = true;
        var snap = CpuProchotReadback.Read(backend);
        Assert.IsNotNull(snap);
        Assert.AreEqual(97, snap!.Value.ActivationTemperatureCelsius);
    }

    [TestMethod]
    public void TjMaxAloneIsNotEffectiveThermalLimit()
    {
        Assert.AreEqual(105, IntelCpuTemperature.DecodeTjMaxCelsius(105UL << 16));
        Assert.AreNotEqual(
            IntelCpuTemperature.DecodeTjMaxCelsius(105UL << 16),
            CpuProchotReadback.TryDecode((105UL << 16) | (8UL << 24))!.Value.ActivationTemperatureCelsius);
    }
}
