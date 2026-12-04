using System.Linq;
using PreySense.Core.Configuration;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class Phn1671IntegrationTests
{
    private static readonly FanReferenceIdentity Phn1671V120 = new("Predator PHN16-71", "V1.20", "1.05");
    private static readonly FanReferenceIdentity Phn1671V118 = new("Predator PHN16-71", "V1.18", "1.05");
    private static readonly FanReferenceIdentity Phn16s71 = new("Predator PHN16S-71", "V1.28", "1.08");

    [TestMethod]
    [DataRow((byte)0x00)]
    [DataRow((byte)0x01)]
    [DataRow((byte)0x04)]
    [DataRow((byte)0x05)]
    [DataRow((byte)0x06)]
    public void Phn1671FactoryTablesRoundTripAcrossAllFiveModes(byte wmiMode)
    {
        var resolution = FanReferenceResolver.Resolve(Phn1671V120);
        Assert.IsTrue(resolution.HasVerifiedReference);
        Assert.IsTrue(resolution.IsCompass);

        var table = resolution.TryGetTable(wmiMode);
        Assert.IsNotNull(table);
        Assert.AreEqual(NativeFanTableLayout.Compass, table.Layout);
        Assert.HasCount(11, table.Stages);
        Assert.AreEqual(10, table.EditablePointCapacity);
        Assert.IsFalse(table.Layout.HasTerminalCustomCeiling);
        Assert.IsFalse(table.Layout.HasStageFilter);
        Assert.IsTrue(table.Layout.IndependentStages);

        var nativeStages = FanCurveProfile.CreateDefaultNativeStages(table);
        Assert.HasCount(11, nativeStages);

        Assert.IsTrue(CompassFanTableCompiler.TryCompileFromNativeStages(nativeStages, out byte[] compiled, out string? error), error);
        Assert.HasCount(CompassFanReference.TableSizeBytes, compiled);

        var expectedBytes = CompassFanTableCompiler.Compile(
            CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(wmiMode)]);
        CollectionAssert.AreEqual(expectedBytes, compiled);
    }

    [TestMethod]
    public void Phn1671LayoutAllowsLeadInAndStage10NormalCoolingFieldEditingWithoutStage11()
    {
        var table = FanReferenceResolver.Resolve(Phn1671V120).GetTable(0x04);
        var stages = FanCurveProfile.CreateDefaultNativeStages(table);
        Assert.HasCount(11, stages);

        // Edit Stage 0 lead-in RPM and Stage 10 normal cooling fields (retreat threshold + RPM).
        stages[0].CpuTargetRpm = 1900;
        stages[0].GpuTargetRpm = 1850;
        stages[10].CpuFallC = 72;
        stages[10].GpuFallC = 75;
        stages[10].CpuTargetRpm = 5200;
        stages[10].GpuTargetRpm = 5050;
        stages[10].TransitionCounter = 5;

        Assert.IsTrue(CompassFanTableCompiler.TryCompileFromNativeStages(stages, out byte[] compiled, out string? error), error);
        var decoded = CompassFanReference.DecodeTable(compiled);
        Assert.AreEqual(1900, decoded[0].CpuTargetRpm);
        Assert.AreEqual(1850, decoded[0].GpuTargetRpm);
        Assert.AreEqual(72, decoded[10].CpuFall);
        Assert.AreEqual(75, decoded[10].GpuFall);
        Assert.AreEqual(5200, decoded[10].CpuTargetRpm);
        Assert.AreEqual(5050, decoded[10].GpuTargetRpm);
        Assert.AreEqual(5, decoded[10].TransitionCounter);
    }

    [TestMethod]
    public void Phn1671CompilerRejectsInvalidStageCountsThresholdsCountersAndRpmBounds()
    {
        var table = FanReferenceResolver.Resolve(Phn1671V120).GetTable(0x01);
        var valid = FanCurveProfile.CreateDefaultNativeStages(table);

        Assert.IsFalse(CompassFanTableCompiler.TryCompileFromNativeStages(valid.Take(10).ToList(), out _, out _));
        Assert.IsFalse(CompassFanTableCompiler.TryCompileFromNativeStages(valid.Append(valid[^1].Copy()).ToList(), out _, out _));

        var badCpuRpm = valid.Select(s => s.Copy()).ToList();
        badCpuRpm[5].CpuTargetRpm = CompassFanReference.MaxDefensibleCpuRpm + 1;
        Assert.IsFalse(CompassFanTableCompiler.TryCompileFromNativeStages(badCpuRpm, out _, out _));

        var badGpuRpm = valid.Select(s => s.Copy()).ToList();
        badGpuRpm[5].GpuTargetRpm = CompassFanReference.MaxDefensibleGpuRpm + 1;
        Assert.IsFalse(CompassFanTableCompiler.TryCompileFromNativeStages(badGpuRpm, out _, out _));

        var badThreshold = valid.Select(s => s.Copy()).ToList();
        badThreshold[3].CpuRiseC = 50;
        badThreshold[3].CpuFallC = 55;
        Assert.IsFalse(CompassFanTableCompiler.TryCompileFromNativeStages(badThreshold, out _, out _));

        var badCounter = valid.Select(s => s.Copy()).ToList();
        badCounter[3].TransitionCounter = 0;
        Assert.IsFalse(CompassFanTableCompiler.TryCompileFromNativeStages(badCounter, out _, out _));
    }

    [TestMethod]
    [DataRow(0, false, 1749)]
    [DataRow(1, false, 0)]
    [DataRow(1, false, 1749)]
    [DataRow(0, true, 0)]
    [DataRow(1, true, 1749)]
    public void Phn1671AcceptsQualifiedZeroAndBelowFactoryRpmTargets(int stage, bool gpu, int rpm)
    {
        var table = FanReferenceResolver.Resolve(Phn1671V120).GetTable(0x01);
        var stages = FanCurveProfile.CreateDefaultNativeStages(table);
        Assert.AreEqual(0, stages[0].CpuTargetRpm);
        Assert.IsTrue(CompassFanTableCompiler.TryCompileFromNativeStages(stages, out _, out string? factoryError), factoryError);

        if (gpu)
            stages[stage].GpuTargetRpm = rpm;
        else
            stages[stage].CpuTargetRpm = rpm;
        Assert.IsTrue(CompassFanTableCompiler.TryCompileFromNativeStages(stages, out _, out string? detail), detail);
    }

    [TestMethod]
    public void Phn1671RejectsRpmTargetsAboveDefensibleCeilings()
    {
        var table = FanReferenceResolver.Resolve(Phn1671V120).GetTable(0x01);
        var stages = FanCurveProfile.CreateDefaultNativeStages(table);
        stages[1].CpuTargetRpm = CompassFanReference.MaxDefensibleCpuRpm + 1;
        Assert.IsFalse(CompassFanTableCompiler.TryCompileFromNativeStages(stages, out _, out _));
        stages[1].CpuTargetRpm = 2000;
        stages[1].GpuTargetRpm = CompassFanReference.MaxDefensibleGpuRpm + 1;
        Assert.IsFalse(CompassFanTableCompiler.TryCompileFromNativeStages(stages, out _, out _));
    }

    [TestMethod]
    public void Phn1671SafeWriteOrderAvoidsTransientOvershootAndSupportsPartialFailureRollback()
    {
        byte[] baseline = new byte[CompassFanReference.SnapshotSizeBytes];
        byte[] factory = CompassFanTableCompiler.Compile(CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(0x04)]);
        factory.CopyTo(baseline, 0);
        for (int i = CompassFanReference.TableSizeBytes; i < baseline.Length; i++)
            baseline[i] = (byte)(0xA0 + (i - CompassFanReference.TableSizeBytes));

        var stages = CompassFanReference.DecodeTable(factory).ToArray();
        // Stage 5 CPU RPM increases 2450 (0x0992) -> 2700 (0x0A8C): high byte first.
        // Stage 6 GPU RPM decreases 2700 (0x0A8C) -> 2450 (0x0992): low byte first.
        stages[5] = stages[5] with { CpuTargetRpm = 2700 };
        stages[6] = stages[6] with { GpuTargetRpm = 2450 };
        byte[] candidate = CompassFanTableCompiler.Compile(stages);

        var writes = CompassFanTableCompiler.BuildSafeWriteOrder(factory, candidate);
        int cpuHi = writes.ToList().FindIndex(w => w.Address == CompassFanReference.TableBaseAddress + 56);
        int cpuLo = writes.ToList().FindIndex(w => w.Address == CompassFanReference.TableBaseAddress + 57);
        int gpuHi = writes.ToList().FindIndex(w => w.Address == CompassFanReference.TableBaseAddress + 68);
        int gpuLo = writes.ToList().FindIndex(w => w.Address == CompassFanReference.TableBaseAddress + 69);
        Assert.IsLessThan(cpuLo, cpuHi, "Increasing 16-bit BE RPM must write high byte before low byte.");
        Assert.IsLessThan(gpuHi, gpuLo, "Decreasing 16-bit BE RPM must write low byte before high byte.");

        // Partial-write failure rolls back to exact 132-byte baseline (including trailing 22 bytes).
        byte[] liveEc = baseline.ToArray();
        int writeCount = 0;
        var result = CompassFanController.ApplyTransaction(
            0x04,
            candidate,
            () => new CompassFanSnapshot(0x04, (byte)CompassFanReference.FactorySlotForMode(0x04), 5, liveEc.ToArray()),
            (addr, value) =>
            {
                writeCount++;
                if (writeCount == 2)
                    return false; // Simulate partial-write failure on 2nd byte
                liveEc[addr - CompassFanReference.TableBaseAddress] = value;
                return true;
            });

        Assert.IsFalse(result.Success);
        Assert.IsTrue(result.Restored);
        CollectionAssert.AreEqual(baseline, liveEc);
    }

    [TestMethod]
    public void Phn1671CapabilityGatingPreservesBroadRpmBoundsWithoutModeClamping()
    {
        foreach (var identity in new[] { Phn1671V120, Phn1671V118 })
        {
            var caps = FanHardwareCapabilities.TryGetVerified(identity);
            Assert.IsNotNull(caps);
            Assert.IsTrue(caps.FirmwareTableSupported);
            Assert.IsTrue(caps.NativeTableSoftwareSupported);
            Assert.IsFalse(caps.HybridAbsoluteSoftwareSupported);
            Assert.IsTrue(caps.ZeroRpmSupported);
            Assert.IsTrue(caps.HasFactoryLeadInZero(gpu: false));
            Assert.IsFalse(caps.HasFactoryLeadInZero(gpu: true));
            Assert.IsTrue(caps.SupportsNativeZeroRpm(gpu: false));
            Assert.IsTrue(caps.SupportsNativeZeroRpm(gpu: true));
            Assert.IsTrue(caps.SupportsSoftwareZeroRpm(gpu: false));
            Assert.IsTrue(caps.SupportsSoftwareZeroRpm(gpu: true));
            Assert.AreEqual(0, caps.SelectableNativeMinRpm(gpu: false));
            Assert.AreEqual(0, caps.SelectableNativeMinRpm(gpu: true));
            Assert.IsNull(caps.MinContinuousCpuRpm);
            Assert.IsNull(caps.MinContinuousGpuRpm);
            Assert.AreEqual(0, caps.SelectableMinRpm(gpu: false));
            Assert.AreEqual(0, caps.SelectableMinRpm(gpu: true));
            Assert.AreEqual(6436, caps.SelectableMaxRpm(gpu: false));
            Assert.AreEqual(6100, caps.SelectableMaxRpm(gpu: true));

            // Balanced factory Stage 10 is 2502 RPM, but ForFactoryTable must NOT clamp ZGRJ below 6436/6100.
            var balancedTable = FanReferenceResolver.Resolve(identity).GetTable(0x01);
            var auth = FanControlAuthority.Resolve(identity, balancedTable);
            Assert.IsTrue(auth.HasCompleteControl);
            Assert.AreEqual(0, auth.SelectableMinCpuRpm);
            Assert.AreEqual(0, auth.SelectableMinGpuRpm);
            Assert.AreEqual(6436, auth.SelectableMaxCpuRpm);
            Assert.AreEqual(6100, auth.SelectableMaxGpuRpm);
        }
    }

    [TestMethod]
    public void Phn1671IndependentCpuGpuTransitionAndSoftwareCurveExecution()
    {
        var performance = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(0x04)];
        var evaluated = CompassFanTransition.Evaluate(
            performance,
            new CompassFanTransition.FanState(1, 10, 0),
            new CompassFanTransition.FanState(7, 0, 5),
            cpuTemperature: 55,
            gpuTemperature: 64);
        Assert.AreEqual(2, evaluated.CpuStage);
        Assert.AreEqual(6, evaluated.GpuStage);

        var transport = new StubZgrjTransport();
        var controller = new ZgrjSoftwareFanController(transport);
        var follower = new FanCurveFollower();
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 0,
            SoftwareCoolingPoints =
            [
                new SoftwareCoolingPoint { CpuTempC = 40, GpuTempC = 40, CoolingPercent = 25 },
                new SoftwareCoolingPoint { CpuTempC = 80, GpuTempC = 80, CoolingPercent = 100 }
            ]
        };

        var caps = FanHardwareCapabilities.Phn1671Ec105;
        var tick1 = controller.ApplyCurveTick(0x01, 60, 50, profile, follower, caps, 1000);
        Assert.IsTrue(tick1.Succeeded);
        Assert.IsTrue(tick1.WroteHardware);
        Assert.IsTrue(controller.IsTableOwned);

        // Identical temps/mode must skip EC write.
        var tick2 = controller.ApplyCurveTick(0x01, 60, 50, profile, follower, caps, 2000);
        Assert.IsTrue(tick2.Succeeded);
        Assert.IsFalse(tick2.WroteHardware);

        // Mode change clears stale ownership; releasing restores factory table.
        controller.OnModeChanged(0x04);
        Assert.IsFalse(controller.IsTableOwned);

        var tick3 = controller.ApplyCurveTick(0x04, 60, 50, profile, follower, caps, 3000);
        Assert.IsTrue(tick3.Succeeded);
        Assert.IsTrue(controller.TryReleaseToAutoOrMax(0x04, out _));
        Assert.IsFalse(controller.IsTableOwned);
        Assert.AreEqual(1, transport.RestoreCount);
    }

    [TestMethod]
    [DoNotParallelize]
    public void Phn1671ConfigPersistencePreservesModeSpecificElevenStageProfiles()
    {
        var service = ConfigurationService.Instance;
        var original = service.GetCurrent();
        try
        {
            var tablePerf = FanReferenceResolver.Resolve(Phn1671V120).GetTable(0x04);
            var perfProfile = FanCurveProfile.CreateDefault(0x04, tablePerf);
            perfProfile.ControlMode = FanControlMode.Custom;
            perfProfile.CustomMethod = CustomFanControlMethod.NativeEc;
            perfProfile.NativeStages![5].CpuTargetRpm = 3200;
            perfProfile.NativeStages![10].GpuTargetRpm = 5100;

            var tableBal = FanReferenceResolver.Resolve(Phn1671V120).GetTable(0x01);
            var balProfile = FanCurveProfile.CreateDefault(0x01, tableBal);
            balProfile.ControlMode = FanControlMode.Custom;
            balProfile.CustomMethod = CustomFanControlMethod.Software;
            balProfile.SoftwareCoolingPoints =
            [
                new SoftwareCoolingPoint { CpuTempC = 35, GpuTempC = 33, CpuTargetRpm = 1750, GpuTargetRpm = 1800 },
                new SoftwareCoolingPoint { CpuTempC = 45, GpuTempC = 48, CpuTargetRpm = 2400, GpuTargetRpm = 2100 },
                new SoftwareCoolingPoint { CpuTempC = 85, GpuTempC = 82, CpuTargetRpm = 4350, GpuTargetRpm = 3800 }
            ];

            FanCurveStorage.Save(0x04, perfProfile);
            FanCurveStorage.Save(0x01, balProfile);
            Assert.AreEqual(4, service.Reload().SchemaVersion);

            var loadedPerf = FanCurveStorage.Load(0x04, tablePerf);
            var loadedBal = FanCurveStorage.Load(0x01, tableBal);

            Assert.AreEqual(FanControlMode.Custom, loadedPerf.ControlMode);
            Assert.IsNotNull(loadedPerf.NativeStages);
            Assert.HasCount(11, loadedPerf.NativeStages);
            Assert.AreEqual(3200, loadedPerf.NativeStages[5].CpuTargetRpm);
            Assert.AreEqual(5100, loadedPerf.NativeStages[10].GpuTargetRpm);

            Assert.AreEqual(FanControlMode.Custom, loadedBal.ControlMode);
            Assert.AreEqual(CustomFanControlMethod.Software, loadedBal.CustomMethod);
            Assert.IsNotNull(loadedBal.SoftwareCoolingPoints);
            Assert.AreEqual(CustomFanControlMethod.Software, loadedPerf.CustomMethod);
            var expected = balProfile.SoftwareCoolingPoints!.Select(point =>
                (point.CpuTempC, point.GpuTempC, point.CpuTargetRpm, point.GpuTargetRpm)).ToArray();
            CollectionAssert.AreEqual(expected, loadedBal.SoftwareCoolingPoints.Select(point =>
                (point.CpuTempC, point.GpuTempC, point.CpuTargetRpm, point.GpuTargetRpm)).ToArray());
        }
        finally
        {
            service.Update(cfg => cfg.Fans = original.Fans.Clone());
        }
    }

    [TestMethod]
    public void Phn16s71CompatibilityAndUnqualifiedHardwareReadOnlyGatingRemainIntact()
    {
        // PHN16S-71 EC 1.08 intact
        var s71Res = FanReferenceResolver.Resolve(Phn16s71);
        Assert.IsTrue(s71Res.HasVerifiedReference);
        Assert.IsFalse(s71Res.IsCompass);
        var s71Table = s71Res.TryGetTable(0x01);
        Assert.IsNotNull(s71Table);
        Assert.AreEqual(NativeFanTableLayout.Neo16S, s71Table.Layout);
        Assert.HasCount(12, s71Table.Stages);
        Assert.HasCount(11, FanCurveProfile.CreateDefaultNativeStages(s71Table));
        var s71Caps = FanHardwareCapabilities.TryGetVerified(Phn16s71);
        Assert.IsNotNull(s71Caps);
        Assert.IsTrue(s71Caps.HybridAbsoluteSoftwareSupported);
        Assert.IsFalse(s71Caps.NativeTableSoftwareSupported);
        Assert.IsTrue(s71Caps.ZeroRpmSupported);

        // Unqualified hardware stays read-only / unsupported
        foreach (var unqualified in new[]
        {
            new FanReferenceIdentity("Predator PH315-55", "V1.10", "1.02"),
            new FanReferenceIdentity("Nitro AN515-58", "V2.10", "1.05"),
            new FanReferenceIdentity("Predator PHN16-71", "V1.20", "1.08"),
            new FanReferenceIdentity("Predator PHN16-71", "V1.20", null),
            new FanReferenceIdentity("Predator PHN16S-71", "V1.20", "1.05")
        })
        {
            Assert.IsFalse(FanReferenceResolver.Resolve(unqualified).HasVerifiedReference);
            Assert.IsNull(FanHardwareCapabilities.TryGetVerified(unqualified));
            Assert.AreEqual(FanControlAuthority.None, FanControlAuthority.Resolve(unqualified));
            Assert.IsFalse(CompassFanController.IsSupportedHardware(null, unqualified, out _));
            Assert.IsFalse(CompassFanController.TryApplyTable(null, unqualified, 0x01, new byte[110], out _));
        }
    }

    private sealed class StubZgrjTransport : IZgrjFanTableTransport
    {
        public int RestoreCount { get; private set; }
        public bool EnsureAutoFanMode() => true;
        public bool TryApplyStageTargets(byte wmiMode, IReadOnlyList<CompassFanStage> stages, out string detail)
        {
            detail = "OK";
            return true;
        }
        public bool TryRestoreFactoryTable(byte wmiMode, out string detail)
        {
            RestoreCount++;
            detail = "Restored";
            return true;
        }
    }

    [TestMethod]
    [TestCategory("UI")]
    public void Phn1671UiReusesExistingFanAndAdvancedStageEditorsWithElevenStages()
    {
        WpfTestApplication.Invoke(() =>
        {
            var app = System.Windows.Application.Current;
            if (app is not null && app.Resources.MergedDictionaries.Count == 0)
            {
                foreach (string name in new[] { "Colors", "Typography", "Spacing", "LucideIcons", "Controls" })
                {
                    app.Resources.MergedDictionaries.Add(new System.Windows.ResourceDictionary
                    {
                        Source = new Uri($"pack://application:,,,/PreySense;component/Styles/{name}.xaml", UriKind.Absolute)
                    });
                }
            }

            var table = FanReferenceResolver.Resolve(Phn1671V120).GetTable(0x04);
            var stages = FanCurveProfile.CreateDefaultNativeStages(table);
            Assert.HasCount(11, stages);

            var plot = PreySense.Frontend.Views.FanCurveWindow.NativePlot(stages, table);
            Assert.HasCount(table.EditablePointCapacity + 1, plot);
            // Stage 10 is editable (not -1) on Compass, unlike Neo16S Stage 11.
            Assert.IsTrue(plot.All(p => p.Stage == -1 || p.Stage <= 10));

            var authority = FanControlAuthority.Resolve(Phn1671V120, table);
            var editor = new PreySense.Frontend.Views.NativeEcStageEditorWindow(stages, table, null, authority: authority);
            try
            {
                editor.Show();
                var list = (System.Windows.Controls.ListBox)editor.FindName("NativeStageList");
                Assert.HasCount(11, list.Items);
                var cpuRpmRow = (PreySense.Frontend.Controls.SettingValueRow)editor.FindName("NativeCpuRpmRow");
                var gpuRpmRow = (PreySense.Frontend.Controls.SettingValueRow)editor.FindName("NativeGpuRpmRow");
                Assert.AreEqual(6436d, cpuRpmRow.Maximum);
                Assert.AreEqual(6100d, gpuRpmRow.Maximum);
            }
            finally
            {
                editor.Close();
            }
        });
    }

    [TestMethod]
    public void SoftwareDefaultAndResetProduceOnePointPerFactoryStageRespectingHardwareCapabilities()
    {
        // PHN16S-71 Balanced CPU: one point per factory stage, zero-RPM anchor preserved.
        var s71Table = FanReferenceResolver.Resolve(Phn16s71).GetTable(0x01);
        var s71Caps = FanHardwareCapabilities.TryGetVerified(Phn16s71);
        var s71Default = FanCurveProfile.CreateDefault(0x01, s71Table, s71Caps);
        Assert.IsNotEmpty(s71Default.CpuPoints);
        Assert.AreEqual(0, s71Default.CpuPoints[0].TargetRpm);
        // No paired (threshold - 1, threshold) step-corner duplicates.
        for (int i = 1; i < s71Default.CpuPoints.Count; i++)
            Assert.IsGreaterThan(s71Default.CpuPoints[i - 1].TempC + 1, s71Default.CpuPoints[i].TempC);

        // PHN16-71 (ZGRJ): one point per stage; zero RPM is selectable and factory lead-in may be 0.
        var zgrjCaps = FanHardwareCapabilities.TryGetVerified(Phn1671V120);
        foreach (byte mode in new byte[] { 0x00, 0x01, 0x04, 0x05, 0x06 })
        {
            var zgrjTable = FanReferenceResolver.Resolve(Phn1671V120).GetTable(mode);
            var zgrjDefault = FanCurveProfile.CreateDefault(mode, zgrjTable, zgrjCaps);
            Assert.IsNotEmpty(zgrjDefault.CpuPoints);
            Assert.IsNotEmpty(zgrjDefault.GpuPoints);
            Assert.IsTrue(zgrjDefault.CpuPoints.All(p => p.TargetRpm is >= 0 and <= 6436));
            Assert.IsTrue(zgrjDefault.GpuPoints.All(p => p.TargetRpm is >= 0 and <= 6100));
            for (int i = 1; i < zgrjDefault.CpuPoints.Count; i++)
                Assert.IsGreaterThan(zgrjDefault.CpuPoints[i - 1].TempC + 1, zgrjDefault.CpuPoints[i].TempC);

            var draft = zgrjDefault.CreateSoftwareCoolingDraft(zgrjTable, absoluteOfMaxRpm: true);
            Assert.IsNotEmpty(draft);
            Assert.IsTrue(draft[0].CpuTargetRpm is >= 0 and <= 6436);
            Assert.IsTrue(draft[0].GpuTargetRpm is >= 0 and <= 6100);
        }
    }
}
