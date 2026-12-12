using System.Runtime.InteropServices;
using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public sealed class MacanFanReferenceTests
{
    private static readonly FanReferenceIdentity Identity =
        new("Predator PHN16-73", "V1.28", "1.08") { BoardProduct = "Macan_ARX" };

    [TestMethod]
    [DataRow(0, 0, 6350, 6150)]
    [DataRow(1, 1, 6400, 6150)]
    [DataRow(2, 2, 5100, 5150)]
    [DataRow(3, 3, 5070, 5120)]
    [DataRow(4, 2, 5100, 5150)]
    [DataRow(5, 3, 5070, 5120)]
    [DataRow(6, 2, 5100, 5150)]
    [DataRow(7, 3, 5070, 5120)]
    public void QualifiedIdentityExposesReadOnlyFactoryCurvesForEveryMode(
        int selector, int expectedGroup, int cpuCeiling, int gpuCeiling)
    {
        int group = MacanFanReference.DecodeCoolingGroup((byte)(0x20 | selector));
        Assert.AreEqual(expectedGroup, group);
        var reference = FanReferenceResolver.Resolve(Identity, directEcVariantBit: group);
        Assert.IsTrue(reference.HasReadOnlyPreview);
        Assert.IsTrue(reference.HasVerifiedReference);
        Assert.AreEqual(NativeFanTableLayout.Macan, reference.Layout);
        var caps = FanHardwareCapabilities.TryGetVerified(Identity);
        Assert.IsNotNull(caps);
        Assert.IsTrue(caps.FirmwareTableSupported);
        Assert.IsTrue(caps.DirectEcBoostSupported);
        Assert.IsTrue(caps.HybridAbsoluteSoftwareSupported);
        Assert.IsFalse(AdapterPowerLimitService.IsSupportedHardware(Identity.Model));
        var actp = new AdapterPowerLimitService(() => null, () => Identity.Model!, () => Identity);
        Assert.IsNotNull(actp.CurrentProfile);
        CollectionAssert.AreEqual(new byte[] { 0x08, 0x09 }, actp.GetSupportedPresets().Select(p => p.Code).ToArray());

        foreach (byte mode in new byte[] { 0x05, 0x04, 0x01, 0x00, 0x06 })
        {
            var curve = reference.TryGetReadOnlyPreview(mode);
            Assert.IsNotNull(curve);
            Assert.IsTrue(curve.IsModeMappingVerified);
            Assert.AreEqual(cpuCeiling, curve.TerminalCpuRpm);
            Assert.AreEqual(gpuCeiling, curve.TerminalGpuRpm);
            Assert.IsNotEmpty(curve.CpuTemperatures);
            Assert.IsNotEmpty(curve.GpuTemperatures);
            var table = reference.TryGetTable(mode);
            Assert.IsNotNull(table);
            Assert.AreEqual(cpuCeiling, table.MaxCpuRpm);
            Assert.AreEqual(gpuCeiling, table.MaxGpuRpm);
            Assert.IsNull(reference.TryGetZpcFactoryTable(mode));
        }
    }

    [TestMethod]
    public void Issue137CaptureMatchesSoftwareHybridBaselineExactly()
    {
        var factory = MacanFanReference.GetFactoryTable(0x04, 1)!;
        byte[] reported = Convert.FromHexString(
            "00FF2E0037000000000001010533263A2600000000010205382D3D36000000000103053B324039000000000104053E37433C00000000010505423A463F000000000106FF463D4B42000000000007FF4B414E45000000000008FF7F45514A000000000009FF7F7F7F4D00000000000AFF7F7F7F7F00000000000BFF7F7F7F7F1900180600");
        CollectionAssert.AreEqual(NativeEcFanTableController.BuildAbsoluteHybridBaseline(factory), reported);
        Assert.IsFalse(MacanFanReference.MatchesFactoryRecords(6, reported));
    }

    [TestMethod]
    public void ChartsUseTheMacanModeSlots()
    {
        var reference = FanReferenceResolver.Resolve(Identity, directEcVariantBit: 0);
        Assert.AreEqual(55, reference.TryGetReadOnlyPreview(0x05)!.CpuTemperatures[0]);
        Assert.AreEqual(45, reference.TryGetReadOnlyPreview(0x04)!.CpuTemperatures[0]);
        Assert.AreEqual(53, reference.TryGetReadOnlyPreview(0x01)!.GpuTemperatures[0]);
        Assert.AreEqual(56, reference.TryGetReadOnlyPreview(0x00)!.GpuTemperatures[0]);
        Assert.AreEqual(56, reference.TryGetReadOnlyPreview(0x06)!.GpuTemperatures[0]);
    }

    [TestMethod]
    public void ProbeOnlyRaisesOneNormalCpuTargetAndKeepsFactoryTerminal()
    {
        var factory = MacanFanReference.GetFactoryTable(0x01, 0)!;
        byte[] baseline = NativeEcFanTableController.EncodeFactoryTable(factory);
        Assert.IsTrue(MacanFanReference.MatchesFactoryRecords(2, baseline));
        Assert.IsTrue(NativeEcFanTableController.TryCompileMacanProbe(factory, 2, out byte[] candidate));
        Assert.IsFalse(MacanFanReference.MatchesFactoryRecords(2, candidate));
        Assert.IsTrue(FactoryFanReference.TryDecodeLiveXramTable(candidate, 0x01, 0, out var changed, out _));
        Assert.IsNotNull(changed);
        Assert.AreEqual(factory.Stages[2].CpuTargetRpm + 250, changed.Stages[2].CpuTargetRpm);
        Assert.IsTrue(baseline.AsSpan(0, 28).SequenceEqual(candidate.AsSpan(0, 28)));
        Assert.IsTrue(baseline.AsSpan(30).SequenceEqual(candidate.AsSpan(30)));
        Assert.IsFalse(NativeEcFanTableController.TryCompileMacanProbe(factory, 0, out _));
        Assert.IsFalse(NativeEcFanTableController.TryCompileMacanProbe(factory, 11, out _));
    }

    [TestMethod]
    public void PreviewRequiresTheExactFirmwareAndAReadCoolingGroup()
    {
        Assert.IsFalse(FanReferenceResolver.Resolve(Identity).HasReadOnlyPreview);
        Assert.IsFalse(FanReferenceResolver.Resolve(Identity, directEcVariantBit: 4).HasReadOnlyPreview);
        foreach (var unsupported in new[]
        {
            Identity with { BoardProduct = null },
            Identity with { BoardProduct = "Emira_ARX" },
            Identity with { Model = "Predator PH16-73" },
            Identity with { BiosVersion = "V1.26" },
            Identity with { EcVersion = "1.05" }
        })
        {
            var reference = FanReferenceResolver.Resolve(unsupported, directEcVariantBit: 0);
            Assert.IsFalse(reference.HasReadOnlyPreview);
            Assert.IsFalse(reference.SupportsDirectEcVariantSelector);
        }
    }

    [TestMethod]
    [DataRow("Predator PHN16-73", "V1.28", "1.08", "Macan_ARX")]
    [DataRow("Predator PH16-73", "V1.53", "1.05", "Emira_ARX")]
    [DataRow("Predator PH18-73", "V1.54", "1.09", "Vantage_ARX")]
    public void CachedDirectEcBoostStagesRequestsDetectsMaxTakeoverAndRecoversOnMismatch(
        string model, string biosVersion, string ecVersion, string boardProduct)
    {
        AcerEramRegion.Reset();
        AcerErm4Table.Reset();
        var ops = new MockMacanOps();
        ops.SeedPredatorSignature();
        ulong eram = AcerEramRegion.Phn16s71Base;
        ops.PhysicalBytes[eram + AcerEramRegion.ActpOffset] = 0x09;
        ops.PhysicalBytes[eram + DirectEcFanBoostController.CustomFlagsEramOffset] = 0x41; // Auto
        ops.PhysicalBytes[eram + DirectEcFanBoostController.FanModeMirrorEramOffset] = DirectEcFanBoostController.FanModeMirrorAuto;

        using var backend = CreateInitializedBackend(ops);
        var identity = new FanReferenceIdentity(model, biosVersion, ecVersion) { BoardProduct = boardProduct };
        var wmi = new MockBoostWmi(identity, () =>
        {
            // SetGamingFanBehavior loads 0x0AF1/0x0AF2 into EFN1/EFN2.
            ops.PhysicalBytes[eram + DirectEcFanBoostController.CustomFlagsEramOffset] = 0x71;
            ops.PhysicalBytes[eram + DirectEcFanBoostController.FanModeMirrorEramOffset] = DirectEcFanBoostController.FanModeMirrorCustom;
            ops.PhysicalBytes[eram + DirectEcFanBoostController.CpuBoostEramOffset] =
                ops.PhysicalBytes.GetValueOrDefault(eram + DirectEcFanBoostController.CachedCpuBoostEramOffset);
            ops.PhysicalBytes[eram + DirectEcFanBoostController.GpuBoostEramOffset] =
                ops.PhysicalBytes.GetValueOrDefault(eram + DirectEcFanBoostController.CachedGpuBoostEramOffset);
        });

        var controller = new DirectEcFanBoostController(() => backend, wmi);
        Assert.IsTrue(controller.IsDirectEcBoostSupported);

        // 1. Initial Custom activation from Auto stages 0x0AF1/0x0AF2 before EnsureCustomFanBehavior, then verifies EFN1/EFN2.
        ops.PhysicalWrites.Clear();
        Assert.IsTrue(controller.SetFanSpeeds(78, 35));
        Assert.AreEqual("Direct EC Boost (ERAM)", controller.ActiveTransport);
        Assert.AreEqual(1, wmi.EnsureCustomCalls);
        Assert.AreEqual(0, wmi.WmiCustomFallbackCalls);
        Assert.AreEqual((byte)78, ops.PhysicalBytes[eram + DirectEcFanBoostController.CpuBoostEramOffset]);
        Assert.AreEqual((byte)35, ops.PhysicalBytes[eram + DirectEcFanBoostController.GpuBoostEramOffset]);
        CollectionAssert.AreEqual(
            new[] { eram + DirectEcFanBoostController.CachedCpuBoostEramOffset, eram + DirectEcFanBoostController.CachedGpuBoostEramOffset },
            ops.PhysicalWrites.Select(w => w.Addr).ToArray());

        // 2. Subsequent update writes 0x0AF1/0x0AF2 first, then 0x0549/0x054A, and reads back applied EFN1/EFN2.
        ops.PhysicalWrites.Clear();
        Assert.IsTrue(controller.SetFanSpeeds(50, 44));
        Assert.AreEqual("Direct EC Boost (ERAM)", controller.ActiveTransport);
        CollectionAssert.AreEqual(
            new[]
            {
                eram + DirectEcFanBoostController.CachedCpuBoostEramOffset,
                eram + DirectEcFanBoostController.CachedGpuBoostEramOffset,
                eram + DirectEcFanBoostController.CpuBoostEramOffset,
                eram + DirectEcFanBoostController.GpuBoostEramOffset
            },
            ops.PhysicalWrites.Select(w => w.Addr).ToArray());

        // 3. External OEM Max takeover keeps 0x0564=0x71 but flips 0x0AF0 to 0x0A -> must detect and re-activate Custom.
        ops.PhysicalBytes[eram + DirectEcFanBoostController.FanModeMirrorEramOffset] = 0x0A;
        Assert.IsTrue(controller.SetFanSpeeds(50, 44));
        Assert.AreEqual(1, wmi.InvalidateCalls);
        Assert.AreEqual(2, wmi.EnsureCustomCalls);
        Assert.AreEqual(0, wmi.WmiCustomFallbackCalls);

        // 4. Readback mismatch (firmware overwrites EFN1) invalidates cached WMI state and falls back to WMI SetFanControlCustom.
        ops.OverridePhysicalRead[eram + DirectEcFanBoostController.CpuBoostEramOffset] = 99;
        Assert.IsTrue(controller.SetFanSpeeds(60, 44));
        Assert.AreEqual("WMI Boost", controller.ActiveTransport);
        Assert.AreEqual(2, wmi.InvalidateCalls);
        Assert.AreEqual(1, wmi.WmiCustomFallbackCalls);
    }

    [TestMethod]
    public void NativeEcFanTableController_EnforcesMacanAndZbjSelectorsBaselineAndGroupIsolation()
    {
        // Macan group 1 Performance (FANM=1, slot=1*5+1=6)
        var macanOps = new MockMacanOps();
        using var macanBackend = CreateInitializedBackend(macanOps);
        var macanFactory = MacanFanReference.GetFactoryTable(0x04, 1)!;
        byte[] macanBaseline = NativeEcFanTableController.EncodeFactoryTable(macanFactory);
        SeedNativeState(macanOps, selector054E: 0x21, fanm: 1, slot016F: 6, macanBaseline);

        // Reject unrecognized/corrupted live table before acquiring ownership (zero XRAM writes)
        macanOps.XramBytes[0x0800] = 0x55;
        var stages = FanCurveProfile.CreateDefaultNativeStages(macanFactory);
        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, macanFactory, out byte[] macanCandidate));
        Assert.IsFalse(NativeEcFanTableController.TryApplyNativeTable(macanBackend, Identity, 1, macanCandidate, out _));
        Assert.AreEqual(0, macanOps.XramWriteCount);

        // Restore valid baseline, then test wrong 0x016F loaded slot -> rejected without writing
        SeedNativeState(macanOps, selector054E: 0x21, fanm: 1, slot016F: 1, macanBaseline);
        Assert.IsFalse(NativeEcFanTableController.TryApplyNativeTable(macanBackend, Identity, 1, macanCandidate, out _));
        Assert.AreEqual(0, macanOps.XramWriteCount);

        // Correct selection applies and restores cleanly
        SeedNativeState(macanOps, selector054E: 0x21, fanm: 1, slot016F: 6, macanBaseline);
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(macanBackend, Identity, 1, macanCandidate, out string applyDetail), applyDetail);

        // Never restore an old group's table (group 0) into a newly selected group (group 1)
        var oldGroupFactory = MacanFanReference.GetFactoryTable(0x04, 0)!;
        Assert.IsFalse(NativeEcFanTableController.TryRestoreFactoryTable(macanBackend, Identity, oldGroupFactory, out _));
        Assert.IsFalse(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(macanBackend, Identity, variantBit: 0, out _));

        // Matching group restores all 132 bytes
        Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(macanBackend, Identity, variantBit: 1, out string restoreDetail), restoreDetail);

        // ZBJ (PHN16S-71) variant 1 Balanced (FANM=2, slot=1*5+2=7) enforces 0x054E bit-0 and 0x016F
        var zbjIdentity = new FanReferenceIdentity("Predator PHN16S-71", "V1.26", "1.08");
        var zbjOps = new MockMacanOps();
        using var zbjBackend = CreateInitializedBackend(zbjOps);
        var zbjFactory = FactoryFanReference.GetTable(1, 1);
        byte[] zbjBaseline = NativeEcFanTableController.EncodeFactoryTable(zbjFactory);
        var zbjStages = FanCurveProfile.CreateDefaultNativeStages(zbjFactory);
        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(zbjStages, zbjFactory, out byte[] zbjCandidate));

        SeedNativeState(zbjOps, selector054E: 0x01, fanm: 2, slot016F: 2, zbjBaseline); // wrong slot for variant 1
        Assert.IsFalse(NativeEcFanTableController.TryApplyNativeTable(zbjBackend, zbjIdentity, 2, zbjCandidate, out _));
        Assert.AreEqual(0, zbjOps.XramWriteCount);

        SeedNativeState(zbjOps, selector054E: 0x01, fanm: 2, slot016F: 7, zbjBaseline);
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(zbjBackend, zbjIdentity, 2, zbjCandidate, out string zbjApplyDetail), zbjApplyDetail);
        Assert.IsFalse(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(zbjBackend, zbjIdentity, variantBit: 0, out _));
        Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(zbjBackend, zbjIdentity, variantBit: 1, out string zbjRestoreDetail), zbjRestoreDetail);
    }

    [TestMethod]
    public void NativeEcFanTableController_PreservesRestorationObligationWhenSelectionChangesMidWrite()
    {
        var ops = new MockMacanOps();
        using var backend = CreateInitializedBackend(ops);
        var factory = MacanFanReference.GetFactoryTable(0x04, 1)!;
        byte[] baseline = NativeEcFanTableController.EncodeFactoryTable(factory);
        SeedNativeState(ops, selector054E: 0x21, fanm: 1, slot016F: 6, baseline);

        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        stages[1].CpuTargetRpm += 100;
        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, factory, out byte[] candidate));

        // Flip 0x054E to group 0 right after the first XRAM table write -> post-write check fails and rollback must NOT overwrite group 0!
        ops.OnXramWrite = (addr, _) =>
        {
            if (addr == 0x0800)
            {
                ops.XramBytes[NativeEcFanTableController.VariantSelectorAddress] = 0x20;
                ops.XramBytes[NativeEcFanTableController.LoadedSlotAddress] = 1;
            }
        };

        Assert.IsFalse(NativeEcFanTableController.TryApplyNativeTable(backend, Identity, 1, candidate, out string detail));
        StringAssert.Contains(detail, "FAILED");
        NativeEcFanTableController.ClearTrackedOwnershipForTests();
    }

    [TestMethod]
    public void NativeEcFanTableController_RejectsUnknownThirdPartyTable_AndAllowsTrackedOrRecoverablePartialMutation()
    {
        NativeEcFanTableController.ClearTrackedOwnershipForTests();
        var ops = new MockMacanOps();
        using var backend = CreateInitializedBackend(ops);
        var factory = MacanFanReference.GetFactoryTable(0x04, 1)!;
        byte[] baseline = NativeEcFanTableController.EncodeFactoryTable(factory);

        // Build a structurally valid non-factory table (same Stage 11 and ceilings <= factory)
        var thirdPartyStages = FanCurveProfile.CreateDefaultNativeStages(factory);
        thirdPartyStages[1].CpuTargetRpm += 50;
        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(thirdPartyStages, factory, out byte[] unknownThirdParty));

        var ourStages = FanCurveProfile.CreateDefaultNativeStages(factory);
        ourStages[1].CpuTargetRpm += 100;
        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(ourStages, factory, out byte[] ourCandidate));

        // Unknown third-party table must NOT be overwritten by TryApplyNativeTable or TryRestoreFactoryTable
        SeedNativeState(ops, selector054E: 0x21, fanm: 1, slot016F: 6, unknownThirdParty);
        Assert.IsFalse(NativeEcFanTableController.TryApplyNativeTable(backend, Identity, 1, ourCandidate, out string applyUnknownDetail));
        StringAssert.Contains(applyUnknownDetail, "unknown non-factory");
        Assert.IsFalse(NativeEcFanTableController.TryRestoreFactoryTable(backend, Identity, factory, out string restoreUnknownDetail));
        StringAssert.Contains(restoreUnknownDetail, "unknown non-factory");
        Assert.AreEqual(0, ops.XramWriteCount);

        // Factory baseline -> TryApplyNativeTable -> positively tracked owned table -> subsequent apply & restore succeed
        SeedNativeState(ops, selector054E: 0x21, fanm: 1, slot016F: 6, baseline);
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, Identity, 1, ourCandidate, out string d1), d1);
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(backend, Identity, 1, unknownThirdParty, out string d2), d2);

        // Simulate a recoverable partial mutation after a failed write + failed rollback
        int writes = 0;
        ops.OnXramWrite = (addr, _) =>
        {
            if (addr >= 0x0800 && ++writes == 3)
                ops.XramBytes[NativeEcFanTableController.FanmAddress] = 0; // force mid-write abort
        };
        Assert.IsFalse(NativeEcFanTableController.TryApplyNativeTable(backend, Identity, 1, ourCandidate, out _));
        ops.OnXramWrite = null;
        ops.XramBytes[NativeEcFanTableController.FanmAddress] = 1; // return to same mode/slot with partial table

        Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTable(backend, Identity, factory, out string d3), d3);
        NativeEcFanTableController.ClearTrackedOwnershipForTests();
    }

    [TestMethod]
    public void NativeEcFanTableController_PreservesPartialMutationEvidence_WhenRecoveryFailsMidWrite()
    {
        NativeEcFanTableController.ClearTrackedOwnershipForTests();
        var ops = new MockMacanOps();
        using var backend = CreateInitializedBackend(ops);
        var factory = MacanFanReference.GetFactoryTable(0x04, 1)!;
        byte[] baseline = NativeEcFanTableController.EncodeFactoryTable(factory);

        // Candidate 1 raises Stage 1 and Stage 2 so partial mutation leaves Stage 1/2 modified.
        var stages1 = FanCurveProfile.CreateDefaultNativeStages(factory);
        stages1[1].CpuTargetRpm += 100;
        stages1[2].CpuTargetRpm += 100;
        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages1, factory, out byte[] candidate1));

        SeedNativeState(ops, selector054E: 0x21, fanm: 1, slot016F: 6, baseline);

        // Fail mid-write on candidate1 after Stage 1's bytes are written.
        int writes1 = 0;
        ops.OnXramWrite = (addr, _) =>
        {
            if (addr >= 0x0800 && ++writes1 == 3)
                ops.XramBytes[NativeEcFanTableController.FanmAddress] = 0;
        };
        Assert.IsFalse(NativeEcFanTableController.TryApplyNativeTable(backend, Identity, 1, candidate1, out _));

        // Return to mode 1, then fail recovery mid-write after writing 1 byte of factory back.
        ops.XramBytes[NativeEcFanTableController.FanmAddress] = 1;
        int writes2 = 0;
        ops.OnXramWrite = (addr, _) =>
        {
            if (addr >= 0x0800 && ++writes2 == 1)
                ops.XramBytes[NativeEcFanTableController.FanmAddress] = 0;
        };
        Assert.IsFalse(NativeEcFanTableController.TryRestoreFactoryTable(backend, Identity, factory, out _));

        // Return to mode 1 cleanly: a second recovery attempt must still recognize PreySense's partial mutation and succeed.
        ops.OnXramWrite = null;
        ops.XramBytes[NativeEcFanTableController.FanmAddress] = 1;
        Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTable(backend, Identity, factory, out string detail), detail);
        NativeEcFanTableController.ClearTrackedOwnershipForTests();
    }

    [TestMethod]
    [DoNotParallelize]
    public void Neo16SMacanFanAdapter_VerifyOwnedTableAfterResume_AllowsZeroRpmTerminalCeiling()
    {
        NativeEcFanTableController.ClearTrackedOwnershipForTests();
        var ops = new MockMacanOps();
        using var backend = CreateInitializedBackend(ops);
        var factory = MacanFanReference.GetFactoryTable(0x04, 1)!;
        byte[] baseline = NativeEcFanTableController.EncodeFactoryTable(factory);
        SeedNativeState(ops, selector054E: 0x21, fanm: 1, slot016F: 6, baseline);

        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        foreach (var s in stages)
        {
            s.CpuTargetRpm = 0;
            s.GpuTargetRpm = 0;
        }
        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(
            stages, factory, out byte[] zeroCeilingTable, out string? encodeError,
            customCpuCeilingRpm: 0, customGpuCeilingRpm: 0), encodeError);

        var adapter = new Neo16SMacanFanAdapter(
            FanFamilyId.Macan, () => backend, () => Identity, () => (true, (byte)0x04));
        var coordinator = new FanControlCoordinator();

        try
        {
            Assert.IsTrue(coordinator.TryApplyNativeTable(adapter, wmiMode: 0x04, zeroCeilingTable, out string applyDetail), applyDetail);
            // Factory-table reads must still reject a 0-RPM terminal ceiling.
            Assert.IsFalse(adapter.TryReadLiveFactoryTable(wmiMode: 0x04, variantBit: 1, out _, out _));
            // Resume ownership verification must accept the PreySense-owned 0-RPM ceiling table and restore factory.
            Assert.IsTrue(adapter.VerifyOwnedTableAfterResume(wmiMode: 0x04, variantBit: 1, zeroCeilingTable));
            Assert.IsTrue(coordinator.ReconcileAfterResume(adapter, activeMode: 0x04, variantBit: 1, () => true, out string restoreDetail), restoreDetail);
            Assert.IsFalse(coordinator.IsNativeEcTableApplied);
            for (int i = 0; i < baseline.Length; i++)
                Assert.AreEqual(baseline[i], ops.XramBytes[(ushort)(NativeEcFanTableController.TableBaseAddress + i)]);
        }
        finally
        {
            NativeEcFanTableController.ClearTrackedOwnershipForTests();
        }
    }

    private static void SeedNativeState(MockMacanOps ops, byte selector054E, byte fanm, byte slot016F, byte[] table132)
    {
        ops.XramBytes[NativeEcFanTableController.VariantSelectorAddress] = selector054E;
        ops.XramBytes[NativeEcFanTableController.FanmAddress] = fanm;
        ops.XramBytes[NativeEcFanTableController.FanStageAddress] = 1;
        ops.XramBytes[NativeEcFanTableController.LoadedSlotAddress] = slot016F;
        for (int i = 0; i < table132.Length; i++)
            ops.XramBytes[(ushort)(NativeEcFanTableController.TableBaseAddress + i)] = table132[i];
    }

    private static PreySenseDriverBackend CreateInitializedBackend(MockMacanOps ops)
    {
        var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out string? err, attemptStartService: false), err);
        return backend;
    }

    private sealed class MockBoostWmi(FanReferenceIdentity identity, Action onEnterCustom) : IDirectEcFanBoostWmiAdapter
    {
        private int _lastMode = -1;
        private int _lastCpu = -1;
        private int _lastGpu = -1;
        public int EnsureCustomCalls { get; private set; }
        public int WmiCustomFallbackCalls { get; private set; }
        public int InvalidateCalls { get; private set; }

        public bool EnsureCustomFanBehavior()
        {
            if (_lastMode == 2) return true;
            EnsureCustomCalls++;
            _lastMode = 2;
            _lastCpu = -1;
            _lastGpu = -1;
            onEnterCustom();
            return true;
        }

        public bool TryGetLastCustomSpeeds(out int cpuSpeed, out int gpuSpeed)
        {
            cpuSpeed = _lastCpu;
            gpuSpeed = _lastGpu;
            return _lastMode == 2;
        }

        public void NoteDirectFanSpeeds(int cpuSpeed, int gpuSpeed)
        {
            _lastMode = 2;
            _lastCpu = cpuSpeed;
            _lastGpu = gpuSpeed;
        }

        public void InvalidateFanTargets()
        {
            InvalidateCalls++;
            _lastMode = -1;
            _lastCpu = -1;
            _lastGpu = -1;
        }

        public bool SetFanControlCustom(byte cpuSpeed, byte gpuSpeed)
        {
            WmiCustomFallbackCalls++;
            _lastMode = 2;
            _lastCpu = cpuSpeed;
            _lastGpu = gpuSpeed;
            return true;
        }

        public FanReferenceIdentity GetSystemIdentity() => identity;
    }

    private sealed class MockMacanOps : IPreySenseDriverDeviceOperations
    {
        public bool IsOpen { get; private set; } = true;
        public Dictionary<ulong, byte> PhysicalBytes { get; } = new();
        public Dictionary<ulong, byte> OverridePhysicalRead { get; } = new();
        public Dictionary<ushort, byte> XramBytes { get; } = new();
        public List<(ulong Addr, byte Value)> PhysicalWrites { get; } = new();
        public int XramWriteCount { get; private set; }
        public Action<ushort, byte>? OnXramWrite { get; set; }

        private byte _sioIndex, _ec2iReg, _xramHi, _xramLo;

        public void SeedPredatorSignature(ulong erm4Base = AcerErm4Table.Phn16s71Base)
        {
            ReadOnlySpan<byte> sig = "Predator"u8;
            for (int i = 0; i < sig.Length; i++)
                PhysicalBytes[erm4Base + (ulong)i] = sig[i];
        }

        public void OpenDevice(string devicePath) => IsOpen = true;
        public void CloseDevice() => IsOpen = false;
        public void Dispose() => IsOpen = false;
        public bool IsServiceRunning(string serviceName, out string? statusDetail) { statusDetail = "RUNNING"; return true; }
        public bool ServiceExists(string serviceName) => true;
        public bool TryCreateService(string serviceName, string displayName, string binaryPath, out string? errorDetail) { errorDetail = null; return true; }
        public bool TryStartService(string serviceName, out string? errorDetail) { errorDetail = null; return true; }
        public bool TryStopService(string serviceName, out string? errorDetail) { errorDetail = null; return true; }
        public bool TryDeleteService(string serviceName, out string? errorDetail) { errorDetail = null; return true; }
        public string? QueryServiceBinaryPath(string serviceName) => null;

        public bool DeviceIoControl(uint ioctlCode, ReadOnlySpan<byte> inBuffer, Span<byte> outBuffer, out uint bytesReturned)
        {
            bytesReturned = 0;
            if (!IsOpen) return false;
            switch (ioctlCode)
            {
                case PreySenseDriverBackend.IOCTL_PHYS_READ:
                    ulong rAddr = MemoryMarshal.Read<ulong>(inBuffer);
                    if (OverridePhysicalRead.TryGetValue(rAddr, out byte ov)) { outBuffer[0] = ov; bytesReturned = 1; return true; }
                    if (!PhysicalBytes.TryGetValue(rAddr, out byte pVal)) return false;
                    outBuffer[0] = pVal;
                    bytesReturned = 1;
                    return true;
                case PreySenseDriverBackend.IOCTL_PHYS_WRITE:
                    ulong wAddr = MemoryMarshal.Read<ulong>(inBuffer[..8]);
                    PhysicalBytes[wAddr] = inBuffer[8];
                    PhysicalWrites.Add((wAddr, inBuffer[8]));
                    return true;
                case PreySenseDriverBackend.IOCTL_PORT_WRITE:
                    ushort wPort = MemoryMarshal.Read<ushort>(inBuffer[..2]);
                    byte wVal = inBuffer[4];
                    if (wPort == 0x2E) _sioIndex = wVal;
                    else if (wPort == 0x2F)
                    {
                        if (_sioIndex == 0x2E) _ec2iReg = wVal;
                        else if (_sioIndex == 0x2F)
                        {
                            if (_ec2iReg == 0x11) _xramHi = wVal;
                            else if (_ec2iReg == 0x10) _xramLo = wVal;
                            else if (_ec2iReg == 0x12)
                            {
                                XramWriteCount++;
                                ushort addr = (ushort)((_xramHi << 8) | _xramLo);
                                XramBytes[addr] = wVal;
                                OnXramWrite?.Invoke(addr, wVal);
                            }
                        }
                    }
                    return true;
                case PreySenseDriverBackend.IOCTL_PORT_READ:
                    if (MemoryMarshal.Read<ushort>(inBuffer) != 0x2F) return false;
                    outBuffer[0] = _sioIndex switch
                    {
                        0x20 => 0x55,
                        0x21 => 0x70,
                        0x2F when _ec2iReg == 0x12 => XramBytes.GetValueOrDefault((ushort)((_xramHi << 8) | _xramLo)),
                        _ => 0xFF
                    };
                    bytesReturned = 1;
                    return true;
            }
            return false;
        }
    }
}
