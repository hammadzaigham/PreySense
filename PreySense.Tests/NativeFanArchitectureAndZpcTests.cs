using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class NativeFanArchitectureAndZpcTests
{
    [TestMethod]
    public void EmiraGraphDragUpdatesOnlySelectedFanAndKeepsTerminalProtected()
    {
        var factory = ZpcFanReference.GetFactoryTable(0, 0).ToFactoryFanTable("Turbo", 5, 0, 0);
        var stages = FanCurveProfile.CreateDefaultNativeStages(factory);
        int originalGpu = stages[1].GpuTargetRpm;
        int originalGpuThreshold = stages[0].GpuRiseC;
        int originalCeiling = stages[^1].CpuTargetRpm;

        PreySense.Frontend.Views.FanCurveWindow.EditZpcGraphPoint(stages, 1,
            stages[0].CpuRiseC, false, stages[1].CpuTargetRpm, 9000, factory);
        Assert.AreEqual(factory.MaxCpuRpm, stages[1].CpuTargetRpm);
        Assert.AreEqual(originalGpu, stages[1].GpuTargetRpm);
        Assert.AreEqual(originalGpuThreshold, stages[0].GpuRiseC);

        PreySense.Frontend.Views.FanCurveWindow.EditZpcGraphPoint(stages, 10,
            0, false, originalCeiling, -originalCeiling, factory);
        Assert.AreEqual(originalCeiling, stages[^1].CpuTargetRpm);
    }

    [TestMethod]
    public void NativeFanTableLayout_Neo16S_ExposesProductionWritableCoupledDescriptorAndPermissions()
    {
        var layout = NativeFanTableLayout.Neo16S;
        Assert.AreEqual("PHN16S-71-ZBJ-KQ", layout.LayoutId);
        Assert.AreEqual(12, layout.RecordCount);
        Assert.AreEqual(11, layout.RecordSize);
        Assert.AreEqual(132, layout.TableSizeBytes);
        Assert.AreEqual(132, layout.SnapshotLength);
        Assert.AreEqual(0, layout.SnapshotPaddingBytes);
        Assert.IsTrue(layout.BigEndianRpm);
        Assert.IsTrue(layout.CoupledCpuGpuStages);
        Assert.IsFalse(layout.IndependentCpuGpuStages);
        Assert.IsFalse(layout.IndependentStages);
        Assert.IsTrue(layout.HasFilterFlag);
        Assert.IsTrue(layout.HasStageFilter);
        Assert.IsTrue(layout.HasTerminalCustomCeiling);
        Assert.AreEqual(11, layout.WritableRecordCount);
        Assert.AreEqual(10, layout.EditableGraphBoundaries);
        Assert.IsTrue(layout.LeadInTargetEditable);
        Assert.AreEqual(NativeWriteCapability.ProductionVerifiedWritable, layout.WriteCapability);
        Assert.AreEqual(NativeRestorationCapability.VerifiedXramAndModeRestore, layout.RestorationCapability);
        Assert.IsTrue(layout.IsLiveWriteSupported);
        Assert.IsTrue(layout.IsOfflineCompilationSupported);
        Assert.IsTrue(layout.SupportedControlMethods.HasFlag(NativeFanControlMethods.NativeEcFanTable));
        Assert.IsTrue(layout.SupportedControlMethods.HasFlag(NativeFanControlMethods.DirectEcBoost));

        // Stage 0: lead-in RPM/rise/delay editable, fall constrained.
        var s0 = layout.GetStagePermissions(0);
        Assert.AreEqual(NativeStageRole.LeadIn, s0.Role);
        Assert.AreEqual(NativeFieldAccess.Editable, s0.CpuTargetRpm);
        Assert.AreEqual(NativeFieldAccess.Editable, s0.GpuTargetRpm);
        Assert.AreEqual(NativeFieldAccess.Editable, s0.CpuRise);
        Assert.AreEqual(NativeFieldAccess.Editable, s0.GpuRise);
        Assert.AreEqual(NativeFieldAccess.Editable, s0.TransitionCounter);
        Assert.AreEqual(NativeFieldAccess.Constrained, s0.CpuFall);
        Assert.AreEqual(NativeFieldAccess.Constrained, s0.GpuFall);
        Assert.IsFalse(s0.IsTerminalCustomCeiling);

        // Stages 1..10: normal editable cooling stages.
        for (int i = 1; i <= 10; i++)
        {
            var normal = layout.GetStagePermissions(i);
            Assert.AreEqual(NativeStageRole.Normal, normal.Role);
            Assert.AreEqual(NativeFieldAccess.Editable, normal.CpuRise);
            Assert.AreEqual(NativeFieldAccess.Editable, normal.CpuFall);
            Assert.AreEqual(NativeFieldAccess.Editable, normal.GpuRise);
            Assert.AreEqual(NativeFieldAccess.Editable, normal.GpuFall);
            Assert.AreEqual(NativeFieldAccess.Editable, normal.CpuTargetRpm);
            Assert.AreEqual(NativeFieldAccess.Editable, normal.GpuTargetRpm);
            Assert.AreEqual(NativeFieldAccess.Editable, normal.TransitionCounter);
            Assert.AreEqual(NativeFieldAccess.Constrained, normal.FilterFlag);
            Assert.IsFalse(normal.IsTerminalCustomCeiling);
        }

        // Stage 11: live-validated adjustable Custom boost ceiling RPM; structural thresholds & filter remain protected.
        var s11 = layout.GetStagePermissions(11);
        Assert.AreEqual(NativeStageRole.Terminal, s11.Role);
        Assert.AreEqual(NativeFieldAccess.Editable, s11.CpuTargetRpm);
        Assert.AreEqual(NativeFieldAccess.Editable, s11.GpuTargetRpm);
        Assert.AreEqual(NativeFieldAccess.Protected, s11.CpuRise);
        Assert.AreEqual(NativeFieldAccess.Protected, s11.FilterFlag);
        Assert.IsTrue(s11.IsTerminalCustomCeiling);
        Assert.IsFalse(s11.IsReachableInNormalCooling);
    }

    [TestMethod]
    public void NativeFanTableLayout_Compass_ExposesIndependentProductionWriterAndNormalStage10()
    {
        var layout = NativeFanTableLayout.Compass;
        Assert.AreEqual("PHN16-71-ZGRJ", layout.LayoutId);
        Assert.AreEqual(11, layout.RecordCount);
        Assert.AreEqual(10, layout.RecordSize);
        Assert.AreEqual(110, layout.TableSizeBytes);
        Assert.AreEqual(132, layout.SnapshotLength);
        Assert.AreEqual(22, layout.SnapshotPaddingBytes);
        Assert.IsTrue(layout.BigEndianRpm);
        Assert.IsFalse(layout.CoupledCpuGpuStages);
        Assert.IsTrue(layout.IndependentCpuGpuStages);
        Assert.IsTrue(layout.IndependentStages);
        Assert.IsFalse(layout.HasFilterFlag);
        Assert.IsFalse(layout.HasTerminalCustomCeiling);
        Assert.AreEqual(11, layout.WritableRecordCount);
        Assert.AreEqual(10, layout.EditableGraphBoundaries);
        Assert.AreEqual(NativeWriteCapability.ProductionVerifiedWritable, layout.WriteCapability);
        Assert.AreEqual(NativeRestorationCapability.VerifiedXramAndModeRestore, layout.RestorationCapability);
        Assert.IsTrue(layout.IsLiveWriteSupported);
        Assert.IsTrue(layout.IsOfflineCompilationSupported);

        // 10-byte format has no filter byte across all roles.
        for (int i = 0; i < layout.RecordCount; i++)
        {
            var perm = layout.GetStagePermissions(i);
            Assert.AreEqual(NativeFieldAccess.Unavailable, perm.FilterFlag);
            Assert.AreEqual(NativeFieldAccess.Editable, perm.CpuTargetRpm);
            Assert.AreEqual(NativeFieldAccess.Editable, perm.GpuTargetRpm);
        }

        // Stage 10 is reachable in normal cooling (not a Custom boost ceiling).
        var s10 = layout.GetStagePermissions(10);
        Assert.AreEqual(NativeStageRole.Terminal, s10.Role);
        Assert.IsFalse(s10.IsTerminalCustomCeiling);
        Assert.IsTrue(s10.IsReachableInNormalCooling);
        StringAssert.Contains(s10.Notes, "77");
    }

    [TestMethod]
    public void NativeFanTableLayout_Emira_ExposesBoundedWritableDescriptorAndProtectedStage10()
    {
        var layout = NativeFanTableLayout.Emira;
        var factory = ZpcFanReference.GetFactoryTable(0, 0).ToFactoryFanTable("Turbo", 0x05, 0, 0);
        Assert.AreSame(layout, factory.Layout);
        Assert.AreEqual("PH16-73-ZPC", layout.LayoutId);
        Assert.AreEqual(11, layout.RecordCount);
        Assert.AreEqual(11, layout.RecordSize);
        Assert.AreEqual(121, layout.TableSizeBytes);
        Assert.AreEqual(132, layout.SnapshotLength);
        Assert.AreEqual(11, layout.SnapshotPaddingBytes);
        Assert.IsTrue(layout.BigEndianRpm);
        Assert.IsFalse(layout.CoupledCpuGpuStages);
        Assert.IsTrue(layout.IndependentCpuGpuStages);
        Assert.IsTrue(layout.IndependentStages);
        Assert.IsTrue(layout.HasFilterFlag);
        Assert.IsTrue(layout.HasTerminalCustomCeiling);
        Assert.AreEqual(10, layout.WritableRecordCount);
        Assert.AreEqual(NativeWriteCapability.FactoryQualifiedRpmTargets, layout.WriteCapability);
        Assert.AreEqual(NativeRestorationCapability.Unverified, layout.RestorationCapability);
        Assert.IsTrue(layout.IsLiveWriteSupported);
        Assert.IsTrue(layout.IsOfflineCompilationSupported);
        Assert.IsTrue(layout.SupportedControlMethods.HasFlag(NativeFanControlMethods.OfflineTableCompilation));
        Assert.IsTrue(layout.SupportedControlMethods.HasFlag(NativeFanControlMethods.NativeEcFanTable));

        var s0 = layout.GetStagePermissions(0);
        Assert.AreEqual(NativeStageRole.LeadIn, s0.Role);
        Assert.AreEqual(NativeFieldAccess.Editable, s0.CpuTargetRpm);
        Assert.AreEqual(NativeFieldAccess.Editable, s0.CpuFall);

        var s5 = layout.GetStagePermissions(5);
        Assert.AreEqual(NativeStageRole.Normal, s5.Role);
        Assert.AreEqual(NativeFieldAccess.Editable, s5.CpuRise);
        Assert.AreEqual(NativeFieldAccess.Editable, s5.CpuTargetRpm);
        Assert.AreEqual(NativeFieldAccess.Editable, s5.FilterFlag);

        var s10 = layout.GetStagePermissions(10);
        Assert.AreEqual(NativeStageRole.Terminal, s10.Role);
        Assert.AreEqual(NativeFieldAccess.Protected, s10.CpuTargetRpm);
        Assert.AreEqual(NativeFieldAccess.Protected, s10.GpuTargetRpm);
        Assert.IsTrue(s10.IsTerminalCustomCeiling);
        Assert.IsFalse(s10.IsReachableInNormalCooling);

        Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => layout.GetStageRole(-1));
        Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => layout.GetStageRole(11));
    }

    [TestMethod]
    public void NativeFanTableLayout_TryGetForIdentity_ResolvesKnownFamiliesAndRejectsUnknown()
    {
        Assert.AreEqual(NativeFanTableLayout.Neo16S,
            NativeFanTableLayout.TryGetForIdentity(new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08")));
        Assert.AreEqual(NativeFanTableLayout.Compass,
            NativeFanTableLayout.TryGetForIdentity(new FanReferenceIdentity("Predator PHN16-71", "V1.20", "1.05")));
        Assert.AreEqual(NativeFanTableLayout.Discovery,
            NativeFanTableLayout.TryGetForIdentity(new FanReferenceIdentity("Predator PH16-71", "V1.16", "1.06")
            { BoardProduct = "Discovery_RTX" }));
        Assert.AreEqual(NativeFanTableLayout.Emira,
            NativeFanTableLayout.TryGetForIdentity(new FanReferenceIdentity("Predator PH16-73", "V1.53", "1.05")));
        Assert.AreEqual(NativeFanTableLayout.Emira,
            NativeFanTableLayout.TryGetForIdentity(new FanReferenceIdentity("Predator PH16-73", "V1.54", "1.05")));
        Assert.IsNull(
            NativeFanTableLayout.TryGetForIdentity(new FanReferenceIdentity("Nitro AN515-57", "V1.19", "1.02")));
        Assert.IsTrue(NativeFanTableLayout.AllLayouts.Contains(NativeFanTableLayout.Discovery));
    }

    [TestMethod]
    public void FanReferenceResolver_Ph1673_ResolvesReadOnlyPreviewForVerifiedTurbo_AndLabelsUnverifiedModes()
    {
        var identity = new FanReferenceIdentity("Predator PH16-73", "V1.53", "1.05");
        var resolved = FanReferenceResolver.Resolve(identity);

        // Live writes and headroom control remain strictly gated.
        Assert.IsFalse(resolved.HasVerifiedReference);
        Assert.IsNull(resolved.TryGetTable(0x05));
        Assert.IsNull(resolved.FirmwareMaxCpuRpm);
        Assert.IsNull(resolved.FirmwareMaxGpuRpm);
        Assert.IsFalse(NativeEcFanTableController.IsSupportedHardware(backend: null, identity, out _));

        // Read-only preview is active with Emira layout.
        Assert.IsTrue(resolved.HasReadOnlyPreview);
        Assert.AreEqual(NativeFanTableLayout.Emira, resolved.Layout);
        Assert.AreEqual(0, resolved.VariantBit);
        Assert.AreEqual(FanVariantSource.AssumedDefaultVariant0, resolved.VariantSource);
        Assert.IsTrue(resolved.IsVariantAssumed);
        StringAssert.Contains(resolved.VariantDetail, "0x054E");

        // Turbo (0x05) is live-verified -> returns accurate rising curves and terminal ceilings.
        var turbo = resolved.TryGetReadOnlyPreview(0x05);
        Assert.IsNotNull(turbo);
        Assert.IsTrue(turbo.IsModeMappingVerified);
        Assert.AreEqual("Turbo", turbo.ModeName);
        Assert.AreEqual(0, turbo.CpuLeadInRpm);
        Assert.AreEqual(0, turbo.GpuLeadInRpm);
        Assert.AreEqual(6000, turbo.TerminalCpuRpm);
        Assert.AreEqual(6100, turbo.TerminalGpuRpm);
        CollectionAssert.AreEqual(new[] { 55, 60, 65, 70, 75, 80 }, turbo.CpuTemperatures);
        CollectionAssert.AreEqual(new[] { 2100, 2500, 3100, 3850, 4900, 5500 }, turbo.CpuTargets);
        Assert.IsNotNull(turbo.ZpcTable);

        // Unverified modes must NOT guess from ROM slot order; they return explicit unverified labels.
        foreach (byte mode in new byte[] { 0x00, 0x01, 0x04, 0x06 })
        {
            var unverified = resolved.TryGetReadOnlyPreview(mode);
            Assert.IsNotNull(unverified);
            Assert.IsFalse(unverified.IsModeMappingVerified, $"WMI mode 0x{mode:X2} must not be marked verified.");
            Assert.HasCount(0, unverified.CpuTemperatures);
            Assert.HasCount(0, unverified.CpuTargets);
            Assert.HasCount(0, unverified.GpuTemperatures);
            Assert.HasCount(0, unverified.GpuTargets);
            Assert.IsNull(unverified.ZpcTable);
            Assert.AreEqual(6000, unverified.TerminalCpuRpm);
            Assert.AreEqual(6100, unverified.TerminalGpuRpm);
            StringAssert.Contains(unverified.StatusLabel, "Unverified mode mapping");
        }
    }

    [TestMethod]
    public void FanReferenceResolver_Ph1673_RespectsDirectEcVariantSelectorBit()
    {
        var identity = new FanReferenceIdentity("Predator PH16-73", "V1.53", "1.05");
        var variant1 = FanReferenceResolver.Resolve(
            identity,
            directEcVariantBit: 1,
            directEcDetail: "EC2I XRAM[0x054E].0=1");

        Assert.IsFalse(variant1.HasVerifiedReference);
        Assert.IsTrue(variant1.HasReadOnlyPreview);
        Assert.AreEqual(1, variant1.VariantBit);
        Assert.AreEqual(FanVariantSource.DirectEcXramSelector, variant1.VariantSource);
        Assert.IsFalse(variant1.IsVariantAssumed);
        Assert.AreEqual("EC2I XRAM[0x054E].0=1", variant1.VariantDetail);

        var turbo = variant1.TryGetReadOnlyPreview(0x05);
        Assert.IsNotNull(turbo);
        Assert.IsTrue(turbo.IsModeMappingVerified);
        Assert.AreEqual(1, turbo.VariantBit);
        Assert.AreEqual(6000, turbo.TerminalCpuRpm);
        Assert.AreEqual(6100, turbo.TerminalGpuRpm);
    }

    [TestMethod]
    public void ZpcFactoryCapture_IdentifiesOnlyTheObservedModeFromExactSnapshots()
    {
        var identity = new FanReferenceIdentity("Predator PH16-73", "V1.53", "1.05");
        byte[] capture = ZpcFanTableCompiler.EncodeTable(ZpcFanReference.GetFactoryTable(1, 1), padToSnapshot132: true);
        byte[] second = capture.ToArray();

        Assert.IsTrue(ZpcFanReference.TryMatchFactoryCapture(0x06, 1, 1, capture, second, out var observed));
        Assert.IsNotNull(observed);
        Assert.AreEqual(1, observed.EcModeCode);
        Assert.AreEqual(1, observed.VariantBit);
        var resolved = FanReferenceResolver.Resolve(identity, observedFactoryTable: observed);
        Assert.IsFalse(resolved.HasVerifiedReference);
        Assert.IsTrue(resolved.TryGetReadOnlyPreview(0x06)?.IsModeMappingVerified);
        Assert.IsFalse(resolved.TryGetReadOnlyPreview(0x04)?.IsModeMappingVerified);
        Assert.IsFalse(ZpcFanReference.TryMatchFactoryCapture(0x05, 1, 1, capture, second, out _));
        Assert.IsFalse(ZpcFanReference.TryMatchFactoryCapture(0x06, 1, 0, capture, second, out _));

        second[^1] ^= 1;
        Assert.IsFalse(ZpcFanReference.TryMatchFactoryCapture(0x06, 1, 1, capture, second, out _));
        Assert.IsFalse(ZpcFanReference.TryMatchFactoryCapture(0x06, 1, 1, second, second, out _));
    }

    [TestMethod]
    public void ZpcFanReference_DecodesSeparateCpuAndGpuStageRegisters()
    {
        Assert.IsTrue(ZpcFanReference.TryDecodeFanStages(3, 7, out var stages));
        Assert.AreEqual(new ZpcFanReference.FanStages(3, 7), stages);
        Assert.IsTrue(ZpcFanReference.TryDecodeFanStages(0, 10, out _));
        Assert.IsFalse(ZpcFanReference.TryDecodeFanStages(11, 0, out _));
        Assert.IsFalse(ZpcFanReference.TryDecodeFanStages(0, 255, out _));
    }

    [TestMethod]
    public void ZpcFanTableCompiler_EncodesSeparateCpuAndGpuBoundariesAndTargets()
    {
        var baseline = ZpcFanReference.GetFactoryTable(0, 0);
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            HysteresisCelsius = 4,
            SoftwareCoolingPoints =
            [
                new SoftwareCoolingPoint { CpuTempC = 58, GpuTempC = 52, CoolingPercent = 35 },
                new SoftwareCoolingPoint { CpuTempC = 72, GpuTempC = 64, CoolingPercent = 60 }
            ]
        };

        Assert.IsTrue(ZpcFanTableCompiler.TryCompile(profile, baseline, out var bytes, out var reason), reason);
        var compiled = ZpcFanReference.DecodeTable(bytes);
        Assert.AreEqual(58, compiled.Stages[0].CpuRiseC);
        Assert.AreEqual(52, compiled.Stages[0].GpuRiseC);
        Assert.AreEqual(72, compiled.Stages[1].CpuRiseC);
        Assert.AreEqual(64, compiled.Stages[1].GpuRiseC);
        Assert.AreEqual(54, compiled.Stages[1].CpuFallC);
        Assert.AreEqual(48, compiled.Stages[1].GpuFallC);
        Assert.AreEqual(3600, compiled.Stages[2].CpuTargetRpm);
        Assert.AreEqual(3660, compiled.Stages[2].GpuTargetRpm);
        Assert.AreEqual(baseline.Stages[10], compiled.Stages[10]);
    }

    [TestMethod]
    public void ZpcExperimentalCandidate_ChangesOnlyRpmWordsAndPreservesTrailingBytes()
    {
        byte[] baseline = ZpcFanTableCompiler.EncodeTable(ZpcFanReference.GetFactoryTable(0, 1), padToSnapshot132: true);
        baseline[^1] = 0xA5;
        var snapshot = new ZpcFanProbeTransaction.Snapshot(0x05, 0, 1, 2, baseline);

        Assert.IsTrue(ZpcFanTableCompiler.TryCompileExperimentalRpmCandidate(
            snapshot, new Dictionary<int, (int, int)> { [2] = (3200, 3000) }, out var candidate, out var detail), detail);

        const int rpmOffset = 2 * ZpcFanReference.RecordSize + 6;
        CollectionAssert.AreEqual(baseline[..rpmOffset], candidate[..rpmOffset]);
        CollectionAssert.AreEqual(new byte[] { 0x0C, 0x80, 0x0B, 0xB8 }, candidate[rpmOffset..(rpmOffset + 4)]);
        CollectionAssert.AreEqual(baseline[(rpmOffset + 4)..], candidate[(rpmOffset + 4)..]);
        CollectionAssert.AreEqual(new byte[] { 0x09, 0xC4, 0x09, 0xC4 }, baseline[rpmOffset..(rpmOffset + 4)]);
    }

    [TestMethod]
    [DataRow(0, 0, 0)]
    [DataRow(2, 2099, 2800)]
    [DataRow(2, 3501, 2800)]
    [DataRow(2, 2800, 3501)]
    [DataRow(10, 6000, 6100)]
    public void ZpcExperimentalCandidate_RejectsProtectedOrOutOfRangeTargets(int stage, int cpuRpm, int gpuRpm)
    {
        byte[] baseline = ZpcFanTableCompiler.EncodeTable(ZpcFanReference.GetFactoryTable(0, 0), padToSnapshot132: true);
        var snapshot = new ZpcFanProbeTransaction.Snapshot(0x05, 0, 0, 2, baseline);

        Assert.IsFalse(ZpcFanTableCompiler.TryCompileExperimentalRpmCandidate(
            snapshot, new Dictionary<int, (int, int)> { [stage] = (cpuRpm, gpuRpm) }, out var candidate, out var detail));
        Assert.HasCount(0, candidate);
        Assert.IsNotNull(detail);
    }

    [TestMethod]
    public void ZpcExperimentalWmi_UsesIndependentStageTargetsAndRejectsUnachievableRpm()
    {
        byte[] baseline = ZpcFanTableCompiler.EncodeTable(ZpcFanReference.GetFactoryTable(0, 0), padToSnapshot132: true);
        var snapshot = new ZpcFanProbeTransaction.Snapshot(0x05, 0, 0, 2, baseline);

        Assert.IsTrue(ZpcFanTableCompiler.TryPlanExperimentalWmiTargets(
            snapshot, gpuStage: 1, requestedCpuRpm: 3200, requestedGpuRpm: 3100, out var target, out var detail), detail);
        Assert.AreEqual(new ZpcFanTableCompiler.ExperimentalWmiTarget(20, 25, 3200, 3100), target);

        Assert.IsFalse(ZpcFanTableCompiler.TryPlanExperimentalWmiTargets(snapshot, 1, 2400, 3100, out _, out detail));
        StringAssert.Contains(detail, "2500");
        Assert.IsFalse(ZpcFanTableCompiler.TryPlanExperimentalWmiTargets(snapshot, 1, 3200, 6101, out _, out _));
        Assert.IsFalse(ZpcFanTableCompiler.TryPlanExperimentalWmiTargets(snapshot, 0, 3200, 3100, out _, out _));
    }

    [TestMethod]
    public void ZpcExperimentalCandidates_RequireVerifiedModeAndExactFactorySnapshot()
    {
        byte[] baseline = ZpcFanTableCompiler.EncodeTable(ZpcFanReference.GetFactoryTable(0, 0), padToSnapshot132: true);
        var snapshot = new ZpcFanProbeTransaction.Snapshot(0x07, 0, 0, 2, baseline);
        var stageTargets = new Dictionary<int, (int, int)> { [2] = (2800, 3000) };

        Assert.IsFalse(ZpcFanTableCompiler.TryCompileExperimentalRpmCandidate(snapshot, stageTargets, out _, out _));
        Assert.IsFalse(ZpcFanTableCompiler.TryPlanExperimentalWmiTargets(snapshot, 1, 3200, 3100, out _, out _));

        baseline[10] = 0;
        snapshot = snapshot with { WmiMode = 0x05 };
        Assert.IsFalse(ZpcFanTableCompiler.TryCompileExperimentalRpmCandidate(snapshot, stageTargets, out _, out _));
        Assert.IsFalse(ZpcFanTableCompiler.TryPlanExperimentalWmiTargets(snapshot, 1, 3200, 3100, out _, out _));
    }

    [TestMethod]
    public void ZpcFanTableCompiler_CompilesSteppedProfile_PreservesStage10_AndRoundTrips121And132Bytes()
    {
        var baseline = ZpcFanReference.GetFactoryTable(fanm: 0, variantBit: 0);
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            HysteresisCelsius = 4,
            DecreaseDelaySeconds = 3,
            SoftwareCoolingPoints =
            [
                new SoftwareCoolingPoint { CpuTempC = 50, GpuTempC = 50, CoolingPercent = 25 },
                new SoftwareCoolingPoint { CpuTempC = 65, GpuTempC = 65, CoolingPercent = 50 },
                new SoftwareCoolingPoint { CpuTempC = 80, GpuTempC = 80, CoolingPercent = 85 }
            ]
        };

        Assert.IsTrue(ZpcFanTableCompiler.CanRepresentOffline(profile, baseline));
        Assert.IsTrue(ZpcFanTableCompiler.TryCompile(profile, baseline, out byte[] packed121, out string? error121, padToSnapshot132: false), error121);
        Assert.HasCount(121, packed121);

        Assert.IsTrue(ZpcFanTableCompiler.TryCompile(profile, baseline, out byte[] padded132, out string? error132, padToSnapshot132: true), error132);
        Assert.HasCount(132, padded132);
        CollectionAssert.AreEqual(packed121, padded132[..121]);
        CollectionAssert.AreEqual(new byte[11], padded132[121..]);

        // Stage 10 terminal ceiling must remain verbatim from baseline.
        byte[] baselineBytes = ZpcFanTableCompiler.EncodeTable(baseline);
        CollectionAssert.AreEqual(baselineBytes[110..121], packed121[110..121]);

        // Round-trip decode verifies targets, thresholds, hysteresis, transition counters, and ceiling.
        var decoded = ZpcFanReference.DecodeTable(padded132);
        Assert.AreEqual(6000, decoded.CpuCustomCeilingRpm);
        Assert.AreEqual(6100, decoded.GpuCustomCeilingRpm);
        Assert.AreEqual(0, decoded.Stages[0].CpuTargetRpm);
        Assert.AreEqual(0, decoded.Stages[0].GpuTargetRpm);
        Assert.AreEqual(50, decoded.Stages[0].CpuRiseC);
        Assert.AreEqual(1500, decoded.Stages[1].CpuTargetRpm);  // 25% of 6000
        Assert.AreEqual(46, decoded.Stages[1].CpuFallC);        // 50 - 4°C hysteresis
        Assert.AreEqual(3, decoded.Stages[1].TransitionCounterRaw);
        Assert.AreEqual(3000, decoded.Stages[2].CpuTargetRpm);  // 50% of 6000
        Assert.AreEqual(61, decoded.Stages[2].CpuFallC);        // 65 - 4°C hysteresis
        Assert.AreEqual(5100, decoded.Stages[3].CpuTargetRpm);  // 85% of 6000
        Assert.AreEqual(127, decoded.Stages[3].CpuRiseC);       // terminal active stage
        Assert.AreEqual(baseline.Stages[10], decoded.Stages[10]);
    }

    [TestMethod]
    public void ZpcFanTableCompiler_RoundTripsAllTenFactoryRomTablesByteForByte()
    {
        for (byte fanm = 0; fanm <= 4; fanm++)
        {
            for (int variant = 0; variant <= 1; variant++)
            {
                var baseline = ZpcFanReference.GetFactoryTable(fanm, variant);
                var editableStages = baseline.Stages
                    .Take(ZpcFanTableCompiler.WritableStageCount)
                    .Select(s => new NativeEcStageConfig
                    {
                        CpuRiseC = s.CpuRiseC,
                        CpuFallC = s.CpuFallC,
                        GpuRiseC = s.GpuRiseC,
                        GpuFallC = s.GpuFallC,
                        CpuTargetRpm = s.CpuTargetRpm,
                        GpuTargetRpm = s.GpuTargetRpm,
                        TransitionCounter = s.TransitionCounterRaw,
                        FilterEnabled = s.FilterFlagRaw == 1
                    })
                    .ToList();

                Assert.IsTrue(
                    ZpcFanTableCompiler.TryCompileStages(editableStages, baseline, out byte[] encoded, out string? error),
                    $"FANM {fanm} variant {variant} failed: {error}");
                CollectionAssert.AreEqual(
                    ZpcFanTableCompiler.EncodeTable(baseline),
                    encoded,
                    $"FANM {fanm} variant {variant} did not round-trip byte-for-byte.");
            }
        }
    }

    [TestMethod]
    public void ZpcFanTableCompiler_RejectsInvalidProfilesAndDetectsStage10Tampering()
    {
        var baseline = ZpcFanReference.GetFactoryTable(fanm: 0, variantBit: 0);

        // Linear profile rejected.
        var linear = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            SoftwareCoolingPoints = [new SoftwareCoolingPoint { CpuTempC = 55, GpuTempC = 55, CoolingPercent = 30 }]
        };
        Assert.IsFalse(ZpcFanTableCompiler.TryCompile(linear, baseline, out _, out _));

        // Descending targets retain their exact RPM values in both fans.
        var descendingTargets = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            SoftwareCoolingPoints =
            [
                new SoftwareCoolingPoint { CpuTempC = 55, GpuTempC = 55, CoolingPercent = 60 },
                new SoftwareCoolingPoint { CpuTempC = 70, GpuTempC = 70, CoolingPercent = 30 }
            ]
        };
        Assert.IsTrue(ZpcFanTableCompiler.TryCompile(descendingTargets, baseline, out var descending, out var error), error);
        var table = ZpcFanReference.DecodeTable(descending);
        Assert.AreEqual(3600, table.Stages[1].CpuTargetRpm);
        Assert.AreEqual(3660, table.Stages[1].GpuTargetRpm);
        Assert.AreEqual(1800, table.Stages[2].CpuTargetRpm);
        Assert.AreEqual(1830, table.Stages[2].GpuTargetRpm);
        Assert.AreEqual(1800, table.Stages[3].CpuTargetRpm);
        Assert.AreEqual(baseline.Stages[10], table.Stages[10]);

        // More than 9 editable boundaries rejected (11 stages = 1 lead-in + 9 boundaries + 1 protected ceiling).
        var tooMany = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            SoftwareCoolingPoints = Enumerable.Range(0, 10)
                .Select(i => new SoftwareCoolingPoint { CpuTempC = 45 + i * 5, GpuTempC = 45 + i * 5, CoolingPercent = i * 10 })
                .ToList()
        };
        Assert.IsFalse(ZpcFanTableCompiler.TryCompile(tooMany, baseline, out _, out _));

        // Stage 10 tampering rejected by validator.
        byte[] tampered = ZpcFanTableCompiler.EncodeTable(baseline);
        tampered[10 * 11 + 7] ^= 0x01;
        Assert.IsFalse(ZpcFanTableCompiler.TryValidateCompiledTable(tampered, baseline, out string? tamperError));
        StringAssert.Contains(tamperError, "Stage 10");

        // Invalid transition counter (0) rejected.
        var badStages = baseline.Stages
            .Take(ZpcFanTableCompiler.WritableStageCount)
            .Select(s => new NativeEcStageConfig
            {
                CpuRiseC = s.CpuRiseC,
                CpuFallC = s.CpuFallC,
                GpuRiseC = s.GpuRiseC,
                GpuFallC = s.GpuFallC,
                CpuTargetRpm = s.CpuTargetRpm,
                GpuTargetRpm = s.GpuTargetRpm,
                TransitionCounter = s.TransitionCounterRaw,
                FilterEnabled = s.FilterFlagRaw == 1
            })
            .ToList();
        badStages[1].TransitionCounter = 0;
        Assert.IsFalse(ZpcFanTableCompiler.TryCompileStages(badStages, baseline, out _, out string? counterError));
        StringAssert.Contains(counterError, "transition counter");
    }
}
