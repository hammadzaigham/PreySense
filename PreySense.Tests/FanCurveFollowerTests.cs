using PreySense.Core.Configuration;
using PreySense.Mode;
using System.Text.Json;

namespace PreySense.Tests;

[TestClass]
public class FanCurveFollowerTests
{
    [TestMethod]
    public void SoftwareCpuTemperatureUsesElapsedTimeAndBypassesSmoothingAtSafetyThreshold()
    {
        var filter = new SoftwareCpuTempFilter();

        Assert.AreEqual(40, filter.Update(40, 1000));
        // Missing RAPL always uses the conservative 3 s rise.
        Assert.AreEqual(59, filter.Update(70, 4000));
        Assert.AreEqual(59, filter.Update(null, 4100));
        Assert.AreEqual(96, filter.Update(96, 4200), "Immediate raw tracking at the default 95°C ceiling.");

        filter.Reset();
        Assert.AreEqual(48, filter.Update(48, 4300));
    }

    [TestMethod]
    public void SharedRpmProgressInterpolatesBothTargetsAndDelaysDecreases()
    {
        var table = FactoryFanReference.GetTable(1);
        var profile = new FanCurveProfile
        {
            HysteresisCelsius = 3,
            DecreaseDelaySeconds = 2,
            SoftwareCoolingPoints =
            [
                new() { CpuTempC = 40, GpuTempC = 30, CpuTargetRpm = 1800, GpuTargetRpm = 1850 },
                new() { CpuTempC = 80, GpuTempC = 70, CpuTargetRpm = 3600, GpuTargetRpm = 3600 }
            ]
        };
        var follower = new FanCurveFollower();
        int cpuHalf = table.EstimateAbsoluteBoostPercent(2700);
        int gpuHalf = table.EstimateAbsoluteBoostPercent(2725, true);
        Assert.AreEqual(1800, FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 40, false, table, true));
        Assert.AreEqual(1850, FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 30, true, table, true));
        Assert.AreEqual((cpuHalf, gpuHalf, 1), follower.EvaluateProfile(45, 50, profile, table, 1000, true));
        Assert.AreEqual((cpuHalf, gpuHalf, 1), follower.EvaluateProfile(45, 49, profile, table, 2000, true));
        Assert.AreEqual((cpuHalf, gpuHalf, 1), follower.EvaluateProfile(40, 30, profile, table, 3000, true));
        Assert.AreEqual((table.EstimateAbsoluteBoostPercent(1800), table.EstimateAbsoluteBoostPercent(1850, true), 1),
            follower.EvaluateProfile(40, 30, profile, table, 5000, true));
    }

    [TestMethod]
    public void SharedDemandUsesBothLinearCurvesAndDelaysOnlyTheSharedDecrease()
    {
        var profile = new FanCurveProfile
        {
            HysteresisCelsius = 3,
            DecreaseDelaySeconds = 2,
            SoftwareCoolingPoints =
            [
                new() { CpuTempC = 40, GpuTempC = 30, CoolingPercent = 0 },
                new() { CpuTempC = 80, GpuTempC = 70, CoolingPercent = 100 }
            ]
        };
        var follower = new FanCurveFollower();
        Assert.AreEqual((0, 0, 0), follower.EvaluateProfile(35, 25, profile, nowMs: 1000));
        Assert.AreEqual((50, 50, 1), follower.EvaluateProfile(55, 50, profile, nowMs: 2000));
        Assert.AreEqual((75, 75, 1), follower.EvaluateProfile(70, 40, profile, nowMs: 3000));
        Assert.AreEqual((75, 75, 1), follower.EvaluateProfile(69, 39, profile, nowMs: 4000));
        Assert.AreEqual((75, 75, 1), follower.EvaluateProfile(55, 25, profile, nowMs: 5000));
        Assert.AreEqual((38, 38, 1), follower.EvaluateProfile(55, 25, profile, nowMs: 7000));
    }

    [TestMethod]
    public void SharedDemand_ExcludesGpuWhenConfirmedAsleep_AndResumesWhenValidGpuReturns()
    {
        var profile = new FanCurveProfile
        {
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 0,
            SoftwareCoolingPoints =
            [
                new() { CpuTempC = 40, GpuTempC = 30, CoolingPercent = 0 },
                new() { CpuTempC = 80, GpuTempC = 70, CoolingPercent = 100 }
            ]
        };
        var follower = new FanCurveFollower();

        // CPU 70°C alone is 75% on the CPU axis. Feeding 70°C into the GPU axis would be 100%.
        var asleep = follower.EvaluateProfile(
            70, 0, profile, nowMs: 1000,
            gpuThermalPolicy: SoftwareGpuThermalPolicy.ExcludeAsleep);
        Assert.AreEqual((75, 75, 1), asleep, "Confirmed sleep must use CPU-only demand for both fans.");

        // Missing GPU while not confirmed asleep keeps the conservative CPU substitution.
        var failed = follower.EvaluateProfile(
            70, 0, profile, nowMs: 2000,
            gpuThermalPolicy: SoftwareGpuThermalPolicy.FallbackToCpuTemperature);
        Assert.AreEqual((100, 100, 2), failed, "Genuine sensor failure must keep CPU→GPU fallback.");

        // Valid awake GPU hotter than CPU drives shared max demand again.
        var awake = follower.EvaluateProfile(
            55, 70, profile, nowMs: 3000,
            gpuThermalPolicy: SoftwareGpuThermalPolicy.UseMeasuredTemperature);
        Assert.AreEqual((100, 100, 2), awake, "Active valid GPU temperature must rejoin coordinated demand.");
    }

    [TestMethod]
    public void AbsoluteSharedDemand_ExcludesGpuAxisWhileAsleep()
    {
        var profile = new FanCurveProfile
        {
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 0,
            SoftwareCoolingPoints =
            [
                new() { CpuTempC = 40, GpuTempC = 30, CoolingPercent = 0 },
                new() { CpuTempC = 80, GpuTempC = 70, CoolingPercent = 100 }
            ]
        };
        var follower = new FanCurveFollower();
        var (cpuRpm, gpuRpm, _) = follower.EvaluateAbsoluteRpmProfile(
            70, 0, profile, 0, 6000, 0, 5000, nowMs: 1000,
            gpuThermalPolicy: SoftwareGpuThermalPolicy.ExcludeAsleep);
        Assert.AreEqual(4500, cpuRpm); // 75% of 6000
        Assert.AreEqual(3750, gpuRpm); // 75% of 5000 — same CPU demand, not 100%
    }

    [TestMethod]
    public void SoftwareGpuThermalPolicyResolver_DistinguishesSleepFromFailure()
    {
        Assert.AreEqual(
            SoftwareGpuThermalPolicy.ExcludeAsleep,
            SoftwareGpuThermalPolicyResolver.Resolve(gpuTemperatureC: null, nvidiaDisplayInD0: false));
        Assert.AreEqual(
            SoftwareGpuThermalPolicy.ExcludeAsleep,
            SoftwareGpuThermalPolicyResolver.Resolve(gpuTemperatureC: 72, nvidiaDisplayInD0: false),
            "Confirmed sleep wins even if a stale GPU sample is present.");
        Assert.AreEqual(
            SoftwareGpuThermalPolicy.UseMeasuredTemperature,
            SoftwareGpuThermalPolicyResolver.Resolve(gpuTemperatureC: 72, nvidiaDisplayInD0: true));
        Assert.AreEqual(
            SoftwareGpuThermalPolicy.FallbackToCpuTemperature,
            SoftwareGpuThermalPolicyResolver.Resolve(gpuTemperatureC: null, nvidiaDisplayInD0: true));
        Assert.AreEqual(
            SoftwareGpuThermalPolicy.FallbackToCpuTemperature,
            SoftwareGpuThermalPolicyResolver.Resolve(gpuTemperatureC: null, nvidiaDisplayInD0: null));
        Assert.AreEqual(
            SoftwareGpuThermalPolicy.FallbackToCpuTemperature,
            SoftwareGpuThermalPolicyResolver.Resolve(gpuTemperatureC: 0, nvidiaDisplayInD0: null),
            "Non-positive GPU temperature with unknown power state must not be treated as asleep.");
        Assert.AreEqual(
            SoftwareGpuThermalPolicy.UseMeasuredTemperature,
            SoftwareGpuThermalPolicyResolver.Resolve(gpuTemperatureC: 55, nvidiaDisplayInD0: null),
            "Measured GPU temperature remains usable when sleep cannot be confirmed.");
        Assert.AreEqual(
            SoftwareGpuThermalPolicy.ExcludeAsleep,
            SoftwareGpuThermalPolicyResolver.Resolve(
                null, nvidiaDisplayInD0: true, PreySense.Gpu.GpuSensorSupply.IdleSuppressed),
            "Intentional idle D0 suppression must not be treated as a sensor failure.");
        Assert.AreEqual(
            SoftwareGpuThermalPolicy.ActiveSensorFailed,
            SoftwareGpuThermalPolicyResolver.Resolve(
                null, nvidiaDisplayInD0: true, PreySense.Gpu.GpuSensorSupply.ActiveMissingTemperature));
        Assert.AreEqual(
            SoftwareGpuThermalPolicy.FallbackToCpuTemperature,
            SoftwareGpuThermalPolicyResolver.Resolve(
                null, nvidiaDisplayInD0: true, PreySense.Gpu.GpuSensorSupply.Measured),
            "Measured supply without a positive temperature must not claim UseMeasuredTemperature.");
    }

    [TestMethod]
    public void DecodeDisplayDevicePowerState_NullSafeSleepContract()
    {
        // Confirmed D0 / non-D0 vs unavailable: Software must map only D1–D3 to ExcludeAsleep.
        var d0 = new byte[56];
        BitConverter.GetBytes(d0.Length).CopyTo(d0, 0);
        BitConverter.GetBytes(1).CopyTo(d0, 4);
        var d3 = new byte[56];
        BitConverter.GetBytes(d3.Length).CopyTo(d3, 0);
        BitConverter.GetBytes(3).CopyTo(d3, 4);
        var unspecified = new byte[56];
        BitConverter.GetBytes(unspecified.Length).CopyTo(unspecified, 0);
        BitConverter.GetBytes(0).CopyTo(unspecified, 4);

        Assert.AreEqual(1, PreySense.Helpers.DeviceHelper.DecodeDisplayDevicePowerState(d0));
        Assert.AreEqual(3, PreySense.Helpers.DeviceHelper.DecodeDisplayDevicePowerState(d3));
        Assert.IsNull(
            PreySense.Helpers.DeviceHelper.DecodeDisplayDevicePowerState(unspecified),
            "PowerDeviceUnspecified (0) must decode to null, never a sleep state.");
        Assert.IsNull(PreySense.Helpers.DeviceHelper.DecodeDisplayDevicePowerState(ReadOnlySpan<byte>.Empty));

        bool? AsD0(int? state) => state is int s
            ? s == 1 ? true : s is >= 2 and <= 4 ? false : null
            : null;
        Assert.AreEqual(SoftwareGpuThermalPolicy.ExcludeAsleep,
            SoftwareGpuThermalPolicyResolver.Resolve(null, AsD0(3)));
        Assert.AreEqual(SoftwareGpuThermalPolicy.FallbackToCpuTemperature,
            SoftwareGpuThermalPolicyResolver.Resolve(null, AsD0(null)));
        Assert.AreEqual(SoftwareGpuThermalPolicy.FallbackToCpuTemperature,
            SoftwareGpuThermalPolicyResolver.Resolve(null, AsD0(0)),
            "Unspecified power state must not be treated as asleep.");
    }

    [TestMethod]
    [DoNotParallelize]
    public void SharedCoolingPersistsOnlyAfterAnExplicitDraftWhileRetainingLegacySettings()
    {
        var service = ConfigurationService.Instance;
        var original = service.GetCurrent().Fans;
        try
        {
            var profile = new FanCurveProfile
            {
                ControlMode = FanControlMode.Custom,
                CpuPoints = [new() { TempC = 44 }, new() { TempC = 80, BoostPercent = 75 }],
                GpuPoints = [new() { TempC = 35 }, new() { TempC = 65, BoostPercent = 20 }, new() { TempC = 90, BoostPercent = 45 }]
            };
            FanCurveStorage.Save(1, profile);
            var saved = FanCurveStorage.Load(1);
            string before = JsonSerializer.Serialize(saved);
            var draft = saved.CreateSoftwareCoolingDraft(null, false);
            Assert.HasCount(3, draft);
            Assert.AreEqual(0, draft[0].CoolingPercent);
            Assert.AreEqual(before, JsonSerializer.Serialize(saved));

            FanCurveStorage.Save(1, saved);
            var legacy = FanCurveStorage.Load(1);
            Assert.IsNull(legacy.SoftwareCoolingPoints);
            Assert.AreEqual((75, 20, 2), new FanCurveFollower().EvaluateProfile(80, 65, legacy));

            saved.SoftwareCoolingPoints = draft;
            FanCurveStorage.Save(1, saved);
            var converted = FanCurveStorage.Load(1);
            Assert.AreEqual(JsonSerializer.Serialize(draft), JsonSerializer.Serialize(converted.SoftwareCoolingPoints));
            Assert.AreEqual(JsonSerializer.Serialize(legacy.CpuPoints), JsonSerializer.Serialize(converted.CpuPoints));
            Assert.AreEqual(JsonSerializer.Serialize(legacy.GpuPoints), JsonSerializer.Serialize(converted.GpuPoints));
            Assert.AreEqual((75, 75, 3), new FanCurveFollower().EvaluateProfile(80, 65, converted));
        }
        finally
        {
            service.Update(config => config.Fans = original);
        }
    }

    [TestMethod]
    public void ProgressReportsImmediateIndependentStagesAndNoPendingState()
    {
        var follower = new FanCurveFollower();
        var stages = FanCurveProfile.DefaultStages(1);
        follower.Evaluate(65, 40, stages, 2, 1000);
        Assert.AreEqual(2, follower.CpuStage);
        Assert.IsNull(follower.CpuPendingStage);
        Assert.AreEqual(0, follower.GpuStage);
        Assert.IsNull(follower.GpuPendingStage);
        follower.Evaluate(65, 40, stages, 2, 3000);
        Assert.AreEqual(2, follower.CpuStage);
        Assert.IsNull(follower.CpuPendingStage);
        follower.Reset();
        Assert.AreEqual(0, follower.CpuStage);
        Assert.IsNull(follower.CpuPendingStage);
    }
    private static FanStage[] Balanced() => FanCurveProfile.DefaultStages(1);

    [TestMethod]
    public void UnsynchronizedFansUseTheirOwnTemperatureRegardlessOfLegacyDelay()
    {
        var stages = new[]
        {
            new FanStage { CpuRiseC = 75, GpuRiseC = 90, CpuBoostPercent = 30, GpuBoostPercent = 30 },
            new FanStage { CpuRiseC = 127, GpuRiseC = 127, CpuBoostPercent = 100, GpuBoostPercent = 100 }
        };
        var follower = new FanCurveFollower();
        Assert.AreEqual((100, 30, 1), follower.Evaluate(90, 45, stages, 0, 0));
        Assert.AreEqual((30, 100, 1), follower.Evaluate(45, 95, stages, 0, 1));
        follower.Reset();
        Assert.AreEqual((100, 30, 1), follower.Evaluate(90, 45, stages, 2, 0));
        Assert.AreEqual((100, 100, 1), follower.Evaluate(90, 95, stages, 2, 1000));
        Assert.AreEqual((100, 100, 1), follower.Evaluate(90, 95, stages, 2, 2000));
        Assert.AreEqual((100, 100, 1), follower.Evaluate(90, 95, stages, 2, 3000));
    }

    [TestMethod]
    public void InitialHotSampleIsImmediateDespiteLegacyDelay()
    {
        var follower = new FanCurveFollower();
        var stages = Balanced();
        Assert.AreEqual(1, follower.Evaluate(56, 40, stages, 2, 0).Stage);
        Assert.AreEqual(1, follower.Evaluate(56, 40, stages, 2, 1999).Stage);
        Assert.AreEqual(1, follower.Evaluate(56, 40, stages, 2, 2000).Stage);
    }

    [TestMethod]
    public void StageZeroStaysStoppedUntilRiseTrip()
    {
        var follower = new FanCurveFollower();
        var stages = Balanced();
        stages[1].CpuBoostPercent = 35;
        var (cpu, gpu, stage) = follower.Evaluate(40, 40, stages, 0, 0);
        Assert.AreEqual(0, stage);
        Assert.AreEqual(0, cpu);
        Assert.AreEqual(0, gpu);
        (cpu, gpu, stage) = follower.Evaluate(56, 40, stages, 0, 1000);
        Assert.AreEqual(1, stage);
        Assert.AreEqual(35, cpu);
        Assert.AreEqual(0, gpu);
    }

    [TestMethod]
    public void IndependentFansEvaluateTheirOwnBoosts()
    {
        var follower = new FanCurveFollower();
        var stages = Balanced();
        stages[1].CpuBoostPercent = 28;
        stages[1].GpuBoostPercent = 44;

        var (indCpu, indGpu, _) = follower.Evaluate(56, 40, stages, 0, 2000);
        Assert.AreEqual(28, indCpu);
        Assert.AreEqual(stages[0].GpuBoostPercent, indGpu, "A cool GPU must stay on its own stage.");
    }

    [TestMethod]
    public void GpuRiseAloneAdvancesStage()
    {
        var follower = new FanCurveFollower();
        var stages = Balanced();
        var (_, _, stage) = follower.Evaluate(40, 50, stages, 0, 0);
        Assert.AreEqual(1, stage);
    }

    [TestMethod]
    public void RetreatUsesPreviousRisePerSensor()
    {
        var follower = new FanCurveFollower();
        var stages = Balanced();
        follower.Evaluate(65, 56, stages, 0, 0);
        var (_, _, stage) = follower.Evaluate(65, 56, stages, 0, 1000);
        Assert.AreEqual(2, stage);
        // GPU still at 56 keeps GPU at stage 2 (so Math.Max(_cpuStage, _gpuStage) remains 2).
        (_, _, stage) = follower.Evaluate(50, 56, stages, 0, 2000);
        Assert.AreEqual(2, stage);
        // Both below stage-1 rises → stage 1; still above stage-0 rises (56/50) → stay at 1.
        (_, _, stage) = follower.Evaluate(60, 52, stages, 0, 3000);
        Assert.AreEqual(1, stage);
        // Both below stage-0 rises → cold floor.
        (_, _, stage) = follower.Evaluate(40, 40, stages, 0, 4000);
        Assert.AreEqual(0, stage);
    }

    [TestMethod]
    public void StageChangesImmediatelyWithoutDelay()
    {
        var follower = new FanCurveFollower();
        var stages = Balanced();
        var (_, _, stage) = follower.Evaluate(40, 40, stages);
        Assert.AreEqual(0, stage);
        (_, _, stage) = follower.Evaluate(56, 40, stages);
        Assert.AreEqual(1, stage);
    }

    [TestMethod]
    public void LegacyDelayAndTimestampDoNotHoldStageChanges()
    {
        var follower = new FanCurveFollower();
        var stages = Balanced();
        follower.Evaluate(40, 40, stages, delaySeconds: 2, nowMs: 0);
        var (_, _, stage) = follower.Evaluate(56, 40, stages, delaySeconds: 2, nowMs: 500);
        Assert.AreEqual(1, stage);
        (_, _, stage) = follower.Evaluate(56, 40, stages, delaySeconds: 2, nowMs: 2499);
        Assert.AreEqual(1, stage);
        (_, _, stage) = follower.Evaluate(56, 40, stages, delaySeconds: 2, nowMs: 2500);
        Assert.AreEqual(1, stage);
    }

    [TestMethod]
    public void DisabledTripDoesNotAdvanceOnThatSensor()
    {
        var follower = new FanCurveFollower();
        var quiet = FanCurveProfile.DefaultStages(0);
        // Quiet stage 5: CPU rise 127, GPU rise 80 — only GPU can advance to stage 6.
        follower.Evaluate(90, 75, quiet, 0, 0);
        var (_, _, stage) = follower.Evaluate(100, 75, quiet, 0, 1000);
        Assert.IsLessThanOrEqualTo(5, stage);
        (_, _, stage) = follower.Evaluate(100, 80, quiet, 0, 2000);
        Assert.AreEqual(6, stage);
    }

    [TestMethod]
    public void NewProfilesKeepReferenceTemperaturesWithZeroCoolingRequests()
    {
        var balanced = FanCurveProfile.CreateDefault(1);
        Assert.HasCount(12, balanced.Stages);
        Assert.AreEqual(0, balanced.Stages[0].CpuBoostPercent);
        Assert.AreEqual(0, balanced.Stages[1].CpuBoostPercent);
        Assert.AreEqual(0, balanced.Stages[3].CpuBoostPercent);
        Assert.AreEqual(0, balanced.Stages[11].CpuBoostPercent);
        CollectionAssert.AreEqual(
            FanCurveProfile.DefaultStages(0).Select(s => s.CpuRiseC).ToArray(),
            FanCurveProfile.DefaultStages(6).Select(s => s.CpuRiseC).ToArray());
    }

    [TestMethod]
    public void PerModeMaxChoiceDoesNotReplaceSavedStagesOrLeakToAnotherProfile()
    {
        var turbo = new FanCurveProfile { ControlMode = FanControlMode.Max, Stages = FanCurveProfile.DefaultStages(5) };
        turbo.Stages[1].CpuBoostPercent = 45;
        var balanced = new FanCurveProfile();
        var draft = turbo.Copy();
        Assert.AreEqual(FanControlMode.Max, draft.ControlMode);
        Assert.AreEqual(FanControlMode.Auto, balanced.ControlMode);
        draft.ControlMode = FanControlMode.Custom;
        Assert.AreEqual(FanControlMode.Max, turbo.ControlMode);
        Assert.AreEqual(45, turbo.Stages[1].CpuBoostPercent);
    }

    [TestMethod]
    public void DecodeControlModePrefersSavedValue()
    {
        Assert.AreEqual(FanControlMode.Max, FanCurveStorage.DecodeControlMode(1, false, false, 0));
        Assert.AreEqual(FanControlMode.Custom, FanCurveStorage.DecodeControlMode(2, false, true, 0));
        Assert.AreEqual(FanControlMode.Auto, FanCurveStorage.DecodeControlMode(null, false, true, 1));
        Assert.AreEqual(FanControlMode.Max, FanCurveStorage.DecodeControlMode(null, true, true, 1));
    }

    [TestMethod]
    public void FactoryDefaults_PreserveActivationAndTargetsForEveryModeAndVariant()
    {
        foreach (var table in FactoryFanReference.AllTables)
        {
            var profile = FanCurveProfile.CreateDefault(1, table);
            Assert.AreEqual(FanCurveInterpolationMode.Linear, profile.InterpolationMode);
            foreach (bool gpu in new[] { false, true })
            {
                var factoryTemps = table.GetEditableControlTemperatures(gpu);
                var pts = profile.GetPoints(gpu);
                var temperatures = pts.Select(point => point.TempC).ToArray();
                Assert.AreEqual(Math.Max(1, factoryTemps[0] - 1), temperatures[0]);
                Assert.AreEqual(factoryTemps[^1], temperatures[^1]);
                Assert.HasCount(factoryTemps.Count, pts);
                // Absolute lead-in is % of Max (default 0% → 0 RPM), not the factory stage-0 floor.
                Assert.AreEqual(0, FanCurveFollower.GetAbsoluteLeadIn(profile, gpu, table));
                Assert.AreEqual(0, pts[0].TargetRpm);
                Assert.AreEqual(0, pts[0].BoostPercent);
                Assert.AreEqual(0, FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, pts[0].TempC, gpu, table, true));
                for (int i = 1; i < pts.Count; i++)
                {
                    int expectedRpm = i == pts.Count - 1
                        ? table.GetSelectableRpmRange(pts[i].TempC, gpu).FactoryRpm
                        : table.GetSelectableRpmRange(pts[i].TempC - 1, gpu).FactoryRpm;
                    Assert.AreEqual(expectedRpm, pts[i].TargetRpm);
                    Assert.AreEqual(expectedRpm, FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, pts[i].TempC, gpu, table, true));
                }
            }
        }
    }

    [TestMethod]
    public void AbsoluteSoftware_AllowsBelowAndAboveFactoryWithinMax()
    {
        var table = FactoryFanReference.GetTable(1);
        int factoryAt65 = table.GetSelectableRpmRange(65, gpu: false).FactoryRpm;
        Assert.IsGreaterThan(0, factoryAt65);

        var profile = FanCurveProfile.CreateDefault(1, table);
        profile.CpuPoints =
        [
            new() { TempC = 50, TargetRpm = 0 },
            new() { TempC = 65, TargetRpm = Math.Max(0, factoryAt65 / 2) },
            new() { TempC = 72, BoostPercent = 35 },
            new() { TempC = 80, TargetRpm = table.MaxCpuRpm },
        ];

        Assert.AreEqual(0, FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 50, false, table, true));
        Assert.AreEqual(Math.Max(0, factoryAt65 / 2),
            FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 65, false, table, true));
        Assert.IsLessThan(factoryAt65,
            FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 65, false, table, true));
        Assert.AreEqual(table.EstimateAbsoluteTargetRpm(35, false),
            FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 72, false, table, true));
        Assert.AreEqual(table.MaxCpuRpm, FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 80, false, table, true));

        var follower = new FanCurveFollower();
        Assert.AreEqual(0, follower.EvaluateProfile(50, 50, profile, table, absoluteOfMaxRpm: true).CpuPercent);
        Assert.AreEqual(100, follower.EvaluateProfile(80, 50, profile, table, absoluteOfMaxRpm: true).CpuPercent);
    }

    [TestMethod]
    public void HeadroomSoftware_StillFloorsToFactoryWhenAbsoluteDisabled()
    {
        var table = FactoryFanReference.GetTable(1);
        int factoryAt70 = table.GetSelectableRpmRange(70, gpu: false).FactoryRpm;
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            CpuPoints = [new() { TempC = 70, BoostPercent = 0 }],
            GpuPoints = [new() { TempC = 70, BoostPercent = 0 }],
        };

        int rpm = FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 70, false, table, absoluteOfMaxRpm: false);
        Assert.AreEqual(factoryAt70, rpm);
    }

    [TestMethod]
    public void AbsoluteCurve_NormalizeAndCopy_PreservesBelowFactoryTargetRpm()
    {
        var table = FactoryFanReference.GetTable(1);
        int factoryAt65 = table.GetSelectableRpmRange(65, gpu: false).FactoryRpm;
        int below = Math.Max(0, factoryAt65 / 2);
        var profile = FanCurveProfile.CreateDefault(1, table);
        profile.ControlMode = FanControlMode.Custom;
        profile.CustomMethod = CustomFanControlMethod.Software;
        profile.CpuPoints =
        [
            new() { TempC = 50, TargetRpm = 0, BoostPercent = 0 },
            new() { TempC = 65, TargetRpm = below, BoostPercent = table.EstimateAbsoluteBoostPercent(below, false) },
            new() { TempC = 90, TargetRpm = table.MaxCpuRpm, BoostPercent = 100 },
        ];
        profile.Normalize(1);
        var copy = profile.Copy();

        Assert.AreEqual(0, copy.CpuPoints[0].TargetRpm);
        Assert.AreEqual(below, copy.CpuPoints[1].TargetRpm);
        Assert.AreEqual(table.MaxCpuRpm, copy.CpuPoints[2].TargetRpm);
        Assert.AreEqual(below, FanCurveFollower.EvaluateTargetRpmAtTemperature(copy, 65, false, table, true));

        var cfgPoint = new FanPointConfig(copy.CpuPoints[1]);
        var roundTrip = cfgPoint.ToControlPoint();
        Assert.AreEqual(below, roundTrip.TargetRpm);
        Assert.AreEqual(below, FanCurveFollower.GetAbsolutePointTarget(roundTrip, false, table));
    }

}
