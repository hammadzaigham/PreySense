using System.Collections.Generic;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class ZgrjSoftwareFanControllerTests
{
    private sealed class FakeZgrjTransport : IZgrjFanTableTransport
    {
        public bool AutoModeResult { get; set; } = true;
        public bool ApplyResult { get; set; } = true;
        public bool RestoreResult { get; set; } = true;
        public int EnsureAutoCalls { get; private set; }
        public int ApplyCalls { get; private set; }
        public int RestoreCalls { get; private set; }
        public byte? LastAppliedMode { get; private set; }
        public IReadOnlyList<CompassFanStage>? LastAppliedStages { get; private set; }
        public byte? LastRestoredMode { get; private set; }

        public bool EnsureAutoFanMode()
        {
            EnsureAutoCalls++;
            return AutoModeResult;
        }

        public bool TryApplyStageTargets(byte wmiMode, IReadOnlyList<CompassFanStage> stages, out string detail)
        {
            ApplyCalls++;
            LastAppliedMode = wmiMode;
            LastAppliedStages = stages;
            detail = ApplyResult ? "Applied" : "Simulated apply failure";
            return ApplyResult;
        }

        public bool TryRestoreFactoryTable(byte wmiMode, out string detail)
        {
            RestoreCalls++;
            LastRestoredMode = wmiMode;
            detail = RestoreResult ? "Restored" : "Simulated restore failure";
            return RestoreResult;
        }
    }

    private static FanCurveProfile CreateLinearAbsoluteProfile() => new()
    {
        ControlMode = FanControlMode.Custom,
        CustomMethod = CustomFanControlMethod.Software,
        InterpolationMode = FanCurveInterpolationMode.Linear,
        HysteresisCelsius = 3,
        DecreaseDelaySeconds = 0,
        LeadInCpuBoostPercent = 0,
        LeadInGpuBoostPercent = 0,
        CpuPoints =
        [
            new() { TempC = 50, TargetRpm = 2000 },
            new() { TempC = 70, TargetRpm = 3000 },
            new() { TempC = 90, TargetRpm = 5000 }
        ],
        GpuPoints =
        [
            new() { TempC = 50, TargetRpm = 1750 },
            new() { TempC = 80, TargetRpm = 4750 }
        ]
    };

    [TestMethod]
    public void CapabilitiesExposeVerifiedBoundsAndBlockUnverifiedZeroRpm()
    {
        var caps = FanHardwareCapabilities.Phn1671Ec105;
        Assert.IsTrue(caps.AbsoluteRpmSupported);
        Assert.IsTrue(caps.BelowFactorySupported);
        Assert.IsFalse(caps.ZeroRpmSupported);
        Assert.IsFalse(caps.DirectEcBoostSupported);
        Assert.IsFalse(caps.HybridAbsoluteSoftwareSupported);
        Assert.IsTrue(caps.NativeTableSoftwareSupported);
        Assert.IsTrue(caps.FirmwareTableSupported);
        Assert.IsTrue(caps.HasCompleteCustomControlAuthority);
        Assert.AreEqual(1750, caps.SelectableMinRpm(gpu: false));
        Assert.AreEqual(1750, caps.SelectableMinRpm(gpu: true));
        Assert.AreEqual(6436, caps.SelectableMaxRpm(gpu: false));
        Assert.AreEqual(6100, caps.SelectableMaxRpm(gpu: true));
    }

    [TestMethod]
    public void EvaluateAbsoluteRpmProfileInterpolatesIndependentlyAndRespectsHysteresisAndDelay()
    {
        var follower = new FanCurveFollower();
        var profile = CreateLinearAbsoluteProfile();
        profile.DecreaseDelaySeconds = 5;

        // 60C CPU is halfway between 50C (2000) and 70C (3000) -> 2500 RPM.
        // 65C GPU is halfway between 50C (1750) and 80C (4750) -> 3250 RPM.
        var (cpu1, gpu1, _) = follower.EvaluateAbsoluteRpmProfile(
            60, 65, profile, 1750, 6050, 1750, 6100, nowMs: 1000);
        Assert.AreEqual(2500, cpu1);
        Assert.AreEqual(3250, gpu1);

        // Drop 2C (within 3C hysteresis): effective temps stay 60C / 65C.
        var (cpu2, gpu2, _) = follower.EvaluateAbsoluteRpmProfile(
            58, 63, profile, 1750, 6050, 1750, 6100, nowMs: 2000);
        Assert.AreEqual(2500, cpu2);
        Assert.AreEqual(3250, gpu2);

        // Drop to 50C (clears hysteresis), but decrease delay (5s) holds previous RPM until elapsed.
        var (cpu3, gpu3, _) = follower.EvaluateAbsoluteRpmProfile(
            50, 50, profile, 1750, 6050, 1750, 6100, nowMs: 3000);
        Assert.AreEqual(2500, cpu3);
        Assert.AreEqual(3250, gpu3);

        // After 5s delay elapses, RPM drops to 2000 / 1750.
        var (cpu4, gpu4, _) = follower.EvaluateAbsoluteRpmProfile(
            50, 50, profile, 1750, 6050, 1750, 6100, nowMs: 8500);
        Assert.AreEqual(2000, cpu4);
        Assert.AreEqual(1750, gpu4);
    }

    [TestMethod]
    public void BuildUniformTargetStagesPreservesFactoryThresholdsAndUpdatesAllElevenStages()
    {
        var factoryPerf = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(0x04)];
        var stages = ZgrjSoftwareFanController.BuildUniformTargetStages(
            wmiMode: 0x04,
            cpuTargetRpm: 2300,
            gpuTargetRpm: 2800,
            minCpuRpm: 1750,
            maxCpuRpm: 6436,
            minGpuRpm: 1750,
            maxGpuRpm: 6100);

        Assert.HasCount(CompassFanReference.StageCount, stages);
        for (int i = 0; i < stages.Count; i++)
        {
            Assert.AreEqual(factoryPerf[i].Index, stages[i].Index);
            Assert.AreEqual(factoryPerf[i].TransitionCounter, stages[i].TransitionCounter);
            Assert.AreEqual(factoryPerf[i].CpuRise, stages[i].CpuRise);
            Assert.AreEqual(factoryPerf[i].CpuFall, stages[i].CpuFall);
            Assert.AreEqual(factoryPerf[i].GpuRise, stages[i].GpuRise);
            Assert.AreEqual(factoryPerf[i].GpuFall, stages[i].GpuFall);
            Assert.AreEqual(2300, stages[i].CpuTargetRpm);
            Assert.AreEqual(2800, stages[i].GpuTargetRpm);
        }

        byte[] compiled = CompassFanTableCompiler.Compile(stages);
        Assert.HasCount(CompassFanReference.TableSizeBytes, compiled);
        var decoded = CompassFanReference.DecodeTable(compiled);
        Assert.HasCount(CompassFanReference.StageCount, decoded);
        Assert.AreEqual(2300, decoded[0].CpuTargetRpm);
        Assert.AreEqual(2800, decoded[10].GpuTargetRpm);
    }

    [TestMethod]
    public void ApplyCurveTickWritesSeparateRpmTargetsAtSharedCurvePosition()
    {
        var transport = new FakeZgrjTransport();
        var controller = new ZgrjSoftwareFanController(transport);
        var caps = FanHardwareCapabilities.Phn1671Ec105;
        var profile = CreateLinearAbsoluteProfile();
        profile.SoftwareCoolingPoints =
        [
            new() { CpuTempC = 40, GpuTempC = 30, CpuTargetRpm = 2600, GpuTargetRpm = 2500 },
            new() { CpuTempC = 80, GpuTempC = 70, CpuTargetRpm = 4600, GpuTargetRpm = 5500 }
        ];

        var result = controller.ApplyCurveTick(1, 45, 50, profile, new FanCurveFollower(), caps, nowMs: 1000);

        Assert.IsTrue(result.Succeeded);
        Assert.IsTrue(result.WroteHardware);
        Assert.AreEqual(3600, result.CpuTargetRpm);
        Assert.AreEqual(4000, result.GpuTargetRpm);
        Assert.IsTrue(transport.LastAppliedStages!.All(stage =>
            stage.CpuTargetRpm == 3600 && stage.GpuTargetRpm == 4000));
    }

    [TestMethod]
    public void GracePreservesBothAppliedRpmTargetsUntilTelemetryReturns()
    {
        var transport = new FakeZgrjTransport();
        var controller = new ZgrjSoftwareFanController(transport);
        var profile = CreateLinearAbsoluteProfile();
        var follower = new FanCurveFollower();
        var caps = FanHardwareCapabilities.Phn1671Ec105;

        var hot = controller.ApplyCurveTick(1, 80, 75, profile, follower, caps, nowMs: 1000);
        Assert.IsTrue(hot.WroteHardware);

        var grace = controller.ApplyCurveTick(1, 55, 55, profile, follower, caps, nowMs: 2000,
            preserveCoolingDemand: true);
        Assert.IsFalse(grace.WroteHardware);
        Assert.AreEqual(hot.CpuTargetRpm, grace.CpuTargetRpm);
        Assert.AreEqual(hot.GpuTargetRpm, grace.GpuTargetRpm);

        var recovered = controller.ApplyCurveTick(1, 55, 55, profile, follower, caps, nowMs: 3000);
        Assert.IsTrue(recovered.WroteHardware);
        Assert.IsLessThan(hot.CpuTargetRpm, recovered.CpuTargetRpm);
        Assert.IsLessThan(hot.GpuTargetRpm, recovered.GpuTargetRpm);
    }

    [TestMethod]
    public void ApplyCurveTickCoalescesUnchangedTargetsAndTracksOwnershipTransitions()
    {
        var transport = new FakeZgrjTransport();
        var controller = new ZgrjSoftwareFanController(transport);
        var follower = new FanCurveFollower();
        var profile = CreateLinearAbsoluteProfile();
        var caps = FanHardwareCapabilities.Phn1671Ec105;

        // First tick writes hardware in Auto mode.
        var r1 = controller.ApplyCurveTick(0x04, 60, 65, profile, follower, caps, nowMs: 1000);
        Assert.IsTrue(r1.Succeeded);
        Assert.IsTrue(r1.WroteHardware);
        Assert.AreEqual(1, transport.EnsureAutoCalls);
        Assert.AreEqual(1, transport.ApplyCalls);
        Assert.IsTrue(controller.IsTableOwned);
        Assert.AreEqual((byte)0x04, controller.OwnedMode);

        // Identical effective target skips EC write.
        var r2 = controller.ApplyCurveTick(0x04, 60, 65, profile, follower, caps, nowMs: 2000);
        Assert.IsTrue(r2.Succeeded);
        Assert.IsFalse(r2.WroteHardware);
        Assert.AreEqual(1, transport.ApplyCalls);

        // Mode change invalidates stale ownership without restoring old mode's table.
        controller.OnModeChanged(0x01);
        Assert.IsFalse(controller.IsTableOwned);
        Assert.AreEqual(0, transport.RestoreCalls);

        // Re-apply in Balanced (0x01) writes once, then suspend restores factory table.
        var r3 = controller.ApplyCurveTick(0x01, 60, 65, profile, follower, caps, nowMs: 3000);
        Assert.IsTrue(r3.Succeeded);
        Assert.IsTrue(r3.WroteHardware);
        Assert.IsTrue(controller.OnSuspend(0x01, out _));
        Assert.AreEqual(1, transport.RestoreCalls);
        Assert.AreEqual((byte)0x01, transport.LastRestoredMode);
        Assert.IsFalse(controller.IsTableOwned);

        // Resume clears cached state so next tick re-applies cleanly.
        controller.OnResume();
        var r4 = controller.ApplyCurveTick(0x01, 60, 65, profile, follower, caps, nowMs: 4000);
        Assert.IsTrue(r4.Succeeded);
        Assert.IsTrue(r4.WroteHardware);
        Assert.AreEqual(3, transport.ApplyCalls);

        // Entering Firmware Custom clears Software Custom ownership without double-restoring.
        controller.OnEnteredFirmwareCustom();
        Assert.IsFalse(controller.IsTableOwned);
        Assert.AreEqual(1, transport.RestoreCalls);
    }

    [TestMethod]
    public void ApplyCurveTickDoesNotClaimOwnershipWhenHardwareWriteFails()
    {
        var transport = new FakeZgrjTransport { ApplyResult = false };
        var controller = new ZgrjSoftwareFanController(transport);
        var follower = new FanCurveFollower();
        var profile = CreateLinearAbsoluteProfile();
        var caps = FanHardwareCapabilities.Phn1671Ec105;

        var res = controller.ApplyCurveTick(0x04, 70, 70, profile, follower, caps, nowMs: 1000);
        Assert.IsFalse(res.Succeeded);
        Assert.IsFalse(res.WroteHardware);
        Assert.IsFalse(controller.IsTableOwned);
    }

    [TestMethod]
    public void CreateDefaultPointsProducesOnePointPerStageForPhn16s71AndZgrj()
    {
        var phn16sBal = FactoryFanReference.GetTable(0x01, 0);
        var phn16sProfile = FanCurveProfile.CreateDefault(0x01, phn16sBal, FanHardwareCapabilities.Phn16s71Ec108);
        CollectionAssert.AreEqual(
            new[] { 55, 65, 72, 78, 84, 89 },
            phn16sProfile.CpuPoints.Select(p => p.TempC).ToArray());
        CollectionAssert.AreEqual(
            new[] { 0, 1800, 1970, 2350, 2550, 3600 },
            phn16sProfile.CpuPoints.Select(p => p.TargetRpm!.Value).ToArray());
        CollectionAssert.AreEqual(
            new[] { 49, 56, 62, 68, 73, 77 },
            phn16sProfile.GpuPoints.Select(p => p.TempC).ToArray());
        CollectionAssert.AreEqual(
            new[] { 0, 1850, 1980, 2350, 2550, 3600 },
            phn16sProfile.GpuPoints.Select(p => p.TargetRpm!.Value).ToArray());

        // ZGRJ respects MinContinuousCpuRpm/GpuRpm = 1750 (ZeroRpmSupported = false) across all modes.
        var phn1671Identity = new FanReferenceIdentity("Predator PHN16-71", "V1.20", "1.05");
        var zgrjResolver = FanReferenceResolver.Resolve(phn1671Identity);
        foreach (byte mode in new byte[] { 0x00, 0x01, 0x04, 0x05, 0x06 })
        {
            var zgrjTable = zgrjResolver.GetTable(mode);
            var zgrjDefault = FanCurveProfile.CreateDefault(mode, zgrjTable, FanHardwareCapabilities.Phn1671Ec105);
            Assert.IsNotEmpty(zgrjDefault.CpuPoints);
            Assert.IsNotEmpty(zgrjDefault.GpuPoints);
            Assert.IsTrue(zgrjDefault.CpuPoints.All(p => p.TargetRpm is >= 1750 and <= 6436));
            Assert.IsTrue(zgrjDefault.GpuPoints.All(p => p.TargetRpm is >= 1750 and <= 6100));
        }
    }
}
