using System;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class FanControlCoordinatorTests
{
    private sealed class MockFanAdapter : IFanHardwareAdapter
    {
        public FanFamilyId Family { get; init; }
        public bool HasOwnedTable { get; set; }
        public bool RequiresResumeOwnershipProof { get; init; }
        public bool ApplyResult { get; set; } = true;
        public bool RestoreResult { get; set; } = true;
        public bool VerifyFactoryResult { get; set; }
        public bool VerifyOwnedAfterResumeResult { get; set; }
        public int ApplyCalls { get; private set; }
        public int RestoreCalls { get; private set; }
        public byte? LastAppliedMode { get; private set; }
        public byte? LastRestoredMode { get; private set; }

        public bool TryReadLiveFactoryTable(byte wmiMode, int variantBit, out FactoryFanTable? table, out string? sourceDetail)
        {
            table = null;
            sourceDetail = null;
            return false;
        }

        public bool TryVerifyFactoryTable(byte wmiMode, int variantBit, out string detail)
        {
            detail = VerifyFactoryResult ? "Factory verified" : "Mismatch";
            return VerifyFactoryResult;
        }

        public bool TryApplyTable(byte wmiMode, ReadOnlySpan<byte> table132, out string detail)
        {
            ApplyCalls++;
            LastAppliedMode = wmiMode;
            if (!ApplyResult)
            {
                detail = "Simulated write failure";
                return false;
            }
            HasOwnedTable = true;
            detail = "Applied";
            return true;
        }

        public bool TryRestoreFactoryTable(byte wmiMode, int variantBit, out string detail)
        {
            RestoreCalls++;
            LastRestoredMode = wmiMode;
            if (!RestoreResult)
            {
                detail = "Simulated restore failure";
                return false;
            }
            HasOwnedTable = false;
            detail = "Restored";
            return true;
        }

        public bool TryEncodeFirmwareProfile(FanCurveProfile profile, FactoryFanTable factory, out byte[] bytes, out string? error)
        {
            bytes = new byte[132];
            error = null;
            return true;
        }

        public bool VerifyOwnedTableAfterResume(byte wmiMode, int variantBit, ReadOnlySpan<byte> expectedOwnedTable132) =>
            VerifyOwnedAfterResumeResult;
    }

    public static IEnumerable<object[]> AllFamilies()
    {
        yield return [FanFamilyId.Neo16S, true];
        yield return [FanFamilyId.Macan, true];
        yield return [FanFamilyId.Compass, false];
        yield return [FanFamilyId.Zpc, false];
        yield return [FanFamilyId.Discovery, false];
    }

    [TestMethod]
    [DynamicData(nameof(AllFamilies))]
    public void ApplyAndRestore_TracksOwnershipAndClearsOnRestore(FanFamilyId family, bool requiresProof)
    {
        var coordinator = new FanControlCoordinator();
        var adapter = new MockFanAdapter { Family = family, RequiresResumeOwnershipProof = requiresProof };
        byte[] table = new byte[132];
        table[0] = 42;

        Assert.IsTrue(coordinator.TryApplyNativeTable(adapter, wmiMode: 0x05, table, out _));
        Assert.IsTrue(coordinator.IsNativeEcTableApplied);
        Assert.AreEqual((byte)0x05, coordinator.OwnedMode);
        Assert.IsTrue(coordinator.HasAnyOwnedTable(adapter));

        Assert.IsTrue(coordinator.TryRestoreFactoryTableIfOwned(adapter, wmiMode: 0x05, variantBit: 0, out _));
        Assert.IsFalse(coordinator.IsNativeEcTableApplied);
        Assert.AreEqual((byte)0xFF, coordinator.OwnedMode);
        Assert.IsFalse(coordinator.HasAnyOwnedTable(adapter));
        Assert.AreEqual(1, adapter.RestoreCalls);
    }

    [TestMethod]
    public void FailedApply_DoesNotMarkTableOwned()
    {
        var coordinator = new FanControlCoordinator();
        var adapter = new MockFanAdapter { Family = FanFamilyId.Zpc, ApplyResult = false };

        Assert.IsFalse(coordinator.TryApplyNativeTable(adapter, wmiMode: 0x05, new byte[132], out string detail));
        Assert.AreEqual("Simulated write failure", detail);
        Assert.IsFalse(coordinator.IsNativeEcTableApplied);
        Assert.IsFalse(coordinator.HasAnyOwnedTable(adapter));
    }

    [TestMethod]
    public void ReconcileAfterResume_RequiresOwnershipProof_SkipsWriteWhenUnproven()
    {
        var coordinator = new FanControlCoordinator();
        var adapter = new MockFanAdapter
        {
            Family = FanFamilyId.Neo16S,
            RequiresResumeOwnershipProof = true,
            VerifyFactoryResult = false,
            VerifyOwnedAfterResumeResult = false
        };

        Assert.IsTrue(coordinator.TryApplyNativeTable(adapter, wmiMode: 0x04, new byte[132], out _));

        bool restored = coordinator.ReconcileAfterResume(adapter, activeMode: 0x04, variantBit: 0, () => true, out string detail);
        Assert.IsFalse(restored);
        StringAssert.Contains(detail, "ownership proof failed");
        Assert.AreEqual(0, adapter.RestoreCalls);
        Assert.IsTrue(coordinator.ResumeRequiresOwnershipProof);
    }

    [TestMethod]
    public void ReconcileAfterResume_WithValidOwnedProof_RestoresAndClearsState()
    {
        var coordinator = new FanControlCoordinator();
        var adapter = new MockFanAdapter
        {
            Family = FanFamilyId.Macan,
            RequiresResumeOwnershipProof = true,
            VerifyFactoryResult = false,
            VerifyOwnedAfterResumeResult = true
        };

        Assert.IsTrue(coordinator.TryApplyNativeTable(adapter, wmiMode: 0x01, new byte[132], out _));

        bool restored = coordinator.ReconcileAfterResume(adapter, activeMode: 0x01, variantBit: 0, () => true, out _);
        Assert.IsTrue(restored);
        Assert.AreEqual(1, adapter.RestoreCalls);
        Assert.IsFalse(coordinator.IsNativeEcTableApplied);
        Assert.IsFalse(coordinator.ResumeRequiresOwnershipProof);
    }

    [TestMethod]
    public void RestoreOnShutdown_FallsBackToOwnedModeWhenLiveModeUnavailable()
    {
        var coordinator = new FanControlCoordinator();
        var adapter = new MockFanAdapter { Family = FanFamilyId.Compass };
        Assert.IsTrue(coordinator.TryApplyNativeTable(adapter, wmiMode: 0x05, new byte[132], out _));

        bool ok = coordinator.RestoreOnShutdown(adapter, () => (false, (byte)0xFF), variantBit: 0, () => true, out _);
        Assert.IsTrue(ok);
        Assert.AreEqual((byte)0x05, adapter.LastRestoredMode);
        Assert.IsFalse(coordinator.IsNativeEcTableApplied);
    }
}
