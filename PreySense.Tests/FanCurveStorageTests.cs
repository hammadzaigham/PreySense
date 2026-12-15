using System.Text.Json;
using PreySense.Core.Configuration;
using PreySense.Frontend.Views;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class FanCurveStorageTests
{
    [TestMethod]
    [DoNotParallelize]
    public void UnifiedSoftwareCurveKeepsAllPointsAcrossReloadAndProfileSwitch()
    {
        var service = ConfigurationService.Instance;
        var original = service.GetCurrent().Fans.Clone();
        try
        {
            var profile = FanCurveProfile.CreateDefault(1);
            profile.ControlMode = FanControlMode.Custom;
            profile.SoftwareCoolingPoints = Enumerable.Range(0, 24).Select(index => new SoftwareCoolingPoint
            {
                CpuTempC = 52 + index * 2,
                GpuTempC = 47 + index * 2,
                CoolingPercent = index * 4
            }).ToList();
            FanCurveStorage.Save(1, profile);
            _ = FanCurveStorage.Load(4);
            service.Reload();
            var restored = FanCurveStorage.Load(1);
            Assert.IsNotNull(restored.SoftwareCoolingPoints);
            CollectionAssert.AreEqual(
                profile.SoftwareCoolingPoints.Select(point => (point.CpuTempC, point.GpuTempC, point.CoolingPercent)).ToArray(),
                restored.SoftwareCoolingPoints.Select(point => (point.CpuTempC, point.GpuTempC, point.CoolingPercent)).ToArray());
        }
        finally { service.Update(config => config.Fans = original); }
    }

    [TestMethod]
    [DoNotParallelize]
    public void SeparateSoftwareRpmTargetsRoundTripThroughStorage()
    {
        var service = ConfigurationService.Instance;
        var original = service.GetCurrent().Fans.Clone();
        var table = FactoryFanReference.GetTable(1);
        try
        {
            var profile = FanCurveProfile.CreateDefault(1, table);
            profile.SoftwareCoolingPoints =
            [
                new() { CpuTempC = 40, GpuTempC = 35, CpuTargetRpm = 0, GpuTargetRpm = 0 },
                new() { CpuTempC = 70, GpuTempC = 65, CpuTargetRpm = 3300, GpuTargetRpm = 4100 }
            ];

            FanCurveStorage.Save(1, profile);
            var restored = FanCurveStorage.Load(1, table);

            Assert.IsNotNull(restored.SoftwareCoolingPoints);
            Assert.HasCount(2, restored.SoftwareCoolingPoints);
            Assert.AreEqual(3300, restored.SoftwareCoolingPoints[1].CpuTargetRpm);
            Assert.AreEqual(4100, restored.SoftwareCoolingPoints[1].GpuTargetRpm);
        }
        finally
        {
            service.Update(config => config.Fans = original);
        }
    }

    [TestMethod]
    [DoNotParallelize]
    public void FactoryDefaultsRoundTripThroughStorageAndControllerForEveryModeAndVariant()
    {
        var service = ConfigurationService.Instance;
        var original = service.GetCurrent().Fans.Clone();
        try
        {
            foreach (var table in FactoryFanReference.AllTables)
            {
                service.Update(config => config.Fans = new FanConfig());
                var software = FanCurveStorage.Load(table.WmiMode, table);
                software.ControlMode = FanControlMode.Custom;
                FanCurveStorage.Save(table.WmiMode, software);
                var restored = FanCurveStorage.Load(table.WmiMode, table);
                CollectionAssert.AreEqual(
                    software.SoftwareCoolingPoints!.Select(p => (p.CpuTempC, p.GpuTempC, p.CpuTargetRpm, p.GpuTargetRpm)).ToArray(),
                    restored.SoftwareCoolingPoints!.Select(p => (p.CpuTempC, p.GpuTempC, p.CpuTargetRpm, p.GpuTargetRpm)).ToArray());
                foreach (var point in software.SoftwareCoolingPoints!)
                {
                    var follower = new FanCurveFollower();
                    var actual = follower.EvaluateProfile(point.CpuTempC, point.GpuTempC, restored, table, absoluteOfMaxRpm: true);
                    int cpuRpm = FanCurveFollower.EvaluateTargetRpmAtTemperature(restored, point.CpuTempC, false, table, true);
                    int gpuRpm = FanCurveFollower.EvaluateTargetRpmAtTemperature(restored, point.GpuTempC, true, table, true);
                    Assert.AreEqual(table.EstimateAbsoluteBoostPercent(cpuRpm, false), actual.CpuPercent);
                    Assert.AreEqual(table.EstimateAbsoluteBoostPercent(gpuRpm, true), actual.GpuPercent);
                }

                restored.CustomMethod = CustomFanControlMethod.NativeEc;
                FanCurveStorage.Save(table.WmiMode, restored);
                var firmware = FanCurveStorage.Load(table.WmiMode, table);
                Assert.AreEqual(CustomFanControlMethod.NativeEc, firmware.CustomMethod);
                Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(firmware.NativeStages, table, out var encoded));
                CollectionAssert.AreEqual(NativeEcFanTableController.EncodeFactoryTable(table), encoded);
            }
        }
        finally { service.Update(config => config.Fans = original); }
    }

    [TestMethod]
    [DoNotParallelize]
    public void LateFactoryReferenceLeavesSavedSoftwareAndFirmwareEditsInPlace()
    {
        var service = ConfigurationService.Instance;
        var original = service.GetCurrent().Fans.Clone();
        var table = FactoryFanReference.GetTable(1);
        try
        {
            var custom = FanCurveProfile.CreateDefault(1, table);
            custom.SoftwareCoolingPoints![1].CpuTargetRpm = 3800;
            custom.SoftwareCoolingPoints[1].GpuTargetRpm = 3700;
            custom.NativeStages![1].CpuTargetRpm = 4600;
            FanCurveStorage.Save(1, custom);

            foreach (var reference in new FactoryFanTable?[] { null, table })
            {
                var restored = FanCurveStorage.Load(1, reference);
                Assert.AreEqual(3800, restored.SoftwareCoolingPoints![1].CpuTargetRpm);
                Assert.AreEqual(3700, restored.SoftwareCoolingPoints[1].GpuTargetRpm);
                Assert.AreEqual(4600, restored.NativeStages![1].CpuTargetRpm);
            }
        }
        finally { service.Update(config => config.Fans = original); }
    }

    [TestMethod]
    [DoNotParallelize]
    [DataRow(false)]
    [DataRow(true)]
    public void DiscoveryFirmwareSaveMigratesLegacyStagesAndPreservesEdits(bool legacy)
    {
        var service = ConfigurationService.Instance;
        var original = service.GetCurrent().Fans.Clone();
        // Group 1 Balanced is the actual issue #106 Probe v1.3.3 factory capture.
        var factory = DiscoveryFanReference.GetFactoryTable(1, 1)!;
        var profile = FanCurveProfile.CreateDefault(1, factory);
        profile.ControlMode = FanControlMode.Custom;
        profile.CustomMethod = CustomFanControlMethod.NativeEc;
        var stages = profile.NativeStages!;
        stages[1].CpuTargetRpm = 3000;
        var expected = DiscoveryFanReference.GetRawSlot(5);
        System.Buffers.Binary.BinaryPrimitives.WriteUInt16BigEndian(expected.AsSpan(16, 2), 3000);
        if (legacy)
        {
            stages.RemoveAt(DiscoveryFanReference.StageCount - 1);
            Assert.IsFalse(DiscoveryFanReference.TryCompile(stages, out _, out _));
        }
        try
        {
            // Exercise the same production preflight encoder used by SaveAllAsync,
            // including drafts created before the hardware reference was available.
            Assert.IsTrue(MainViewModel.TryEncodeFirmwareProfile(profile, factory, out byte[] preflight, out string? error), error);
            CollectionAssert.AreEqual(expected, preflight);

            // Simulate the persisted profile written by the old release.
            service.Update(cfg =>
            {
                cfg.Fans = new FanConfig();
                cfg.Fans.CustomMethod = (int)CustomFanControlMethod.NativeEc;
                cfg.Fans.Balanced.ControlMode = (int)FanControlMode.Custom;
                cfg.Fans.Balanced.NativeStages = stages.Select(stage => stage.Copy()).ToArray();
            });
            service.Reload();
            var loaded = FanCurveStorage.Load(1, factory);
            Assert.HasCount(DiscoveryFanReference.StageCount, loaded.NativeStages!);
            Assert.IsTrue(MainViewModel.TryEncodeFirmwareProfile(loaded, factory, out byte[] loadedBytes, out error), error);
            CollectionAssert.AreEqual(expected, loadedBytes);

            // Save a stale draft directly as well, then reload and compile the exact
            // payload used by the running firmware fan controller.
            FanCurveStorage.Save(1, profile, factory);
            service.Reload();
            var restored = FanCurveStorage.Load(1, factory);
            Assert.HasCount(DiscoveryFanReference.StageCount, service.GetCurrent().Fans.Balanced.NativeStages!);
            Assert.IsTrue(MainViewModel.TryEncodeFirmwareProfile(restored, factory, out byte[] applied, out error), error);
            CollectionAssert.AreEqual(expected, applied);
            Assert.HasCount(DiscoveryFanReference.TableSizeBytes, applied);
        }
        finally { service.Update(config => config.Fans = original); }
    }

    [TestMethod]
    [DoNotParallelize]
    public void DiscoveryFirmwareSaveMigratesAllModesAndCoolingGroups()
    {
        var service = ConfigurationService.Instance;
        var original = service.GetCurrent().Fans.Clone();
        byte[] modes = [0, 1, 4, 5, 6];
        try
        {
            foreach (byte mode in modes)
            {
                int fanm = DiscoveryFanReference.SlotForMode(mode);
                Assert.IsGreaterThanOrEqualTo(0, fanm);
                for (int group = 0; group <= 3; group++)
                {
                    var factory = DiscoveryFanReference.GetFactoryTable(mode, group)!;
                    Assert.AreSame(NativeFanTableLayout.Discovery, factory.Layout);

                    var legacyStages = FanCurveProfile.CreateDefaultNativeStages(factory);
                    legacyStages[1].CpuTargetRpm = 3000;
                    legacyStages[1].GpuTargetRpm = 3100;
                    legacyStages.RemoveAt(DiscoveryFanReference.StageCount - 1);
                    Assert.HasCount(DiscoveryFanReference.StageCount - 1, legacyStages);

                    service.Update(cfg =>
                    {
                        cfg.Fans = new FanConfig
                        {
                            CustomMethod = (int)CustomFanControlMethod.NativeEc
                        };
                        var modeCfg = mode switch
                        {
                            0 => cfg.Fans.Quiet,
                            4 => cfg.Fans.Performance,
                            5 => cfg.Fans.Turbo,
                            6 => cfg.Fans.Eco,
                            _ => cfg.Fans.Balanced
                        };
                        modeCfg.ControlMode = (int)FanControlMode.Custom;
                        modeCfg.NativeStages = legacyStages.Select(stage => stage.Copy()).ToArray();
                    });
                    service.Reload();

                    var loaded = FanCurveStorage.Load(mode, factory);
                    Assert.HasCount(DiscoveryFanReference.StageCount, loaded.NativeStages!);
                    Assert.AreEqual(3000, loaded.NativeStages![1].CpuTargetRpm);
                    Assert.AreEqual(3100, loaded.NativeStages![1].GpuTargetRpm);

                    var expected = DiscoveryFanReference.GetRawSlot(group * 5 + fanm);
                    System.Buffers.Binary.BinaryPrimitives.WriteUInt16BigEndian(expected.AsSpan(16, 2), 3000);
                    System.Buffers.Binary.BinaryPrimitives.WriteUInt16BigEndian(expected.AsSpan(18, 2), 3100);

                    Assert.IsTrue(MainViewModel.TryEncodeFirmwareProfile(loaded, factory, out byte[] payload, out string? error), error);
                    Assert.HasCount(DiscoveryFanReference.TableSizeBytes, payload);
                    CollectionAssert.AreEqual(expected, payload);

                    var staleDraft = loaded.Copy();
                    staleDraft.NativeStages!.RemoveAt(DiscoveryFanReference.StageCount - 1);
                    FanCurveStorage.Save(mode, staleDraft, factory);
                    service.Reload();
                    var reloaded = FanCurveStorage.Load(mode, factory);
                    Assert.HasCount(DiscoveryFanReference.StageCount, reloaded.NativeStages!);
                    Assert.IsTrue(MainViewModel.TryEncodeFirmwareProfile(reloaded, factory, out byte[] savedPayload, out error), error);
                    CollectionAssert.AreEqual(expected, savedPayload);
                }
            }
        }
        finally { service.Update(config => config.Fans = original); }
    }

    [TestMethod]
    public void DiscoveryFirmwareEncoderRejectsOtherInvalidStageCountsAndTerminalTransitions()
    {
        var factory = DiscoveryFanReference.GetFactoryTable(1, 1)!;
        var profile = FanCurveProfile.CreateDefault(1, factory);
        profile.NativeStages!.RemoveRange(10, 2);
        Assert.IsFalse(MainViewModel.TryEncodeFirmwareProfile(profile, factory, out _, out string? error));
        Assert.IsNotNull(error);
        StringAssert.Contains(error, "received 10");

        profile.NativeStages = FanCurveProfile.CreateDefaultNativeStages(factory);
        profile.NativeStages[^1].CpuRiseC = 120;
        Assert.IsFalse(MainViewModel.TryEncodeFirmwareProfile(profile, factory, out _, out _));
    }

    [TestMethod]
    public void GraphCreationForBothTabsDoesNotModifyTheCurve()
    {
        var profile = FanCurveProfile.CreateDefault(0);
        string before = JsonSerializer.Serialize(profile.Stages);
        var cpu = FanCurveWindow.BuildGraph(profile.Stages, gpu: false);
        var gpu = FanCurveWindow.BuildGraph(profile.Stages, gpu: true);
        Assert.HasCount(5, cpu.StageIndices);
        Assert.HasCount(6, gpu.StageIndices);
        Assert.AreEqual(before, JsonSerializer.Serialize(profile.Stages));
    }

    [TestMethod]
    public void GraphIncludesAReachableLastSlot()
    {
        var stages = new[]
        {
            new FanStage { CpuRiseC = 60, GpuRiseC = 60 },
            new FanStage { CpuRiseC = 127, GpuRiseC = 127, CpuBoostPercent = 100 }
        };
        var graph = FanCurveWindow.BuildGraph(stages, gpu: false);
        CollectionAssert.AreEqual(new[] { 1 }, graph.StageIndices);
        CollectionAssert.AreEqual(new[] { 100 }, graph.BoostPercents);
    }

    [TestMethod]
    public void ShortCurveCannotReactivateFactoryTailTransitions()
    {
        var profile = new FanCurveProfile
        {
            Stages = new[] { new FanStage { CpuRiseC = 60, GpuRiseC = 60 } }
        };
        profile.Normalize(5);
        var result = new FanCurveFollower().Evaluate(125, 125, profile.Stages);
        Assert.AreEqual(0, result.Stage);
    }

    [TestMethod]
    public void FirmwareLinkedTargets_DefaultsFalseAndPersistsGlobally()
    {
        var service = ConfigurationService.Instance;
        var original = service.GetCurrent().Fans.Clone();
        try
        {
            Assert.IsFalse(new FanConfig().FirmwareLinkedTargets);
            service.Update(config => config.Fans.FirmwareLinkedTargets = false);
            service.Flush();
            Assert.IsFalse(service.GetCurrent().Fans.FirmwareLinkedTargets);
            service.Update(config => config.Fans.FirmwareLinkedTargets = true);
            service.Flush();
            Assert.IsTrue(service.GetCurrent().Fans.FirmwareLinkedTargets);
        }
        finally { service.Update(config => config.Fans = original); }
    }
}
