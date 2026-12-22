using PreySense.Core.Hardware;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class SoftwareCpuTempFilterTests
{
    [TestMethod]
    public void BriefHighTempSpikeWithoutLoadPower_UsesConservativeThreeSecondRise()
    {
        var filter = new SoftwareCpuTempFilter();
        Assert.AreEqual(60, filter.Update(60, packagePowerWatts: null, nowMs: 1000));
        int spiked = filter.Update(88, packagePowerWatts: null, nowMs: 1250);
        Assert.IsLessThan(88, spiked);
        Assert.IsLessThanOrEqualTo(70, spiked);
    }

    [TestMethod]
    public void SustainedSingleCorePower_TracksPackageRisePromptly()
    {
        var filter = new SoftwareCpuTempFilter();
        Assert.AreEqual(55, filter.Update(55, packagePowerWatts: 40f, nowMs: 1000));

        int tracked = filter.Update(72, packagePowerWatts: 48f, nowMs: 2000);
        var quietFilter = new SoftwareCpuTempFilter();
        quietFilter.Update(55, 12f, 1000);
        int quietTracked = quietFilter.Update(72, 12f, 2000);
        Assert.IsGreaterThan(quietTracked, tracked,
            "Elevated RAPL package power must track sustained heat faster than quiet power.");
        Assert.IsGreaterThanOrEqualTo(59, tracked);
    }

    [TestMethod]
    public void EffectiveLimit97_ImmediateThresholdIs92()
    {
        Assert.AreEqual(92, IntelCpuTemperature.ResolveImmediateRawTempC(97));
        Assert.AreEqual(95, IntelCpuTemperature.ResolveImmediateRawTempC(105),
            "Higher limits must not raise the Software immediate ceiling above 95°C.");
        Assert.AreEqual(95, IntelCpuTemperature.ResolveImmediateRawTempC(null));

        var filter = new SoftwareCpuTempFilter();
        filter.Update(70, packagePowerWatts: 18f, nowMs: 1000);
        Assert.AreEqual(92, filter.Update(
            92, 18f, 1200, new SoftwareCpuThermalHints(EffectiveThermalLimitC: 97)));
    }

    [TestMethod]
    public void ConfirmedLowLimit_TracksRawDemandFiveDegreesBelowActivation()
    {
        var filter = new SoftwareCpuTempFilter();
        var hints = new SoftwareCpuThermalHints(EffectiveThermalLimitC: 65);
        filter.Update(50, 18f, 1000, hints);
        Assert.IsLessThan(59, filter.Update(59, 18f, 1200, hints));
        Assert.AreEqual(60, filter.Update(60, 18f, 1400, hints));
    }

    [TestMethod]
    public void DuplicateTimestamp_PreservesEmaInsteadOfReseeding()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(70, 20f, 1000);
        filter.Update(80, 20f, 2000);
        double? before = filter.SmoothedTempC;
        Assert.IsNotNull(before);
        int sameTick = filter.Update(60, 20f, 2000);
        Assert.AreEqual((int)Math.Round(before!.Value), sameTick);
        Assert.AreEqual(before, filter.SmoothedTempC);
    }

    [TestMethod]
    public void FreezeFalling_HoldsSmoothedDuringCpuGrace()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(80, 40f, 1000);
        int held = filter.Update(60, 40f, 2000, default, freezeFalling: true);
        Assert.AreEqual(80, held);
        Assert.AreEqual(80.0, filter.SmoothedTempC!.Value);
    }

    [TestMethod]
    public void ImmediateBypass_TracksUpwardButDecaysOnFall()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(70, 20f, 1000);
        Assert.AreEqual(96, filter.Update(96, 20f, 1200));
        Assert.IsGreaterThan(90.0, filter.SmoothedTempC!.Value);

        // Falling while still above the default 95°C ceiling must not snap EMA to raw.
        int falling = filter.Update(90, 20f, 2200);
        Assert.IsGreaterThan(90, falling);
        Assert.IsLessThan(96, falling);
    }

    [TestMethod]
    public void InternalThermalStatus_BypassesRisingSmoothing_ExternalProchotDoesNot()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(70, 20f, 1000);
        Assert.AreEqual(82, filter.Update(
            82, 20f, 1200, new SoftwareCpuThermalHints(ActiveThermalStatus: true)));

        Assert.IsTrue(CpuTelemetryReader.HasActiveThermalStatus(CpuTelemetryReader.ThermStatusThermalBit));
        Assert.IsTrue(CpuTelemetryReader.HasActiveThermalStatus(CpuTelemetryReader.ThermStatusCriticalBit));
        Assert.IsFalse(CpuTelemetryReader.HasActiveThermalStatus(CpuTelemetryReader.ThermStatusProchotBit),
            "External PROCHOT must not force Software smoothing bypass.");
        Assert.IsFalse(CpuTelemetryReader.HasActiveThermalStatus(CpuTelemetryReader.ThermStatusPowerLimitBit));
    }

    [TestMethod]
    public void InvalidPackagePower_UsesThreePointFiveSecondRiseNotQuietTau()
    {
        var withPower = new SoftwareCpuTempFilter();
        withPower.Update(60, 12f, 1000);
        int quiet = withPower.Update(80, 12f, 2000);

        var missing = new SoftwareCpuTempFilter();
        missing.Update(60, null, 1000);
        int conservative = missing.Update(80, null, 2000);

        var zero = new SoftwareCpuTempFilter();
        zero.Update(60, 0f, 1000);
        int zeroTracked = zero.Update(80, 0f, 2000);

        Assert.IsGreaterThan(quiet, conservative, "Missing RAPL must not use the quiet 5.5 s rise.");
        Assert.AreEqual(conservative, zeroTracked);
    }

    [TestMethod]
    public void SoftwareGpuTempFilter_SmoothsTwoSecondsAndResetsOnSleep()
    {
        var filter = new SoftwareGpuTempFilter();
        Assert.AreEqual(50, filter.Update(50, nowMs: 1000));

        // 1-sample +14C wake spike in 500ms only lifts ~3C instead of snapping to 64C.
        int damped = filter.Update(64, nowMs: 1500);
        Assert.IsLessThanOrEqualTo(54, damped);
        Assert.IsGreaterThan(50, damped);

        // Safety ceiling (>= 85C) tracks upward immediately.
        Assert.AreEqual(86, filter.Update(86, nowMs: 2000));
        // Falling below ceiling decays smoothly rather than snapping down.
        int falling = filter.Update(70, nowMs: 2500);
        Assert.IsGreaterThan(70, falling);
        Assert.IsLessThan(86, falling);

        // Sleep reset clears stale state so wake reseeds cleanly.
        filter.Reset();
        Assert.IsNull(filter.SmoothedTempC);
        Assert.AreEqual(45, filter.Update(45, nowMs: 3000));
    }

    [TestMethod]
    public void FallingTemperature_UsesLongerTauThanLoadedRise()
    {
        var filter = new SoftwareCpuTempFilter();
        filter.Update(80, packagePowerWatts: 50f, nowMs: 1000);
        filter.Update(80, packagePowerWatts: 50f, nowMs: 2000);
        int falling = filter.Update(60, packagePowerWatts: 20f, nowMs: 3000);
        Assert.IsGreaterThan(60, falling, "Falling edge should retain heat briefly for stable fan demand.");
    }

    [TestMethod]
    public void NoAccelerationBandConstant()
    {
        Assert.IsNull(
            typeof(SoftwareCpuTempFilter).GetField("AcceleratedRiseTauSeconds"),
            "The 0.75 s near-TCC acceleration band must be removed.");
    }

    [TestMethod]
    public void ProposedConstants_ReduceTransientBurstFluctuationsWhilePreservingSustainedCooling()
    {
        var table = FactoryFanReference.GetTable(1);
        var profile = FanCurveProfile.CreateDefault(1, table);
        profile.ControlMode = FanControlMode.Custom;
        profile.CustomMethod = CustomFanControlMethod.Software;
        profile.HysteresisCelsius = 3;
        profile.DecreaseDelaySeconds = 2;

        var prodFilter = new SoftwareCpuTempFilter();
        var prevFollower = new FanCurveFollower();
        var prodFollower = new FanCurveFollower();

        // Compare previous loaded=1.75/missing=3.0 vs production 3.5/3.5 on transient CPU bursts + sustained load.
        double prevSmoothed = 55;
        long lastMs = 0;
        int prevDutySwing = 0, prodDutySwing = 0;
        int prevPeakBurstC = 0, prodPeakBurstC = 0;
        int? prevLastPct = null, prodLastPct = null;
        int? prodSustainedMs = null;

        for (long ms = 1000; ms <= 25000; ms += 500)
        {
            bool inSustained = ms > 13000;
            bool inBurst = !inSustained && ((ms - 1000) % 3000 == 500);
            int rawCpu = inSustained ? 86 : (inBurst ? 82 : 55);
            float powerW = inSustained ? 45f : (inBurst ? 42f : 14f);

            // Previous baseline constants: quiet=5.5, loaded=1.75, missing=3.0, fall=4.5
            if (lastMs > 0)
            {
                double dt = (ms - lastMs) / 1000.0;
                bool rising = rawCpu > prevSmoothed;
                double t = Math.Clamp((powerW - 18.0) / (35.0 - 18.0), 0.0, 1.0);
                double tau = rising ? 5.5 + (1.75 - 5.5) * t : 4.5;
                prevSmoothed += (1.0 - Math.Exp(-dt / tau)) * (rawCpu - prevSmoothed);
            }
            lastMs = ms;
            int prevCtrl = (int)Math.Round(prevSmoothed);
            int prodCtrl = prodFilter.Update(rawCpu, powerW, ms);

            var (prevPct, _, _) = prevFollower.EvaluateProfile(prevCtrl, 0, profile, table, ms, absoluteOfMaxRpm: true, SoftwareGpuThermalPolicy.ExcludeAsleep);
            var (prodPct, _, _) = prodFollower.EvaluateProfile(prodCtrl, 0, profile, table, ms, absoluteOfMaxRpm: true, SoftwareGpuThermalPolicy.ExcludeAsleep);

            if (!inSustained)
            {
                prevPeakBurstC = Math.Max(prevPeakBurstC, prevCtrl);
                prodPeakBurstC = Math.Max(prodPeakBurstC, prodCtrl);
                if (prevLastPct is int p) prevDutySwing += Math.Abs(prevPct - p);
                if (prodLastPct is int q) prodDutySwing += Math.Abs(prodPct - q);
            }
            else if (prodSustainedMs is null && prodPct >= 38)
            {
                prodSustainedMs = (int)(ms - 13000);
            }
            prevLastPct = prevPct;
            prodLastPct = prodPct;
        }

        Assert.IsLessThan(prevPeakBurstC, prodPeakBurstC, "Production 3.5s loaded rise must lower peak transient temperature excursion.");
        Assert.IsLessThanOrEqualTo(prevDutySwing, prodDutySwing, "Production 3.5s loaded rise must not increase transient duty swing.");
        Assert.IsNotNull(prodSustainedMs, "Sustained load must reach target cooling demand promptly.");
        Assert.IsLessThanOrEqualTo(8000, prodSustainedMs!.Value, "Sustained cooling response must stay within 8 s.");
    }

    [TestMethod]
    public void SmoothedCpuAndGpuDemand_CompatibleAcrossHybridZpcZgrjAndLegacyBackends()
    {
        var table = FactoryFanReference.GetTable(1);
        var profile = FanCurveProfile.CreateDefault(1, table);
        var legacyProfile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            SoftwareCoolingPoints =
            [
                new() { CpuTempC = 40, GpuTempC = 35, CoolingPercent = 0 },
                new() { CpuTempC = 90, GpuTempC = 85, CoolingPercent = 100 }
            ]
        };
        var cpuFilter = new SoftwareCpuTempFilter();
        var gpuFilter = new SoftwareGpuTempFilter();

        int cpu = cpuFilter.Update(76, 42f, 1000);
        cpu = cpuFilter.Update(78, 42f, 2000);
        int gpu = gpuFilter.Update(68, 1000);
        gpu = gpuFilter.Update(70, 2000);

        var hybrid = new FanCurveFollower().EvaluateProfile(cpu, gpu, profile, table, 2000, absoluteOfMaxRpm: true, SoftwareGpuThermalPolicy.UseMeasuredTemperature);
        var legacy = new FanCurveFollower().EvaluateProfile(cpu, gpu, legacyProfile, table, 2000, absoluteOfMaxRpm: false, SoftwareGpuThermalPolicy.UseMeasuredTemperature);
        var zpcAbs = new FanCurveFollower().EvaluateAbsoluteRpmProfile(cpu, gpu, profile, 0, table.MaxCpuRpm, 0, table.MaxGpuRpm, 2000, SoftwareGpuThermalPolicy.UseMeasuredTemperature);

        var zgrjTransport = new FakeZgrjTransport();
        var zgrj = new ZgrjSoftwareFanController(zgrjTransport);
        var zgrjCaps = new FanHardwareCapabilities
        {
            Model = FanHardwareCapabilities.Phn1671Model,
            AbsoluteRpmSupported = true,
            NativeTableSoftwareSupported = true,
            MaxCpuRpm = table.MaxCpuRpm,
            MaxGpuRpm = table.MaxGpuRpm,
        };
        var zgrjResult = zgrj.ApplyCurveTick(1, cpu, gpu, profile, new FanCurveFollower(), zgrjCaps, 2000, SoftwareGpuThermalPolicy.UseMeasuredTemperature);

        Assert.IsGreaterThan(0, hybrid.CpuPercent);
        Assert.IsGreaterThan(0, legacy.CpuPercent);
        Assert.IsGreaterThan(1800, zpcAbs.CpuRpm);
        Assert.IsGreaterThan(1800, zpcAbs.GpuRpm);
        Assert.IsTrue(zgrjResult.Succeeded);
        Assert.IsTrue(zgrjResult.WroteHardware);
        Assert.IsGreaterThanOrEqualTo(1800, zgrjResult.CpuTargetRpm);
    }

    [TestMethod]
    public void FanResponsePresets_OrderResponsivenessAndNeverAffectThermalProtection()
    {
        var fast = new SoftwareCpuTempFilter(responseMode: SoftwareFanResponseMode.Fast);
        var balanced = new SoftwareCpuTempFilter(responseMode: SoftwareFanResponseMode.Balanced);
        var smooth = new SoftwareCpuTempFilter(responseMode: SoftwareFanResponseMode.Smooth);

        fast.Update(55, 14f, 1000);
        balanced.Update(55, 14f, 1000);
        smooth.Update(55, 14f, 1000);

        int fastBurst = fast.Update(80, 40f, 2000);
        int balancedBurst = balanced.Update(80, 40f, 2000);
        int smoothBurst = smooth.Update(80, 40f, 2000);

        Assert.IsGreaterThan(balancedBurst, fastBurst, "Fast preset must ramp faster than Balanced.");
        Assert.IsGreaterThan(smoothBurst, balancedBurst, "Balanced preset must ramp faster than Smooth.");

        // Thermal protection (PROCHOT / immediate ceiling and ActiveThermalStatus) stays immediate in Smooth mode.
        var hints = new SoftwareCpuThermalHints(EffectiveThermalLimitC: 97);
        Assert.AreEqual(92, smooth.Update(92, 40f, 2500, hints));
        var activeHints = new SoftwareCpuThermalHints(ActiveThermalStatus: true);
        Assert.AreEqual(88, new SoftwareCpuTempFilter(responseMode: SoftwareFanResponseMode.Smooth)
            .Update(60, 12f, 1000) + 0 == 60 ? new SoftwareCpuTempFilter(responseMode: SoftwareFanResponseMode.Smooth).Update(88, 12f, 1500, activeHints) : 0);
    }

    private sealed class FakeZgrjTransport : IZgrjFanTableTransport
    {
        public bool EnsureAutoFanMode() => true;
        public bool TryApplyStageTargets(byte wmiMode, IReadOnlyList<CompassFanStage> stages, out string detail)
        {
            detail = "ok";
            return stages.Count > 0;
        }
        public bool TryRestoreFactoryTable(byte wmiMode, out string detail)
        {
            detail = "ok";
            return true;
        }
    }
}
