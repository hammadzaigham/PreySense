using System.Text.Json;
using PreySense.Core.Configuration;
using PreySense.Frontend.Views;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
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
