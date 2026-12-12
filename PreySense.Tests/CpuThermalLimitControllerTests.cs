using PreySense.Core.Configuration;
using PreySense.Core.Hardware;

namespace PreySense.Tests;

[TestClass]
public sealed class CpuThermalLimitControllerTests
{
    private const ulong FactoryRaw = (105UL << 16) | (8UL << 24) | (1UL << 15) | (1UL << 32);
    private const ulong OffsetMask = 0x7FUL << 24;

    [TestMethod]
    public void ReconcileWithoutActiveLimitSkipsRegisterReads()
    {
        using var store = CreateStore();
        using var cpu = new FakeCpu();
        var controller = Create(cpu, store);

        controller.Reconcile();
        Assert.AreEqual(0, cpu.Reads);

        store.Update(cfg => cfg.Tuning.CpuThermalLimit = new(TargetCelsius: 90));
        controller.Reconcile();
        Assert.AreEqual(0, cpu.Reads);
    }

    [TestMethod]
    [DataRow(90, 15)]
    [DataRow(98, 7)]
    [DataRow(105, 0)]
    public void GlobalSavedTargetReconcilesOnlyOnDriftAndRestoresExactOffset(int target, int offset)
    {
        using var store = CreateStore();
        using var cpu = new FakeCpu();
        var controller = Create(cpu, store);

        Assert.IsTrue(controller.Apply(true, target, persist: true).Succeeded);
        ulong expected = (FactoryRaw & ~OffsetMask) | ((ulong)offset << 24);
        Assert.AreEqual(expected, cpu.Target);
        Assert.AreEqual(target, controller.ReadStatus().EffectiveCelsius);
        Assert.AreEqual(105, controller.ReadStatus().TjMaxCelsius);
        Assert.AreEqual(97, controller.ReadStatus().FactoryCelsius);
        Assert.IsFalse(controller.Apply(true, 106, persist: true).Succeeded);
        controller.Reconcile();
        Assert.AreEqual(1, cpu.Writes);

        cpu.Target = FactoryRaw;
        Create(cpu, store).Reconcile();
        Assert.AreEqual(expected, cpu.Target);
        Assert.AreEqual(2, cpu.Writes);
        Assert.IsTrue(controller.Apply(false, null, persist: true).Succeeded);
        Assert.AreEqual(FactoryRaw, cpu.Target);
        Assert.IsFalse(store.GetCurrent().Tuning.CpuThermalLimit!.Enabled);
        Assert.IsFalse(store.GetCurrent().Tuning.CpuThermalLimit!.RestorePending);
    }

    [TestMethod]
    public void RuntimeOnlyApplyPreservesFactoryBaselineAcrossRestart()
    {
        using var store = CreateStore();
        using var cpu = new FakeCpu();
        var controller = Create(cpu, store);
        Assert.IsTrue(controller.Apply(true, 85, persist: false).Succeeded);
        Assert.AreEqual(85, controller.ReadStatus().EffectiveCelsius);
        Assert.IsFalse(store.GetCurrent().Tuning.CpuThermalLimit!.Enabled);
        Assert.IsTrue(store.GetCurrent().Tuning.CpuThermalLimit!.RestorePending);
        Create(cpu, store).Reconcile();
        Assert.AreEqual(FactoryRaw, cpu.Target);
        Assert.IsFalse(store.GetCurrent().Tuning.CpuThermalLimit!.RestorePending);
    }

    [TestMethod]
    public void UnverifiedWriteRollsBackOnlyOffsetBits()
    {
        using var store = CreateStore();
        using var cpu = new FakeCpu { RejectFirstWriteAfterMutation = true };
        var controller = Create(cpu, store);
        var result = controller.Apply(true, 90, persist: true);
        Assert.IsFalse(result.Succeeded);
        Assert.Contains("Rollback confirmed", result.Detail);
        Assert.AreEqual(FactoryRaw | 0x10, cpu.Target);
        Assert.AreEqual(2, cpu.Writes);
        Assert.IsFalse(store.GetCurrent().Tuning.CpuThermalLimit!.Enabled);
    }

    [TestMethod]
    public void ModernCpuUsesSeventhOffsetBitAndRestoresIt()
    {
        using var store = CreateStore();
        const ulong initial = (125UL << 16) | (64UL << 24) | 0x10;
        using var cpu = new FakeCpu { Target = initial };
        var controller = Create(cpu, store);
        Assert.AreEqual(61, controller.ReadStatus().FactoryCelsius);
        Assert.AreEqual(60, controller.ReadStatus().MinimumCelsius);
        Assert.IsFalse(controller.Apply(true, 59, persist: true).Succeeded);
        Assert.IsTrue(controller.Apply(true, 60, persist: true).Succeeded);
        Assert.AreEqual((initial & ~OffsetMask) | (65UL << 24), cpu.Target);
        Assert.IsTrue(controller.Apply(false, null, persist: true).Succeeded);
        Assert.AreEqual(initial, cpu.Target);
    }

    [TestMethod]
    public void NarrowOffsetFieldRaisesMinimumTargetAndPublishesOnlyVerifiedReadback()
    {
        using var store = CreateStore();
        using var cpu = new FakeCpu();
        var samples = new List<ulong?>();
        var controller = new CpuThermalLimitController(cpu, store, IntelTccTempMasks.HaswellX,
            IntelTccTempMasks.HaswellX, () => "hardware", samples.Add);
        Assert.AreEqual(90, controller.ReadStatus().MinimumCelsius);
        Assert.IsFalse(controller.Apply(true, 89, persist: true).Succeeded);
        Assert.IsEmpty(samples);

        Assert.IsTrue(controller.Apply(true, 90, persist: true).Succeeded);
        Assert.AreEqual(90, CpuProchotReadback.TryDecode(samples.Single()!.Value, IntelTccTempMasks.HaswellX)?.ActivationTemperatureCelsius);
        Assert.IsTrue(controller.Apply(false, null, persist: true).Succeeded);
        Assert.AreEqual(FactoryRaw, samples.Last());
    }

    [TestMethod]
    [DataRow(true, true, 0xC6)]
    [DataRow(false, false, 0xC6)]
    [DataRow(false, true, 0xFE)]
    public void LockedUnprogrammableAndUnknownCpuRegistersStayReadOnly(bool locked, bool programmable, int model)
    {
        using var store = CreateStore();
        using var cpu = new FakeCpu
        {
            Target = locked ? FactoryRaw | CpuProchotReadback.LockBit : FactoryRaw,
            Programmable = programmable
        };
        var controller = new CpuThermalLimitController(cpu, store, IntelTccTempMasks.Resolve(6, model),
            IntelTccTempMasks.ResolveWritable(6, model), () => "hardware", _ => { });
        Assert.AreEqual(97, controller.ReadStatus().EffectiveCelsius);
        Assert.IsFalse(controller.ReadStatus().CanWrite);
        Assert.IsFalse(controller.Apply(true, 90, persist: true).Succeeded);
        Assert.AreEqual(0, cpu.Writes);
        Assert.IsNull(store.GetCurrent().Tuning.CpuThermalLimit);
    }

    [TestMethod]
    public void SavedBaselineFromDifferentFirmwareCannotRaiseTheLimit()
    {
        using var store = CreateStore();
        using var cpu = new FakeCpu();
        Assert.IsTrue(Create(cpu, store).Apply(true, 85, persist: true).Succeeded);
        ulong previous = cpu.Target;
        var differentFirmware = Create(cpu, store, "updated firmware");
        Assert.IsFalse(differentFirmware.Apply(false, null, persist: true).Succeeded);
        differentFirmware.Reconcile();
        Assert.AreEqual(previous, cpu.Target);
        Assert.AreEqual(1, cpu.Writes);
    }

    private static CpuThermalLimitController Create(FakeCpu cpu, ConfigurationService store, string identity = "hardware") =>
        new(cpu, store, IntelTccTempMasks.Default, IntelTccTempMasks.ResolveWritable(6, 0xC6), () => identity, _ => { });

    private static ConfigurationService CreateStore() => new(Path.Combine(Path.GetTempPath(), $"preysense-tcc-{Guid.NewGuid():N}.json"));

    internal sealed class FakeCpu : ICpuDriverBackend
    {
        public bool IsInitialized => true;
        public ulong Target { get; set; } = FactoryRaw;
        public bool Programmable { get; init; } = true;
        public bool RejectFirstWriteAfterMutation { get; init; }
        public int Reads { get; private set; }
        public int Writes { get; private set; }

        public bool ReadMsr(uint msr, out ulong value)
        {
            Reads++;
            value = msr == CpuProchotReadback.TemperatureTargetMsr ? Target : Programmable ? 1UL << 30 : 0;
            return msr is CpuProchotReadback.TemperatureTargetMsr or 0xCE;
        }

        public bool WriteMsr(uint msr, ulong value)
        {
            Assert.AreEqual(CpuProchotReadback.TemperatureTargetMsr, msr);
            Writes++;
            if (RejectFirstWriteAfterMutation && Writes == 1)
            {
                Target = value | 0x10;
                return false;
            }
            Target = value;
            return true;
        }

        public bool ReadPhysicalDword(ulong physicalAddress, out uint value) => throw new NotSupportedException();
        public bool WritePhysicalDword(ulong physicalAddress, uint value) => throw new NotSupportedException();
        public bool TryReadMchbar(out ulong address) => throw new NotSupportedException();
        public void Dispose() { }
    }
}
