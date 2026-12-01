using PreySense.Core.Configuration;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class FanCurveFollowerTests
{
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
    public void CreateDefault_WithFactoryTable_PopulatesEditablePointsAtZeroBoost_UpTo12()
    {
        var table = FactoryFanReference.GetTable(1, variantBit: 0);
        var profile = FanCurveProfile.CreateDefault(1, table);

        CollectionAssert.AreEqual(new[] { 56, 65, 72, 78, 84, 89 }, profile.CpuPoints.Select(p => p.TempC).ToArray());
        CollectionAssert.AreEqual(new[] { 50, 56, 62, 68, 73, 77 }, profile.GpuPoints.Select(p => p.TempC).ToArray());
        Assert.IsTrue(profile.CpuPoints.All(p => p.BoostPercent == 0));
        Assert.IsTrue(profile.GpuPoints.All(p => p.BoostPercent == 0));
        Assert.AreEqual(FanCurveProfile.DefaultHysteresisCelsius, profile.HysteresisCelsius);
        Assert.AreEqual(FanCurveProfile.DefaultDecreaseDelaySeconds, profile.DecreaseDelaySeconds);
        Assert.AreEqual(FanCurveInterpolationMode.Linear, profile.InterpolationMode);
    }

    [TestMethod]
    public void EvaluateProfile_DecreaseDelay_HoldsDecreasesUntilElapsed_AndCancelsOnTempRise()
    {
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 10,
            CpuPoints =
            [
                new FanControlPoint { TempC = 50, BoostPercent = 20 },
                new FanControlPoint { TempC = 80, BoostPercent = 80 }
            ],
            GpuPoints =
            [
                new FanControlPoint { TempC = 50, BoostPercent = 10 },
                new FanControlPoint { TempC = 80, BoostPercent = 70 }
            ]
        };

        var follower = new FanCurveFollower();
        var r0 = follower.EvaluateProfile(80, 80, profile, nowMs: 1000);
        Assert.AreEqual((80, 70), (r0.CpuPercent, r0.GpuPercent));

        var r1 = follower.EvaluateProfile(50, 50, profile, nowMs: 2000);
        Assert.AreEqual((80, 70), (r1.CpuPercent, r1.GpuPercent));

        var r2 = follower.EvaluateProfile(80, 80, profile, nowMs: 7000);
        Assert.AreEqual((80, 70), (r2.CpuPercent, r2.GpuPercent));

        var r3 = follower.EvaluateProfile(50, 50, profile, nowMs: 8000);
        Assert.AreEqual((80, 70), (r3.CpuPercent, r3.GpuPercent));
        var r4 = follower.EvaluateProfile(50, 50, profile, nowMs: 17999);
        Assert.AreEqual((80, 70), (r4.CpuPercent, r4.GpuPercent));
        var r5 = follower.EvaluateProfile(50, 50, profile, nowMs: 18000);
        Assert.AreEqual((20, 10), (r5.CpuPercent, r5.GpuPercent));
    }

    [TestMethod]
    public void EvaluateProfile_ConfigurableHysteresis_RespectsCustomThreshold()
    {
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            HysteresisCelsius = 5,
            DecreaseDelaySeconds = 0,
            CpuPoints =
            [
                new FanControlPoint { TempC = 50, BoostPercent = 20 },
                new FanControlPoint { TempC = 70, BoostPercent = 60 }
            ],
            GpuPoints =
            [
                new FanControlPoint { TempC = 50, BoostPercent = 20 },
                new FanControlPoint { TempC = 70, BoostPercent = 60 }
            ]
        };

        var follower = new FanCurveFollower();
        Assert.AreEqual(60, follower.EvaluateProfile(72, 72, profile, nowMs: 1000).CpuPercent);
        Assert.AreEqual(60, follower.EvaluateProfile(66, 66, profile, nowMs: 2000).CpuPercent);
        Assert.AreEqual(20, follower.EvaluateProfile(65, 65, profile, nowMs: 3000).CpuPercent);
    }

    [TestMethod]
    [DoNotParallelize]
    public void FanConfigAndStorage_FreshConfigUsesFactoryPoints_And12PointsSurviveSaveLoadWithoutStages()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            store.Save(new PreySenseConfig());

            var factoryTable = FactoryFanReference.GetTable(1, variantBit: 0);
            var loadedFresh = FanCurveStorage.Load(1, factoryTable);
            CollectionAssert.AreEqual(
                factoryTable.GetEditableControlTemperatures(gpu: false).ToArray(),
                loadedFresh.CpuPoints.Select(p => p.TempC).ToArray());
            CollectionAssert.AreEqual(
                factoryTable.GetEditableControlTemperatures(gpu: true).ToArray(),
                loadedFresh.GpuPoints.Select(p => p.TempC).ToArray());

            var twelvePointProfile = new FanCurveProfile
            {
                ControlMode = FanControlMode.Custom,
                InterpolationMode = FanCurveInterpolationMode.Linear,
                CpuPoints = Enumerable.Range(0, 12)
                    .Select(i => new FanControlPoint { TempC = 40 + i * 4, BoostPercent = 10 + i * 7 })
                    .ToList(),
                GpuPoints = Enumerable.Range(0, 12)
                    .Select(i => new FanControlPoint { TempC = 38 + i * 4, BoostPercent = 5 + i * 8 })
                    .ToList()
            };

            FanCurveStorage.Save(1, twelvePointProfile);

            var savedCfg = store.GetCurrent().Fans.Balanced;
            Assert.IsNull(savedCfg.Stages);
            Assert.IsNotNull(savedCfg.CpuPoints);
            Assert.IsNotNull(savedCfg.GpuPoints);
            Assert.HasCount(12, savedCfg.CpuPoints);
            Assert.HasCount(12, savedCfg.GpuPoints);

            var reloaded = FanCurveStorage.Load(1, factoryTable);
            Assert.HasCount(12, reloaded.CpuPoints);
            Assert.HasCount(12, reloaded.GpuPoints);
            CollectionAssert.AreEqual(
                twelvePointProfile.CpuPoints.Select(p => (p.TempC, p.BoostPercent)).ToArray(),
                reloaded.CpuPoints.Select(p => (p.TempC, p.BoostPercent)).ToArray());
            CollectionAssert.AreEqual(
                twelvePointProfile.GpuPoints.Select(p => (p.TempC, p.BoostPercent)).ToArray(),
                reloaded.GpuPoints.Select(p => (p.TempC, p.BoostPercent)).ToArray());
        }
        finally
        {
            store.Save(original);
        }
    }

    [TestMethod]
    [DoNotParallelize]
    public void LegacyStagesMigration_PreservesNonZeroStageZeroLeadInBoost_InLinearAndSteppedModes()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            var cfg = original.Clone();
            cfg.Fans.Balanced = new ModeFanCurveConfig
            {
                ControlMode = (int)FanControlMode.Custom,
                InterpolationMode = (int)FanCurveInterpolationMode.Linear,
                HysteresisCelsius = 0,
                DecreaseDelaySeconds = 0,
                CpuPoints = null,
                GpuPoints = null,
                Stages =
                [
                    new FanStageConfig { CpuTempC = 55, GpuTempC = 52, CpuBoostPercent = 25, GpuBoostPercent = 18 },
                    new FanStageConfig { CpuTempC = 75, GpuTempC = 70, CpuBoostPercent = 50, GpuBoostPercent = 40 },
                    new FanStageConfig { CpuTempC = 127, GpuTempC = 127, CpuBoostPercent = 80, GpuBoostPercent = 75 }
                ]
            };
            store.Save(cfg);

            var linearProfile = FanCurveStorage.Load(1);
            Assert.AreEqual(25, linearProfile.LeadInCpuBoostPercent);
            Assert.AreEqual(18, linearProfile.LeadInGpuBoostPercent);
            Assert.AreEqual(FanCurveInterpolationMode.Linear, linearProfile.InterpolationMode);

            var linearFollower = new FanCurveFollower();
            Assert.AreEqual((25, 18, 0), linearFollower.EvaluateProfile(40, 40, linearProfile, nowMs: 1000));

            var steppedProfile = linearProfile.Copy();
            steppedProfile.InterpolationMode = FanCurveInterpolationMode.Stepped;
            var steppedFollower = new FanCurveFollower();
            Assert.AreEqual((25, 18, 0), steppedFollower.EvaluateProfile(40, 40, steppedProfile, nowMs: 1000));
        }
        finally
        {
            store.Save(original);
        }
    }

    [TestMethod]
    public void EvaluateProfile_SteppedZeroHysteresis_ActivatesAtThresholdAndRetreatsOnlyStrictlyBelow()
    {
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 0,
            CpuPoints =
            [
                new FanControlPoint { TempC = 50, BoostPercent = 20 },
                new FanControlPoint { TempC = 70, BoostPercent = 60 }
            ],
            GpuPoints =
            [
                new FanControlPoint { TempC = 50, BoostPercent = 15 },
                new FanControlPoint { TempC = 70, BoostPercent = 55 }
            ]
        };

        var follower = new FanCurveFollower();
        Assert.AreEqual((0, 0, 0), follower.EvaluateProfile(49, 49, profile, nowMs: 1000));
        Assert.AreEqual((20, 15, 1), follower.EvaluateProfile(50, 50, profile, nowMs: 2000));
        Assert.AreEqual((20, 15, 1), follower.EvaluateProfile(50, 50, profile, nowMs: 3000));
        Assert.AreEqual((60, 55, 2), follower.EvaluateProfile(70, 70, profile, nowMs: 4000));
        Assert.AreEqual((60, 55, 2), follower.EvaluateProfile(70, 70, profile, nowMs: 5000));
        Assert.AreEqual((20, 15, 1), follower.EvaluateProfile(69, 69, profile, nowMs: 6000));
        Assert.AreEqual((20, 15, 1), follower.EvaluateProfile(50, 50, profile, nowMs: 7000));
        Assert.AreEqual((0, 0, 0), follower.EvaluateProfile(49, 49, profile, nowMs: 8000));
    }
}
