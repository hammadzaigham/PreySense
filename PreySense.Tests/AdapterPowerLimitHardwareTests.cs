using PreySense.Core.Hardware;

namespace PreySense.Tests;

/// <summary>
/// Live ACTP register validation on verified Quanta hardware.
/// Confirms EC preset readback / restore / failure abort only — not electrical enforcement.
/// Opt-in via PREYSENSE_RUN_HARDWARE_TESTS=1.
/// </summary>
[TestClass]
[DoNotParallelize]
[TestCategory("Hardware")]
public class AdapterPowerLimitHardwareTests
{
    [TestMethod]
    public void Hardware_AdapterPowerLimit_ReadApplyRestoreAndSemanticsAbort()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        AcerEramRegion.Reset();
        var service = new AdapterPowerLimitService();
        Assert.IsTrue(service.CheckCapability(out string cap), cap);
        Assert.IsNotNull(service.CurrentProfile);

        Assert.IsTrue(service.TryResolveRegisterAddress(out ulong address, out string evidence), evidence);
        Console.WriteLine($"ACTP address 0x{address:X8}: {evidence}");

        var initial = service.ReadPreset();
        Assert.IsTrue(initial.Success, initial.Status);
        Assert.IsTrue(initial.Watts.HasValue, initial.Status);
        int factory = service.GetFactoryDefaultWatts();
        int startWatts = initial.Watts!.Value;
        Console.WriteLine($"Initial ACTP {startWatts} W (0x{initial.RawCode:X2}); factory default {factory} W");

        var applicability = service.GetBarrelPresetApplicability();
        Console.WriteLine($"Barrel ACTP applicability: CanApply={applicability.CanApply}; Inlet={applicability.Inlet}; {applicability.Reason}");
        if (!applicability.CanApply)
        {
            Assert.AreEqual(PowerInletKind.UsbCPd, applicability.Inlet);
            var blocked = service.ApplyPreset(startWatts == factory ? 180 : factory);
            Assert.IsFalse(blocked.Success, blocked.Status);
            StringAssert.Contains(blocked.Status, "USB-C");
            var still = service.ReadPreset();
            Assert.IsTrue(still.Success, still.Status);
            Assert.AreEqual(startWatts, still.Watts, "USB-C gate must leave ACTP unchanged.");
            Console.WriteLine("Live USB-C active: ACTP write blocked; barrel preference preserved. Skip barrel apply/restore.");
            return;
        }

        // Apply a different supported non-experimental preset when available, then restore.
        var presets = service.GetSupportedPresets()
            .Where(p => !p.IsExperimental && p.Watts != startWatts)
            .ToList();
        if (presets.Count == 0)
        {
            // Already on the only non-experimental value — round-trip factory default.
            var same = service.ApplyPreset(startWatts);
            Assert.IsTrue(same.Success, same.Status);
            Assert.AreEqual(startWatts, same.ReadbackWatts);
            Console.WriteLine($"Round-trip same preset OK: {same.Status}");
        }
        else
        {
            int target = presets[0].Watts;
            try
            {
                var applied = service.ApplyPreset(target, ratedAdapterConfirmed: true);
                Assert.IsTrue(applied.Success, applied.Status);
                Assert.AreEqual(target, applied.ReadbackWatts);
                Console.WriteLine($"Applied {target} W: {applied.Status}");
            }
            finally
            {
                var restored = service.ApplyPreset(startWatts, ratedAdapterConfirmed: true);
                Assert.IsTrue(restored.Success, restored.Status);
                Assert.AreEqual(startWatts, restored.ReadbackWatts);
                Console.WriteLine($"Restored {startWatts} W: {restored.Status}");
            }
        }

        // Persistence path used by startup/resume/AC reconnect: apply configured watts again.
        var persist = service.ApplyPreset(startWatts);
        Assert.IsTrue(persist.Success, persist.Status);

        var finalRead = service.ReadPreset();
        Assert.IsTrue(finalRead.Success, finalRead.Status);
        Assert.AreEqual(startWatts, finalRead.Watts);
        Assert.AreEqual(initial.RawCode, finalRead.RawCode, "The original ACTP byte must be restored.");

        Console.WriteLine("EC register readback/restore verified. Electrical draw / PSYS enforcement not measured.");
    }
}
