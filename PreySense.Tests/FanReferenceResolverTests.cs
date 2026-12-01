using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class FanReferenceResolverTests
{
    [TestMethod]
    public void TemperatureEstimateUsesBundledReferenceCurve()
    {
        var source = FanReferenceResolver.BundledFallback;
        Assert.AreEqual(3902, source.EstimateAtTemperature(1, 65, 40).MinimumRpm);
    }
    [TestMethod]
    public void TemperatureEstimateUsesFactoryRisesAndAllowsUnknownCoupledSensor()
    {
        var source = FanReferenceResolver.BundledFallback;
        var cool = source.EstimateAtTemperature(1, 40, 40);
        Assert.AreEqual(2720, cool.MinimumRpm);
        Assert.AreEqual(4880, cool.MaximumRpm);
        var warm = source.EstimateAtTemperature(1, 70, 40);
        Assert.AreEqual(3902, warm.MinimumRpm);
        Assert.AreEqual(4880, warm.MaximumRpm);
        var hot = source.EstimateAtTemperature(1, 90, 40);
        Assert.AreEqual(4880, hot.MinimumRpm);
        Assert.AreEqual(4880, hot.MaximumRpm);
        var gpu = source.EstimateAtTemperature(1, 80, 40, gpu: true);
        Assert.AreEqual(4720, gpu.MinimumRpm);
        Assert.AreEqual(4720, gpu.MaximumRpm);
        Assert.IsTrue(gpu.IsApproximate);
        StringAssert.Contains(gpu.Description, "unknown");
    }

    [TestMethod]
    public void RangeExcludesUnreachableMaxSlotButRetainsItAsInterpolationEndpoint()
    {
        var source = FanReferenceResolver.BundledFallback;
        var zero = source.EstimateRange(1, 0);
        Assert.AreEqual(0, zero.MinimumRpm);
        Assert.AreEqual(3600, zero.MaximumRpm);
        var maximum = source.EstimateRange(1, 100);
        Assert.AreEqual(6800, maximum.MinimumRpm);
        Assert.AreEqual(6800, maximum.MaximumRpm);
        var variant = source.EstimateRange(1, 100, gpu: true, variantBit: 1);
        Assert.AreEqual(4900, variant.MinimumRpm);
        Assert.AreEqual(4900, variant.MaximumRpm);
    }

    [TestMethod]
    public void Resolve_SelectsModelSpecificReference_AndRejectsUnrelatedModels()
    {
        var phn = FanReferenceResolver.Resolve(new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08"));
        Assert.IsTrue(phn.HasVerifiedReference);
        Assert.IsNotNull(phn.TryGetTable(1));
        Assert.AreEqual(0, phn.VariantBit);
        Assert.AreEqual(FanVariantSource.DefaultVariant0, phn.VariantSource);
        Assert.AreEqual(6800, phn.FirmwareMaxCpuRpm);
        Assert.AreEqual(6400, phn.FirmwareMaxGpuRpm);

        var phnVariant1 = FanReferenceResolver.Resolve(
            new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08"),
            measuredCpuMaxRpm: 4850,
            measuredGpuMaxRpm: 4900);
        Assert.IsTrue(phnVariant1.HasVerifiedReference);
        Assert.AreEqual(1, phnVariant1.VariantBit);
        Assert.AreEqual(FanVariantSource.InferredFromMeasuredMaxRpm, phnVariant1.VariantSource);
        Assert.AreEqual(4850, phnVariant1.FirmwareMaxCpuRpm);
        Assert.AreEqual(4900, phnVariant1.FirmwareMaxGpuRpm);

        var nitro = FanReferenceResolver.Resolve(new FanReferenceIdentity("Nitro AN515-57", "V1.19", "1.02"));
        Assert.IsFalse(nitro.HasVerifiedReference);
        Assert.IsNull(nitro.TryGetTable(1));
        Assert.IsNull(nitro.FirmwareMaxCpuRpm);
        Assert.AreEqual(FanVariantSource.None, nitro.VariantSource);
    }

    [TestMethod]
    public void SchemaV3_To_V4_Migration_PreservesNumericBoostRequestsExactly()
    {
        string path = Path.Combine(Path.GetTempPath(), $"PreySenseFanMig-{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(path, """
                {
                  "SchemaVersion": 3,
                  "Fans": {
                    "UseSlider": false,
                    "CpuMaxRpm": 6400,
                    "GpuMaxRpm": 6400,
                    "Balanced": {
                      "ControlMode": 2,
                      "UseSlider": true,
                      "ManualCpuDutyPercent": 35,
                      "ManualGpuDutyPercent": 45,
                      "Stages": [
                        { "CpuTempC": 60, "GpuTempC": 55, "CpuDutyPercent": 30, "GpuDutyPercent": 40 },
                        { "CpuTempC": 127, "GpuTempC": 127, "CpuDutyPercent": 70, "GpuDutyPercent": 80 }
                      ]
                    }
                  }
                }
                """);

            var cfg = new PreySense.Core.Configuration.ConfigurationService(path).GetCurrent();
            Assert.AreEqual(4, cfg.SchemaVersion);
            Assert.AreEqual(35, cfg.Fans.Balanced.ManualCpuBoostPercent);
            Assert.AreEqual(45, cfg.Fans.Balanced.ManualGpuBoostPercent);
            Assert.AreEqual(30, cfg.Fans.Balanced.Stages![0].CpuBoostPercent);
            Assert.AreEqual(40, cfg.Fans.Balanced.Stages![0].GpuBoostPercent);
            Assert.AreEqual(70, cfg.Fans.Balanced.Stages![1].CpuBoostPercent);
            Assert.AreEqual(80, cfg.Fans.Balanced.Stages![1].GpuBoostPercent);

            using var saved = System.Text.Json.JsonDocument.Parse(File.ReadAllText(path));
            var fansJson = saved.RootElement.GetProperty("Fans");
            Assert.IsFalse(fansJson.TryGetProperty("CpuMaxRpm", out _));
            Assert.IsFalse(fansJson.TryGetProperty("GpuMaxRpm", out _));
            var balancedJson = fansJson.GetProperty("Balanced");
            Assert.IsFalse(balancedJson.TryGetProperty("UseSlider", out _));
            Assert.IsFalse(balancedJson.TryGetProperty("ManualCpuDutyPercent", out _));
            Assert.IsFalse(balancedJson.GetProperty("Stages")[0].TryGetProperty("CpuDutyPercent", out _));
        }
        finally { if (File.Exists(path)) File.Delete(path); }
    }

    [TestMethod]
    public void WpfFanCurveControl_ClampsDraggedPointsToFactoryReferenceAndMonotonicOrder()
    {
        WpfTestApplication.Invoke(() =>
        {
            var control = new PreySense.Frontend.Controls.WpfFanCurveControl
            {
                UseRpmMode = true,
                MaximumRpm = 6800,
                FactoryTemperatures = [56, 65, 72],
                FactoryRpms = [1800, 1970, 2350],
                LeadInFactoryRpm = 0,
                Temperatures = [56, 65, 72],
                Values = [2000, 2500, 3000]
            };

            // Attempting to drag point 1 (65°C) below its 1970 RPM factory reference clamps to 1970
            control.SetPointValue(1, 1200);
            Assert.AreEqual(1970, control.Values[1]);
            Assert.AreEqual(1970, control.Values[0]);
            Assert.AreEqual(3000, control.Values[2]);
        });
    }

    [TestMethod]
    public void CoolBoost_And_ExtendedDiagnostics_ReflectSupportedHardware()
    {
        var mock = new PreySense.Core.Services.MockHardwareService
        {
            CoolBoostSupported = true,
            CoolBoostState = true,
            FanReferenceIdentity = new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08")
        };
        using var vm = new PreySense.Frontend.ViewModels.MainViewModel(mock);
        Assert.IsTrue(vm.IsCoolBoostSupported);
        Assert.IsTrue(vm.CoolBoostEnabled);

        var diag = vm.GetFanControlDiagnostics();
        Assert.AreEqual(FanControlBackend.FactoryReferenceHeadroom, diag.Backend);
        Assert.IsTrue(diag.RpmEditorAvailable);
        Assert.IsTrue(diag.CoolBoostSupported);
        Assert.IsTrue(diag.CoolBoostEnabled == true);
        Assert.IsFalse(diag.NativeFanTableSupported);
        Assert.AreEqual(6800, diag.FirmwareMaxCpuRpm);
        Assert.AreEqual(6400, diag.FirmwareMaxGpuRpm);
    }

    [TestMethod]
    public void EvaluateContinuous_InterpolatesLinearly_ClampsToFactoryFloor_AndApplies3DegreeHysteresis()
    {
        var table = FactoryFanReference.GetTable(1, variantBit: 0);
        var stages = FanCurveProfile.DefaultRequestStages(1);
        // Balanced CPU ladder: stage 0 rise=56 (point 0 = 56°C), stage 1 rise=65 (point 1 = 65°C)
        stages[1].CpuBoostPercent = 20;
        stages[2].CpuBoostPercent = 60;

        var follower = new FanCurveFollower();
        int r0 = table.EstimateTargetRpmAtTemperature(56, 20, gpu: false);
        int r1 = table.EstimateTargetRpmAtTemperature(65, 60, gpu: false);
        // Midpoint around 60.5°C -> at 60°C (fraction 4/9)
        int expectedRpm60 = (int)Math.Round(r0 + (r1 - r0) * (4.0 / 9.0), MidpointRounding.AwayFromZero);
        int expectedBoost60 = table.EstimateBoostPercentAtTemperature(60, expectedRpm60, gpu: false);

        var (cpu60, _, _) = follower.EvaluateContinuous(60, 40, stages, table);
        Assert.AreEqual(expectedBoost60, cpu60);

        // 2°C drop (60 -> 58) stays at 60°C due to 3°C continuous cooling hysteresis
        var (cpu58, _, _) = follower.EvaluateContinuous(58, 40, stages, table);
        Assert.AreEqual(expectedBoost60, cpu58);

        // 3°C drop (60 -> 57) updates effective temperature to 57°C
        var (cpu57, _, _) = follower.EvaluateContinuous(57, 40, stages, table);
        Assert.IsLessThan(cpu60, cpu57);

        // Percentage-only fallback (no factory table) interpolates boost % directly
        var pctFollower = new FanCurveFollower();
        var (pct60, _, _) = pctFollower.EvaluateContinuous(60, 40, stages, factoryTable: null);
        Assert.AreEqual(38, pct60);
    }

    [TestMethod]
    public void MigratedCustomCurve_PreservesSteppedInterpolationMode()
    {
        string path = Path.Combine(Path.GetTempPath(), $"PreySenseFanStepped-{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(path, """
                {
                  "SchemaVersion": 3,
                  "Fans": {
                    "Balanced": {
                      "ControlMode": 2,
                      "Stages": [
                        { "CpuTempC": 60, "GpuTempC": 60, "CpuDutyPercent": 30, "GpuDutyPercent": 30 },
                        { "CpuTempC": 127, "GpuTempC": 127, "CpuDutyPercent": 70, "GpuDutyPercent": 70 }
                      ]
                    }
                  }
                }
                """);

            var cfg = new PreySense.Core.Configuration.ConfigurationService(path).GetCurrent();
            Assert.AreEqual((int)FanCurveInterpolationMode.Stepped, cfg.Fans.Balanced.InterpolationMode);
        }
        finally { if (File.Exists(path)) File.Delete(path); }
    }
}
