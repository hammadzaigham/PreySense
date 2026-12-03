using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class CpuProchotReadbackTests
{
    private sealed class Backend : ICpuDriverBackend
    {
        public bool IsInitialized => true;
        public ulong Target = (105UL << 16) | (8UL << 24);
        public bool ReadMsr(uint address, out ulong value)
        {
            value = Target;
            return address == CpuProchotReadback.TemperatureTargetMsr;
        }
        public bool WriteMsr(uint address, ulong value) => throw new AssertFailedException("Readback must not write.");
        public bool ReadPhysicalDword(ulong address, out uint value) => throw new AssertFailedException("Unexpected.");
        public bool WritePhysicalDword(ulong address, uint value) => throw new AssertFailedException("Unexpected.");
        public bool TryReadMchbar(out ulong address) { address = 0; return false; }
        public void Dispose() { }
    }

    [TestMethod]
    public void Decode_ActivationTemperatureIsTjMaxMinusOffset_WithModelMask()
    {
        // TjMax 105, offset 8 → activation 97 (PHN16S-71-style). Mask 0x3F covers bits 29:24.
        ulong raw = (105UL << 16) | (8UL << 24);
        var snap = CpuProchotReadback.TryDecode(raw, IntelTccTempMasks.TigerLake);
        Assert.IsNotNull(snap);
        Assert.AreEqual(105, snap!.Value.TjMaxCelsius);
        Assert.AreEqual(8, snap.Value.OffsetCelsius);
        Assert.AreEqual(97, snap.Value.ActivationTemperatureCelsius);
        Assert.AreEqual(92, IntelCpuTemperature.ResolveImmediateRawTempC(snap.Value.ActivationTemperatureCelsius));
        Assert.IsFalse(snap.Value.Locked);
    }

    [TestMethod]
    public void BiosLocked_StillDecodesActivationTemperature()
    {
        ulong raw = (105UL << 16) | (8UL << 24) | CpuProchotReadback.LockBit;
        var snap = CpuProchotReadback.TryDecode(raw, IntelTccTempMasks.Default);
        Assert.IsNotNull(snap);
        Assert.IsTrue(snap!.Value.Locked);
        Assert.AreEqual(97, snap.Value.ActivationTemperatureCelsius);
    }

    [TestMethod]
    public void NehalemMask_ZeroOffsetField_ActivationEqualsTjMax()
    {
        ulong raw = (100UL << 16) | (0x3FUL << 24); // spurious high bits ignored when mask is 0
        var snap = CpuProchotReadback.TryDecode(raw, IntelTccTempMasks.Nehalem);
        Assert.IsNotNull(snap);
        Assert.AreEqual(0, snap!.Value.OffsetCelsius);
        Assert.AreEqual(100, snap.Value.ActivationTemperatureCelsius);
    }

    [TestMethod]
    public void GoldmontMask_UsesSevenBitOffset()
    {
        ulong raw = (100UL << 16) | (0x40UL << 24); // bit 6 set — only visible with 0x7F mask
        Assert.AreEqual(0x40, CpuProchotReadback.TryDecode(raw, IntelTccTempMasks.Goldmont)!.Value.OffsetCelsius);
        Assert.AreEqual(0x00, CpuProchotReadback.TryDecode(raw, IntelTccTempMasks.TigerLake)!.Value.OffsetCelsius,
            "0x3F must not treat bit 6 as part of TCC offset.");
    }

    [TestMethod]
    public void PackageDigitalReadout_UsesModelSpecificWidth()
    {
        ulong target = 100UL << 16;
        // Bit 23 set in the readout field: 0x7F (SDM-era) clears it; 0xFF (recent) keeps it.
        ulong status = (1UL << 31) | (0x85UL << 16);
        Assert.AreEqual(95, // 0x85 & 0x7F = 0x05 → 100 − 5
            IntelCpuTemperature.DecodePackageTemperature(target, status, IntelTccTempMasks.Broadwell));
        Assert.IsNull(
            IntelCpuTemperature.DecodePackageTemperature(target, status, IntelTccTempMasks.TigerLake),
            "0xFF mask yields distance 0x85 (100−133) outside the valid package °C range.");
    }

    [TestMethod]
    public void Read_NeverWrites()
    {
        var backend = new Backend();
        var snap = CpuProchotReadback.Read(backend, IntelTccTempMasks.TigerLake);
        Assert.IsNotNull(snap);
        Assert.AreEqual(97, snap!.Value.ActivationTemperatureCelsius);
    }

    [TestMethod]
    public void TjMaxAloneIsNotEffectiveThermalLimitWhenOffsetPresent()
    {
        Assert.AreEqual(105, IntelCpuTemperature.DecodeTjMaxCelsius(105UL << 16));
        Assert.AreNotEqual(
            IntelCpuTemperature.DecodeTjMaxCelsius((105UL << 16) | (8UL << 24)),
            CpuProchotReadback.TryDecode((105UL << 16) | (8UL << 24), IntelTccTempMasks.Default)!
                .Value.ActivationTemperatureCelsius);
    }

    [TestMethod]
    public void ResolveMasks_AlderLakeUsesTigerLakeGroup()
    {
        var masks = IntelTccTempMasks.Resolve(family: 6, model: 0x97);
        Assert.AreEqual(IntelTccTempMasks.TigerLake, masks);
    }
}
