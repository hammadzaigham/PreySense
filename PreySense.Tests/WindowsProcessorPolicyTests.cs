using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Configuration;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class WindowsProcessorPolicyTests
{
    private static readonly Guid MaxFrequencyGuid = new("75b0ae3f-bce0-45a7-8c89-c9611c25e100");
    private static readonly Guid MaxFrequencyClass1Guid = new("75b0ae3f-bce0-45a7-8c89-c9611c25e101");
    private static readonly Guid MaxFrequencyClass2Guid = new("75b0ae3f-bce0-45a7-8c89-c9611c25e102");
    private static readonly Guid EppGuid = new("36687f9e-e3a5-4dbf-b1dc-15eb381c6863");
    private static readonly Guid EppClass1Guid = new("36687f9e-e3a5-4dbf-b1dc-15eb381c6864");
    private static readonly Guid EppClass2Guid = new("36687f9e-e3a5-4dbf-b1dc-15eb381c6865");
    private static readonly Guid SchedulingGuid = new("93b8b6dc-0698-4d1c-9ee4-0644e900c85d");
    private static readonly Guid ShortSchedulingGuid = new("bae08b81-2d5e-4688-ad6a-13243356654b");
    private static readonly Guid ShortThreadRuntimeThresholdGuid = new("d92998c2-6a48-49ca-85d4-8cceec294571");
    private static readonly Guid HeteroPolicyGuid = new("7f2f5cfa-f10c-4823-b5db-e936bc21af0c");
    private static readonly Guid CoreParkingMinCoresGuid = new("0cc5b647-c1df-4637-891a-dec35c318583");
    private static readonly Guid CoreParkingMinCoresClass1Guid = new("0cc5b647-c1df-4637-891a-dec35c318584");
    private static readonly Guid CoreParkingMaxCoresGuid = new("ea062031-0e34-4ff1-9b6d-eb1059334028");

    private static readonly Guid BalancedScheme = new("381b4222-f694-41f0-9685-ff5bb260df2e");

    private static CpuTopologyInfo SingleClassTopology() =>
        new(
            TotalLogicalProcessors: 16,
            PhysicalCores: 8,
            EfficiencyClasses: Array.AsReadOnly<byte>([0]),
            CoreCountByClass: new Dictionary<byte, int> { [0] = 8 });

    private static CpuTopologyInfo HybridTwoClassTopology() =>
        new(
            TotalLogicalProcessors: 24,
            PhysicalCores: 16,
            EfficiencyClasses: Array.AsReadOnly<byte>([0, 1]),
            CoreCountByClass: new Dictionary<byte, int> { [0] = 8, [1] = 8 });

    private static CpuTopologyInfo HybridThreeClassTopology() =>
        new(
            TotalLogicalProcessors: 26,
            PhysicalCores: 18,
            EfficiencyClasses: Array.AsReadOnly<byte>([0, 1, 2]),
            CoreCountByClass: new Dictionary<byte, int> { [0] = 2, [1] = 8, [2] = 8 });

    private static void AssertForbiddenGuidsUntouched(FakePowerSchemeStore store)
    {
        Guid[] forbidden =
        [
            MaxFrequencyClass2Guid,
            EppClass2Guid,
            ShortThreadRuntimeThresholdGuid,
            HeteroPolicyGuid,
            CoreParkingMinCoresGuid,
            CoreParkingMinCoresClass1Guid,
            CoreParkingMaxCoresGuid,
        ];

        foreach (Guid guid in forbidden)
        {
            Assert.IsFalse(store.Writes.Any(w => w.Setting == guid),
                $"Setting {guid} must never be written.");
        }
    }

    [TestMethod]
    public void CpuEfficiencyTopology_Detect_ReturnsConsistentCounts()
    {
        CpuTopologyInfo detected = CpuEfficiencyTopology.Detect();

        Assert.IsGreaterThan(0, detected.TotalLogicalProcessors);
        Assert.IsGreaterThan(0, detected.PhysicalCores);
        Assert.IsGreaterThanOrEqualTo(detected.PhysicalCores, detected.TotalLogicalProcessors);
        Assert.IsNotEmpty(detected.EfficiencyClasses);
        Assert.AreEqual(detected.PhysicalCores, detected.CoreCountByClass.Values.Sum());
        Assert.AreEqual(detected.EfficiencyClasses.Count >= 2, detected.IsHybrid);
        Assert.AreEqual(detected.EfficiencyClasses.Contains((byte)1), detected.HasClass1);
        Assert.AreEqual(detected.EfficiencyClasses.Contains((byte)2), detected.HasClass2);
    }

    [TestMethod]
    public void SingleClassTopology_MapsPCoreToClass0_AndSkipsHybridAndClass2Guids()
    {
        var topology = SingleClassTopology();
        Assert.IsFalse(topology.IsHybrid);
        Assert.IsFalse(topology.HasClass1);
        Assert.IsFalse(topology.HasClass2);

        var store = new FakePowerSchemeStore(BalancedScheme);
        store.SeedAllStandardSettings(BalancedScheme, ac: 0, dc: 0);
        store.Seed(BalancedScheme, MaxFrequencyClass2Guid, 0, 0);
        store.Seed(BalancedScheme, EppClass2Guid, 50, 50);

        ProcessorPolicySnapshot? snapshot = null;
        var request = new ProcessorPolicyRequest(
            ApplyEnabled: true,
            PCoreMaxFrequencyMhz: 3800,
            ECoreMaxFrequencyMhz: 2400,
            PCoreEpp: 25,
            ECoreEpp: 75,
            SchedulingPolicy: 2,
            ShortSchedulingPolicy: 3);

        var result = WindowsProcessorPolicy.Apply(request, topology, store, ref snapshot);

        Assert.IsTrue(result.Success);
        Assert.IsTrue(result.ReadbackVerified);
        Assert.AreEqual((3800u, 3800u), store.Get(BalancedScheme, MaxFrequencyGuid));
        Assert.AreEqual((25u, 25u), store.Get(BalancedScheme, EppGuid));

        Guid[] writtenSettings = store.Writes.Select(w => w.Setting).Distinct().ToArray();
        CollectionAssert.AreEquivalent(new[] { MaxFrequencyGuid, EppGuid }, writtenSettings);

        Assert.IsFalse(store.Writes.Any(w => w.Setting == MaxFrequencyClass1Guid));
        Assert.IsFalse(store.Writes.Any(w => w.Setting == EppClass1Guid));
        Assert.IsFalse(store.Writes.Any(w => w.Setting == SchedulingGuid));
        Assert.IsFalse(store.Writes.Any(w => w.Setting == ShortSchedulingGuid));
        AssertForbiddenGuidsUntouched(store);
    }

    [TestMethod]
    public void TwoClassHybridTopology_MapsPCoreToClass1_ECoreToClass0_AndNeverTouchesClass2()
    {
        var topology = HybridTwoClassTopology();
        Assert.IsTrue(topology.IsHybrid);
        Assert.IsTrue(topology.HasClass1);
        Assert.IsFalse(topology.HasClass2);

        var store = new FakePowerSchemeStore(BalancedScheme);
        store.SeedAllStandardSettings(BalancedScheme, ac: 0, dc: 0);
        store.Seed(BalancedScheme, MaxFrequencyClass2Guid, 0, 0);
        store.Seed(BalancedScheme, EppClass2Guid, 50, 50);

        ProcessorPolicySnapshot? snapshot = null;
        var request = new ProcessorPolicyRequest(
            ApplyEnabled: true,
            PCoreMaxFrequencyMhz: 4800,
            ECoreMaxFrequencyMhz: 3200,
            PCoreEpp: 15,
            ECoreEpp: 70,
            SchedulingPolicy: 2,
            ShortSchedulingPolicy: 4);

        var result = WindowsProcessorPolicy.Apply(request, topology, store, ref snapshot);

        Assert.IsTrue(result.Success);
        Assert.IsTrue(result.ReadbackVerified);
        Assert.AreEqual((4800u, 4800u), store.Get(BalancedScheme, MaxFrequencyClass1Guid));
        Assert.AreEqual((15u, 15u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((3200u, 3200u), store.Get(BalancedScheme, MaxFrequencyGuid));
        Assert.AreEqual((70u, 70u), store.Get(BalancedScheme, EppGuid));
        Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
        Assert.AreEqual((4u, 4u), store.Get(BalancedScheme, ShortSchedulingGuid));
        AssertForbiddenGuidsUntouched(store);
    }

    [TestMethod]
    public void ThreeClassTopology_StillNeverTouchesClass2Guids()
    {
        var topology = HybridThreeClassTopology();
        Assert.IsTrue(topology.IsHybrid);
        Assert.IsTrue(topology.HasClass1);
        Assert.IsTrue(topology.HasClass2);

        var store = new FakePowerSchemeStore(BalancedScheme);
        store.SeedAllStandardSettings(BalancedScheme, ac: 100, dc: 100);
        store.Seed(BalancedScheme, MaxFrequencyClass2Guid, 0, 0);
        store.Seed(BalancedScheme, EppClass2Guid, 50, 50);

        ProcessorPolicySnapshot? snapshot = null;
        var request = new ProcessorPolicyRequest(
            ApplyEnabled: true,
            PCoreMaxFrequencyMhz: 4500,
            ECoreMaxFrequencyMhz: 3000,
            PCoreEpp: 20,
            ECoreEpp: 60);

        var result = WindowsProcessorPolicy.Apply(request, topology, store, ref snapshot);

        Assert.IsTrue(result.Success);
        Assert.AreEqual((4500u, 4500u), store.Get(BalancedScheme, MaxFrequencyClass1Guid));
        Assert.AreEqual((3000u, 3000u), store.Get(BalancedScheme, MaxFrequencyGuid));
        AssertForbiddenGuidsUntouched(store);
    }

    [TestMethod]
    public void UnmodifiedNullVsExplicitZeroUnlimited_BehaveDistinctly()
    {
        var topology = HybridTwoClassTopology();
        var store = new FakePowerSchemeStore(BalancedScheme);
        store.Seed(BalancedScheme, MaxFrequencyClass1Guid, ac: 4200, dc: 3100);
        store.Seed(BalancedScheme, EppClass1Guid, ac: 33, dc: 60);

        ProcessorPolicySnapshot? snapshot = null;

        // PCoreMaxFrequencyMhz = null leaves PROCFREQMAX1 untouched.
        var nullResult = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, PCoreMaxFrequencyMhz: null, PCoreEpp: 20),
            topology, store, ref snapshot);

        Assert.IsTrue(nullResult.Success);
        Assert.IsFalse(store.Writes.Any(w => w.Setting == MaxFrequencyClass1Guid));
        Assert.AreEqual((4200u, 3100u), store.Get(BalancedScheme, MaxFrequencyClass1Guid));
        Assert.AreEqual((20u, 20u), store.Get(BalancedScheme, EppClass1Guid));

        // PCoreMaxFrequencyMhz = 0 explicitly writes 0 (Unlimited) to PROCFREQMAX1.
        var zeroResult = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, PCoreMaxFrequencyMhz: 0, PCoreEpp: 20),
            topology, store, ref snapshot);

        Assert.IsTrue(zeroResult.Success);
        Assert.IsTrue(store.Writes.Any(w => w.Setting == MaxFrequencyClass1Guid && w.Ac == 0 && w.Dc == 0));
        Assert.AreEqual((0u, 0u), store.Get(BalancedScheme, MaxFrequencyClass1Guid));
    }

    [TestMethod]
    public void SchedulingPolicies_WriteIndependently_AndNeverTouchForbiddenPolicyGuids()
    {
        var topology = HybridTwoClassTopology();
        var store = new FakePowerSchemeStore(BalancedScheme);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 5, dc: 5);
        store.Seed(BalancedScheme, ShortSchedulingGuid, ac: 5, dc: 5);

        ProcessorPolicySnapshot? snapshot = null;

        // Setting only SchedulingPolicy = 2 leaves SHORTSCHEDPOLICY untouched.
        var first = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, SchedulingPolicy: 2, ShortSchedulingPolicy: null),
            topology, store, ref snapshot);

        Assert.IsTrue(first.Success);
        Assert.AreEqual((2u, 2u), store.Get(BalancedScheme, SchedulingGuid));
        Assert.AreEqual((5u, 5u), store.Get(BalancedScheme, ShortSchedulingGuid));
        Assert.IsTrue(store.Writes.Any(w => w.Setting == SchedulingGuid));
        Assert.IsFalse(store.Writes.Any(w => w.Setting == ShortSchedulingGuid));
        AssertForbiddenGuidsUntouched(store);

        // Setting both independently writes each to its own GUID.
        store.ClearRecordedCalls();
        var second = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, SchedulingPolicy: 3, ShortSchedulingPolicy: 1),
            topology, store, ref snapshot);

        Assert.IsTrue(second.Success);
        Assert.AreEqual((3u, 3u), store.Get(BalancedScheme, SchedulingGuid));
        Assert.AreEqual((1u, 1u), store.Get(BalancedScheme, ShortSchedulingGuid));
        CollectionAssert.AreEquivalent(
            new[] { SchedulingGuid, ShortSchedulingGuid },
            store.Writes.Select(w => w.Setting).Distinct().ToArray());
        AssertForbiddenGuidsUntouched(store);
    }

    [TestMethod]
    [DataRow("961cc777-2547-4f9d-8174-7d86181b8a7a")] // AcerWmi.WindowsPowerOverlayEfficiency
    [DataRow("ded574b5-45a0-4f42-8737-46345c09c238")] // AcerWmi.WindowsPowerOverlayPerformance
    public void AcDcIndependenceAndOverlay_PreservesDistinctOriginalValues_WhenOverlayDefinesSetting(string overlayGuidText)
    {
        Guid overlay = Guid.Parse(overlayGuidText);
        Assert.IsTrue(
            overlay == AcerWmi.WindowsPowerOverlayEfficiency || overlay == AcerWmi.WindowsPowerOverlayPerformance);

        var topology = HybridTwoClassTopology();
        var store = new FakePowerSchemeStore(BalancedScheme, overlay);
        store.Seed(BalancedScheme, MaxFrequencyClass1Guid, ac: 4600, dc: 2900);
        store.Seed(BalancedScheme, EppClass1Guid, ac: 33, dc: 70);
        store.Seed(overlay, MaxFrequencyClass1Guid, ac: 4900, dc: 3100);
        // Intentionally omit EppClass1Guid from overlay so we verify skipping undefined overlay settings in parallel.

        ProcessorPolicySnapshot? snapshot = null;
        var result = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, PCoreMaxFrequencyMhz: 3700, PCoreEpp: 15),
            topology, store, ref snapshot);

        Assert.IsTrue(result.Success);
        Assert.IsTrue(result.ReadbackVerified);
        Assert.IsEmpty(result.Warnings);
        Assert.AreEqual((3700u, 3700u), store.Get(BalancedScheme, MaxFrequencyClass1Guid));
        Assert.AreEqual((15u, 15u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((3700u, 3700u), store.Get(overlay, MaxFrequencyClass1Guid));
        Assert.IsFalse(store.Writes.Any(w => w.Scheme == overlay && w.Setting == EppClass1Guid));
        Assert.AreEqual(1, store.ApplyActiveSchemeCount);

        var restore = WindowsProcessorPolicy.RestoreAll(store, ref snapshot);

        Assert.IsTrue(restore.Success);
        Assert.IsTrue(restore.ReadbackVerified);
        Assert.IsNull(snapshot);
        Assert.AreEqual((4600u, 2900u), store.Get(BalancedScheme, MaxFrequencyClass1Guid));
        Assert.AreEqual((33u, 70u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((4900u, 3100u), store.Get(overlay, MaxFrequencyClass1Guid));
        Assert.AreEqual(2, store.ApplyActiveSchemeCount);
    }

    [TestMethod]
    public void OverlayUndefinedSetting_SkipsOverlayWriteWithoutFailure()
    {
        var topology = HybridTwoClassTopology();
        var store = new FakePowerSchemeStore(BalancedScheme, AcerWmi.WindowsPowerOverlayEfficiency);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 2, dc: 5);
        // Overlay does not define SchedulingGuid.

        ProcessorPolicySnapshot? snapshot = null;
        var result = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, SchedulingPolicy: 3),
            topology, store, ref snapshot);

        Assert.IsTrue(result.Success);
        Assert.IsTrue(result.ReadbackVerified);
        Assert.IsEmpty(result.Warnings);
        Assert.AreEqual((3u, 3u), store.Get(BalancedScheme, SchedulingGuid));
        Assert.IsFalse(store.Writes.Any(w => w.Scheme == AcerWmi.WindowsPowerOverlayEfficiency));

        var restore = WindowsProcessorPolicy.RestoreAll(store, ref snapshot);
        Assert.IsTrue(restore.Success);
        Assert.AreEqual((2u, 5u), store.Get(BalancedScheme, SchedulingGuid));
        Assert.IsNull(snapshot);
    }

    [TestMethod]
    public void SafeRestore_RestoresOwnedSettings_ViaRestoreAll_NullField_AndApplyDisabled()
    {
        var topology = HybridTwoClassTopology();
        var store = new FakePowerSchemeStore(BalancedScheme);
        store.Seed(BalancedScheme, MaxFrequencyClass1Guid, ac: 4800, dc: 3200);
        store.Seed(BalancedScheme, EppClass1Guid, ac: 35, dc: 65);
        store.Seed(BalancedScheme, SchedulingGuid, ac: 2, dc: 5);

        ProcessorPolicySnapshot? snapshot = null;
        var apply = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(
                ApplyEnabled: true,
                PCoreMaxFrequencyMhz: 3900,
                PCoreEpp: 10,
                SchedulingPolicy: 4),
            topology, store, ref snapshot);

        Assert.IsTrue(apply.Success);
        Assert.IsNotNull(snapshot);

        // 1) Setting PCoreEpp back to null restores only EppClass1 while keeping the others applied.
        var partialNull = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(
                ApplyEnabled: true,
                PCoreMaxFrequencyMhz: 3900,
                PCoreEpp: null,
                SchedulingPolicy: 4),
            topology, store, ref snapshot);

        Assert.IsTrue(partialNull.Success);
        Assert.AreEqual((35u, 65u), store.Get(BalancedScheme, EppClass1Guid));
        Assert.AreEqual((3900u, 3900u), store.Get(BalancedScheme, MaxFrequencyClass1Guid));
        Assert.AreEqual((4u, 4u), store.Get(BalancedScheme, SchedulingGuid));

        // 2) ApplyEnabled = false restores remaining owned settings and clears snapshot.
        var disabled = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(
                ApplyEnabled: false,
                PCoreMaxFrequencyMhz: 3900,
                SchedulingPolicy: 4),
            topology, store, ref snapshot);

        Assert.IsTrue(disabled.Success);
        Assert.IsNull(snapshot);
        Assert.AreEqual((4800u, 3200u), store.Get(BalancedScheme, MaxFrequencyClass1Guid));
        Assert.AreEqual((2u, 5u), store.Get(BalancedScheme, SchedulingGuid));

        // 3) Re-apply and test RestoreAll directly.
        WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, PCoreMaxFrequencyMhz: 4100),
            topology, store, ref snapshot);
        Assert.AreEqual((4100u, 4100u), store.Get(BalancedScheme, MaxFrequencyClass1Guid));

        var restoreAll = WindowsProcessorPolicy.RestoreAll(store, ref snapshot);
        Assert.IsTrue(restoreAll.Success);
        Assert.IsNull(snapshot);
        Assert.AreEqual((4800u, 3200u), store.Get(BalancedScheme, MaxFrequencyClass1Guid));
    }

    [TestMethod]
    public void SafeRestore_DoesNotOverwriteExternallyModifiedValues()
    {
        var topology = HybridTwoClassTopology();
        var store = new FakePowerSchemeStore(BalancedScheme);
        store.Seed(BalancedScheme, MaxFrequencyClass1Guid, ac: 4800, dc: 3200);
        store.Seed(BalancedScheme, EppClass1Guid, ac: 30, dc: 60);

        ProcessorPolicySnapshot? snapshot = null;
        var apply = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, PCoreMaxFrequencyMhz: 3600, PCoreEpp: 15),
            topology, store, ref snapshot);

        Assert.IsTrue(apply.Success);

        // External agent modifies MaxFrequencyClass1 entirely, and modifies only AC of EppClass1.
        store.Seed(BalancedScheme, MaxFrequencyClass1Guid, ac: 5100, dc: 2500);
        store.Seed(BalancedScheme, EppClass1Guid, ac: 80, dc: 15);
        store.ClearRecordedCalls();

        var restore = WindowsProcessorPolicy.RestoreAll(store, ref snapshot);

        Assert.IsTrue(restore.Success);
        Assert.IsNull(snapshot);
        Assert.IsFalse(store.Writes.Any(w => w.Setting == MaxFrequencyClass1Guid));
        Assert.AreEqual((5100u, 2500u), store.Get(BalancedScheme, MaxFrequencyClass1Guid));
        // External AC (80) preserved; owned DC restored to 60.
        Assert.AreEqual((80u, 60u), store.Get(BalancedScheme, EppClass1Guid));
    }

    [TestMethod]
    public void PartialWriteFailure_ReportsFailureAndWarnings()
    {
        var topology = HybridTwoClassTopology();
        var store = new FakePowerSchemeStore(BalancedScheme);
        store.Seed(BalancedScheme, MaxFrequencyClass1Guid, ac: 4800, dc: 3200);
        store.Seed(BalancedScheme, EppClass1Guid, ac: 30, dc: 60);
        // Simulate partial write: TryWriteAcDc writes only AC and returns false.
        store.WriteHandler = (scheme, setting, ac, dc, backing) =>
        {
            if (setting == MaxFrequencyClass1Guid)
            {
                uint existingDc = backing[(scheme, setting)].Dc;
                backing[(scheme, setting)] = (ac, existingDc);
                return false;
            }
            backing[(scheme, setting)] = (ac, dc);
            return true;
        };

        ProcessorPolicySnapshot? snapshot = null;
        var result = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, PCoreMaxFrequencyMhz: 3600, PCoreEpp: 20),
            topology, store, ref snapshot);

        Assert.IsFalse(result.Success);
        Assert.IsFalse(result.ReadbackVerified);
        Assert.IsNotEmpty(result.Warnings);
        Assert.IsTrue(result.Warnings.Any(w => w.Contains("partial or failed write", StringComparison.OrdinalIgnoreCase)));
        Assert.AreEqual((20u, 20u), store.Get(BalancedScheme, EppClass1Guid));
    }

    [TestMethod]
    public void ReadbackVerificationFailure_ReportsReadbackUnverified()
    {
        var topology = HybridTwoClassTopology();
        var store = new FakePowerSchemeStore(BalancedScheme);
        store.Seed(BalancedScheme, EppClass1Guid, ac: 30, dc: 60);
        // Write reports success, but hardware/OS clamps or ignores the written value on readback.
        store.WriteHandler = (scheme, setting, ac, dc, backing) =>
        {
            backing[(scheme, setting)] = (99u, 99u);
            return true;
        };

        ProcessorPolicySnapshot? snapshot = null;
        var result = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, PCoreEpp: 20),
            topology, store, ref snapshot);

        Assert.IsFalse(result.Success);
        Assert.IsFalse(result.ReadbackVerified);
        Assert.IsTrue(result.Warnings.Any(w => w.Contains("Readback", StringComparison.OrdinalIgnoreCase)));
    }

    [TestMethod]
    public void IntelEpoConflictDetection_FlagsFrequencyAndEpp_ButNotSchedulingOnly()
    {
        var topology = HybridTwoClassTopology();
        var store = new FakePowerSchemeStore(BalancedScheme) { IntelEpoActive = true };
        store.SeedAllStandardSettings(BalancedScheme, ac: 100, dc: 100);

        ProcessorPolicySnapshot? snapshot = null;

        var eppResult = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, PCoreEpp: 25),
            topology, store, ref snapshot);

        Assert.IsTrue(eppResult.Success);
        Assert.IsTrue(eppResult.IntelEpoConflictDetected);
        Assert.IsTrue(eppResult.Warnings.Any(w => w.Contains("Intel EPO", StringComparison.OrdinalIgnoreCase)));

        var freqResult = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, ECoreMaxFrequencyMhz: 2800),
            topology, store, ref snapshot);

        Assert.IsTrue(freqResult.Success);
        Assert.IsTrue(freqResult.IntelEpoConflictDetected);
        Assert.IsTrue(freqResult.Warnings.Any(w => w.Contains("Intel EPO", StringComparison.OrdinalIgnoreCase)));

        var schedOnlyResult = WindowsProcessorPolicy.Apply(
            new ProcessorPolicyRequest(ApplyEnabled: true, SchedulingPolicy: 2, ShortSchedulingPolicy: 3),
            topology, store, ref snapshot);

        Assert.IsTrue(schedOnlyResult.Success);
        Assert.IsFalse(schedOnlyResult.IntelEpoConflictDetected);
        Assert.IsEmpty(schedOnlyResult.Warnings);
    }

    [TestMethod]
    public void ConfigurationService_ModeTuningProcessorPolicyFields_RoundTripValidValues()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), $"preysense-procpol-{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempDir);
        string configPath = Path.Combine(tempDir, ConfigurationService.ConfigFileName);

        try
        {
            using (var service = new ConfigurationService(configPath))
            {
                service.Update(cfg =>
                {
                    cfg.Tuning.Quiet.ApplyCpuProcessorPolicy = true;
                    cfg.Tuning.Quiet.CpuPCoreMaxFrequencyMhz = 0;      // Unlimited
                    cfg.Tuning.Quiet.CpuECoreMaxFrequencyMhz = 10000;  // Upper boundary
                    cfg.Tuning.Quiet.CpuPCoreEpp = 0;                  // Lower boundary
                    cfg.Tuning.Quiet.CpuECoreEpp = 100;                // Upper boundary
                    cfg.Tuning.Quiet.CpuSchedulingPolicy = 0;          // Lower boundary
                    cfg.Tuning.Quiet.CpuShortSchedulingPolicy = 5;     // Upper boundary

                    cfg.Tuning.Balanced.ApplyCpuProcessorPolicy = false;
                    cfg.Tuning.Balanced.CpuPCoreMaxFrequencyMhz = 4200;
                    cfg.Tuning.Balanced.CpuECoreMaxFrequencyMhz = null;
                    cfg.Tuning.Balanced.CpuPCoreEpp = 35;
                    cfg.Tuning.Balanced.CpuECoreEpp = 65;
                    cfg.Tuning.Balanced.CpuSchedulingPolicy = 2;
                    cfg.Tuning.Balanced.CpuShortSchedulingPolicy = null;
                });
            }

            using var reloadedService = new ConfigurationService(configPath);
            var loaded = reloadedService.GetCurrent();

            Assert.IsTrue(loaded.Tuning.Quiet.ApplyCpuProcessorPolicy);
            Assert.AreEqual(0, loaded.Tuning.Quiet.CpuPCoreMaxFrequencyMhz);
            Assert.AreEqual(10000, loaded.Tuning.Quiet.CpuECoreMaxFrequencyMhz);
            Assert.AreEqual(0, loaded.Tuning.Quiet.CpuPCoreEpp);
            Assert.AreEqual(100, loaded.Tuning.Quiet.CpuECoreEpp);
            Assert.AreEqual(0, loaded.Tuning.Quiet.CpuSchedulingPolicy);
            Assert.AreEqual(5, loaded.Tuning.Quiet.CpuShortSchedulingPolicy);
            Assert.IsTrue(loaded.Tuning.Quiet.HasProcessorPolicyValues);

            Assert.IsFalse(loaded.Tuning.Balanced.ApplyCpuProcessorPolicy);
            Assert.AreEqual(4200, loaded.Tuning.Balanced.CpuPCoreMaxFrequencyMhz);
            Assert.IsNull(loaded.Tuning.Balanced.CpuECoreMaxFrequencyMhz);
            Assert.AreEqual(35, loaded.Tuning.Balanced.CpuPCoreEpp);
            Assert.AreEqual(65, loaded.Tuning.Balanced.CpuECoreEpp);
            Assert.AreEqual(2, loaded.Tuning.Balanced.CpuSchedulingPolicy);
            Assert.IsNull(loaded.Tuning.Balanced.CpuShortSchedulingPolicy);
            Assert.IsFalse(loaded.Tuning.Turbo.HasProcessorPolicyValues);
        }
        finally
        {
            if (Directory.Exists(tempDir))
                Directory.Delete(tempDir, recursive: true);
        }
    }

    [TestMethod]
    [DataRow(nameof(ModeTuningConfig.CpuPCoreMaxFrequencyMhz), -1)]
    [DataRow(nameof(ModeTuningConfig.CpuPCoreMaxFrequencyMhz), 10001)]
    [DataRow(nameof(ModeTuningConfig.CpuECoreMaxFrequencyMhz), -1)]
    [DataRow(nameof(ModeTuningConfig.CpuECoreMaxFrequencyMhz), 10001)]
    [DataRow(nameof(ModeTuningConfig.CpuPCoreEpp), -1)]
    [DataRow(nameof(ModeTuningConfig.CpuPCoreEpp), 101)]
    [DataRow(nameof(ModeTuningConfig.CpuECoreEpp), -1)]
    [DataRow(nameof(ModeTuningConfig.CpuECoreEpp), 101)]
    [DataRow(nameof(ModeTuningConfig.CpuSchedulingPolicy), -1)]
    [DataRow(nameof(ModeTuningConfig.CpuSchedulingPolicy), 6)]
    [DataRow(nameof(ModeTuningConfig.CpuShortSchedulingPolicy), -1)]
    [DataRow(nameof(ModeTuningConfig.CpuShortSchedulingPolicy), 6)]
    public void ConfigurationService_Validate_RejectsOutOfRangeProcessorPolicyValues(string propertyName, int invalidValue)
    {
        var config = new PreySenseConfig { SchemaVersion = PreySenseConfig.CurrentSchemaVersion };
        typeof(ModeTuningConfig).GetProperty(propertyName)!.SetValue(config.Tuning.Balanced, invalidValue);

        var ex = Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => ConfigurationService.Validate(config));
        Assert.Contains(propertyName, ex.ParamName ?? string.Empty);
    }

    private sealed class FakePowerSchemeStore : IPowerSchemeStore
    {
        private readonly Guid? _activeScheme;
        private readonly Guid? _overlayScheme;
        private readonly Dictionary<(Guid Scheme, Guid Setting), (uint Ac, uint Dc)> _values = new();

        public FakePowerSchemeStore(Guid? activeScheme, Guid? overlayScheme = null)
        {
            _activeScheme = activeScheme;
            _overlayScheme = overlayScheme;
        }

        public bool IntelEpoActive { get; set; }
        public bool FailActiveSchemeRefresh { get; set; }
        public int ApplyActiveSchemeCount { get; private set; }
        public List<(Guid Scheme, Guid Setting, uint Ac, uint Dc)> Writes { get; } = [];
        public Func<Guid, Guid, uint, uint, Dictionary<(Guid Scheme, Guid Setting), (uint Ac, uint Dc)>, bool>? WriteHandler { get; set; }

        public void Seed(Guid scheme, Guid setting, uint ac, uint dc) =>
            _values[(scheme, setting)] = (ac, dc);

        public void SeedAllStandardSettings(Guid scheme, uint ac, uint dc)
        {
            Seed(scheme, MaxFrequencyGuid, ac, dc);
            Seed(scheme, MaxFrequencyClass1Guid, ac, dc);
            Seed(scheme, EppGuid, ac, dc);
            Seed(scheme, EppClass1Guid, ac, dc);
            Seed(scheme, SchedulingGuid, ac, dc);
            Seed(scheme, ShortSchedulingGuid, ac, dc);
        }

        public (uint Ac, uint Dc) Get(Guid scheme, Guid setting) => _values[(scheme, setting)];

        public void ClearRecordedCalls() => Writes.Clear();

        public bool TryGetActiveScheme(out Guid scheme)
        {
            scheme = _activeScheme ?? Guid.Empty;
            return _activeScheme.HasValue;
        }

        public bool TryGetEffectiveOverlayScheme(out Guid scheme)
        {
            scheme = _overlayScheme ?? Guid.Empty;
            return _overlayScheme.HasValue;
        }

        public bool TryReadAcDc(Guid scheme, Guid setting, out uint ac, out uint dc)
        {
            if (_values.TryGetValue((scheme, setting), out var pair))
            {
                ac = pair.Ac;
                dc = pair.Dc;
                return true;
            }

            ac = dc = 0;
            return false;
        }

        public bool TryWriteAcDc(Guid scheme, Guid setting, uint ac, uint dc)
        {
            Writes.Add((scheme, setting, ac, dc));
            if (WriteHandler is not null)
                return WriteHandler(scheme, setting, ac, dc, _values);

            _values[(scheme, setting)] = (ac, dc);
            return true;
        }

        public bool TryApplyActiveScheme(Guid scheme)
        {
            ApplyActiveSchemeCount++;
            return !FailActiveSchemeRefresh && _activeScheme == scheme;
        }

        public bool IsIntelEpoActive() => IntelEpoActive;
    }
}
