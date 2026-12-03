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
        Assert.AreEqual(FanVariantSource.AssumedDefaultVariant0, phn.VariantSource);
        Assert.IsTrue(phn.IsVariantAssumed);
        Assert.AreEqual(6800, phn.FirmwareMaxCpuRpm);
        Assert.AreEqual(6400, phn.FirmwareMaxGpuRpm);

        // Unknown or different EC version on PHN16S-71 must NOT be treated as verified EC 1.08
        var phnUnknownEc = FanReferenceResolver.Resolve(new FanReferenceIdentity("Predator PHN16S-71", "V1.28", null));
        Assert.IsFalse(phnUnknownEc.HasVerifiedReference);
        Assert.IsNull(phnUnknownEc.TryGetTable(1));

        var phnOtherEc = FanReferenceResolver.Resolve(new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.09"));
        Assert.IsFalse(phnOtherEc.HasVerifiedReference);
        Assert.IsNull(phnOtherEc.TryGetTable(1));

        var phnVariant1 = FanReferenceResolver.Resolve(
            new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08"),
            measuredCpuMaxRpm: 4850,
            measuredGpuMaxRpm: 4900);
        Assert.IsTrue(phnVariant1.HasVerifiedReference);
        Assert.AreEqual(1, phnVariant1.VariantBit);
        Assert.AreEqual(FanVariantSource.InferredFromMeasuredMaxRpm, phnVariant1.VariantSource);
        Assert.IsFalse(phnVariant1.IsVariantAssumed);
        Assert.AreEqual(4850, phnVariant1.FirmwareMaxCpuRpm);
        Assert.AreEqual(4900, phnVariant1.FirmwareMaxGpuRpm);

        // Ambiguous or conflicting measurements must fall back to AssumedDefaultVariant0, not claim detection
        var ambiguous = FanReferenceResolver.Resolve(
            new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08"),
            measuredCpuMaxRpm: 5800,
            measuredGpuMaxRpm: 5600);
        Assert.AreEqual(0, ambiguous.VariantBit);
        Assert.AreEqual(FanVariantSource.AssumedDefaultVariant0, ambiguous.VariantSource);
        Assert.IsTrue(ambiguous.IsVariantAssumed);

        var conflicting = FanReferenceResolver.Resolve(
            new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08"),
            measuredCpuMaxRpm: 6800,
            measuredGpuMaxRpm: 4900);
        Assert.AreEqual(0, conflicting.VariantBit);
        Assert.AreEqual(FanVariantSource.AssumedDefaultVariant0, conflicting.VariantSource);

        // Direct EC XRAM selector takes priority over assumed default and calibration inference
        var direct = FanReferenceResolver.Resolve(
            new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08"),
            measuredCpuMaxRpm: null,
            measuredGpuMaxRpm: null,
            directEcVariantBit: 1,
            directEcDetail: "ITE EC2I 0x2E/0x2F (ChipID=0x5570) XRAM[0x054E]=0x01");
        Assert.IsTrue(direct.HasVerifiedReference);
        Assert.AreEqual(1, direct.VariantBit);
        Assert.AreEqual(FanVariantSource.DirectEcXramSelector, direct.VariantSource);
        Assert.IsFalse(direct.IsVariantAssumed);
        Assert.AreEqual(4850, direct.FirmwareMaxCpuRpm);
        Assert.AreEqual(4900, direct.FirmwareMaxGpuRpm);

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
            Assert.AreEqual(30, cfg.Fans.Balanced.Stages![0].CpuBoostPercent);
            Assert.AreEqual(40, cfg.Fans.Balanced.Stages![0].GpuBoostPercent);
            Assert.AreEqual(70, cfg.Fans.Balanced.Stages![1].CpuBoostPercent);
            Assert.AreEqual(80, cfg.Fans.Balanced.Stages![1].GpuBoostPercent);

            using var saved = System.Text.Json.JsonDocument.Parse(File.ReadAllText(path));
            var fansJson = saved.RootElement.GetProperty("Fans");
            Assert.IsFalse(fansJson.TryGetProperty("UseSlider", out _));
            Assert.IsFalse(fansJson.TryGetProperty("CpuMaxRpm", out _));
            Assert.IsFalse(fansJson.TryGetProperty("GpuMaxRpm", out _));
            var balancedJson = fansJson.GetProperty("Balanced");
            Assert.IsFalse(balancedJson.TryGetProperty("UseSlider", out _));
            Assert.IsFalse(balancedJson.TryGetProperty("ManualCpuDutyPercent", out _));
            Assert.IsFalse(balancedJson.TryGetProperty("ManualCpuBoostPercent", out _));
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
    public async Task CoolBoost_And_ExtendedDiagnostics_ReflectSupportedHardware()
    {
        var mock = new PreySense.Core.Services.MockHardwareService
        {
            CoolBoostSupported = true,
            CoolBoostState = true,
            FanReferenceIdentity = new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08")
        };
        using var vm = new PreySense.Frontend.ViewModels.MainViewModel(mock);
        // Getters must not perform synchronous WMI probes before async discovery runs
        Assert.IsFalse(vm.IsCoolBoostSupported);

        await vm.EnsureFanCapabilitiesProbedAsync();
        Assert.IsTrue(vm.IsCoolBoostSupported);
        Assert.IsTrue(vm.CoolBoostEnabled);

        var diag = vm.GetFanControlDiagnostics();
        Assert.AreEqual(FanControlBackend.FactoryReferenceHeadroom, diag.Backend);
        Assert.IsTrue(diag.RpmEditorAvailable);
        Assert.IsTrue(diag.CoolBoostSupported);
        Assert.IsTrue(diag.CoolBoostEnabled.GetValueOrDefault());
        Assert.IsFalse(diag.NativeFanTableSupported);
        Assert.AreEqual(6800, diag.FirmwareMaxCpuRpm);
        Assert.AreEqual(6400, diag.FirmwareMaxGpuRpm);
    }

    [TestMethod]
    public void EvaluateContinuous_ResetCurveAlwaysRequestsZeroBoost_AndRespectsLeadIn()
    {
        var table = FactoryFanReference.GetTable(1, variantBit: 0);
        var resetStages = FanCurveProfile.DefaultRequestStages(1);
        var follower = new FanCurveFollower();

        foreach (int temp in new[] { 35, 50, 56, 60, 65, 70, 75, 80, 89, 95, 110 })
        {
            var (cpu, gpu, _) = follower.EvaluateContinuous(temp, temp, resetStages, table);
            Assert.AreEqual(0, cpu, $"Reset curve must send 0% CPU boost at {temp}°C.");
            Assert.AreEqual(0, gpu, $"Reset curve must send 0% GPU boost at {temp}°C.");
        }

        // Custom curve with 40% at first point (56°C) must still respect 0% lead-in below 56°C
        var custom = FanCurveProfile.DefaultRequestStages(1);
        custom[1].CpuBoostPercent = 40;
        var lowFollower = new FanCurveFollower();
        var (lowCpu, _, lowStage) = lowFollower.EvaluateContinuous(45, 40, custom, table);
        Assert.AreEqual(0, lowStage);
        Assert.AreEqual(0, lowCpu);
    }

    [TestMethod]
    public void EvaluateContinuous_UsesActualTempForFactoryBaseline_WhileHoldingEffectiveTempForHysteresis()
    {
        var table = FactoryFanReference.GetTable(1, variantBit: 0);
        var stages = FanCurveProfile.DefaultRequestStages(1);
        // Balanced CPU: stage 1 rise = 65°C (1970 RPM), stage 2 rise = 72°C (2350 RPM)
        stages[1].CpuBoostPercent = 20;
        stages[2].CpuBoostPercent = 60;
        stages[3].CpuBoostPercent = 60;

        var follower = new FanCurveFollower();
        // Rise to 66°C (effective = 66, actual = 66 -> factory baseline 1970)
        var (boostAt66, _, _) = follower.EvaluateContinuous(66, 40, stages, table);
        // Cool by 2°C to 64°C (effective stays 66 due to 3°C hysteresis, actual = 64 -> factory baseline 1800)
        var (boostAt64, _, _) = follower.EvaluateContinuous(64, 40, stages, table);

        // Because actualTemp=64 has a lower factory baseline (1800 vs 1970) for the same requested RPM,
        // the required boost % over the 64°C baseline is higher than over the 66°C baseline.
        Assert.IsGreaterThan(boostAt66, boostAt64);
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
    public void MigratedCustomCurve_ForcesLinearInterpolationMode()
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
            Assert.AreEqual((int)FanCurveInterpolationMode.Linear, cfg.Fans.InterpolationMode);
        }
        finally { if (File.Exists(path)) File.Delete(path); }
    }

    [TestMethod]
    public void HardwareResearchCollector_UsesVerifiedWmiConstantsAndModeMapping()
    {
        string repoRoot = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        string script = File.ReadAllText(Path.Combine(repoRoot, "tools", "hardware-research", "Collect-HardwareReport.ps1"));

        Assert.Contains("0x820009", script);
        Assert.Contains("0x410009", script);
        Assert.DoesNotContain("-InputValue 0xC30009", script);
        Assert.Contains("0x00 = 'Quiet'", script);
        Assert.Contains("0x01 = 'Balanced'", script);
        Assert.Contains("0x04 = 'Performance'", script);
        Assert.Contains("0x05 = 'Turbo'", script);
        Assert.Contains("0x06 = 'Eco'", script);
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_ControlledNativeFanTableWriteAndRestore_VerifiesBehavior()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        var backend = PreySense.Core.Hardware.CpuDriverRuntime.Backend;
        var probe = new PreySense.Core.Diagnostics.SystemHardwareDiagnosticsProbe();
        var identity = new FanReferenceIdentity(probe.ReadModel(), EcVersion: probe.ReadEcFirmwareVersion());
        if (!NativeEcFanTableController.IsSupportedHardware(backend, identity, out string gateDetail))
            Assert.Inconclusive(gateDetail);
        Assert.IsNotNull(backend);

        byte[] original = new byte[132];
        byte[] verify = new byte[132];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, original, out string detail));
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, verify, out _));
        CollectionAssert.AreEqual(original, verify, "Expected coherent initial XRAM 0x0800..0x0883 read.");

        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0555, out byte stage, out _));
        Assert.IsLessThan(11, (int)stage, "Expected non-max active fan stage for conservative test.");

        int offset = stage * 11 + 6; // cpu_target_rpm (16-bit BE)
        ushort origTarget = (ushort)((original[offset] << 8) | original[offset + 1]);
        ushort boostedTarget = (ushort)Math.Min(origTarget + 400, 4500);
        if (boostedTarget <= origTarget)
            Assert.Inconclusive("The active target is already at or above the conservative test ceiling.");

        PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, "Predator PHN16S-71", out int beforeCpu, out int beforeGpu);
        Console.WriteLine($"BEFORE: {detail}, stage={stage}, origTarget={origTarget} RPM, liveCPU={beforeCpu} RPM, liveGPU={beforeGpu} RPM");

        try
        {
            byte[] modified = (byte[])original.Clone();
            modified[offset] = (byte)(boostedTarget >> 8);
            modified[offset + 1] = (byte)(boostedTarget & 0xFF);
            Assert.IsTrue(backend.TryWriteIteEcXramBytes((ushort)(0x0800 + offset), modified.AsSpan(offset, 2), out _));

            byte[] readback = new byte[132];
            Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, readback, out _));
            ushort rbTarget = (ushort)((readback[offset] << 8) | readback[offset + 1]);
            Assert.AreEqual(boostedTarget, rbTarget, "Expected XRAM write to persist on readback.");

            for (int t = 1; t <= 4; t++)
            {
                Thread.Sleep(1000);
                PreySense.Core.Hardware.EcDiagnosticsReader.TryReadFanRpmsEram(backend, "Predator PHN16S-71", out int cpu, out int gpu);
                Console.WriteLine($"T+{t}s (target={rbTarget} RPM): liveCPU={cpu} RPM, liveGPU={gpu} RPM");
            }
        }
        finally
        {
            bool restored = backend.TryWriteIteEcXramBytes((ushort)(0x0800 + offset), original.AsSpan(offset, 2), out string restoreDetail);
            byte[] post = new byte[132];
            bool readBack = backend.TryReadIteEcXramBytes(0x0800, post, out string readDetail);
            Console.WriteLine($"RESTORE: ok={restored}, exactMatch={original.SequenceEqual(post)}");
            Assert.IsTrue(restored, restoreDetail);
            Assert.IsTrue(readBack, readDetail);
            CollectionAssert.AreEqual(original, post, "Original factory fan table must be restored byte-for-byte.");
        }
    }

    [TestMethod]
    public void SoftwareNormalize_PreservesPointsAndForcesLinear()
    {
        var points = Enumerable.Range(0, 12)
            .Select(i => new FanControlPoint { TempC = 40 + i * 5, TargetRpm = 1500 + i * 400 })
            .ToList();
        var profile = new FanCurveProfile
        {
            InterpolationMode = FanCurveInterpolationMode.Stepped,
            CpuPoints = points,
            GpuPoints = points.Select(p => p.Copy()).ToList()
        };
        profile.Normalize(1);

        Assert.HasCount(13, profile.CpuPoints);
        Assert.HasCount(13, profile.GpuPoints);
        Assert.AreEqual(FanCurveInterpolationMode.Linear, profile.InterpolationMode);
        Assert.AreEqual(39, profile.CpuPoints[0].TempC);
        Assert.AreEqual(0, profile.CpuPoints[0].TargetRpm);
        Assert.AreEqual(0, profile.CpuPoints[0].BoostPercent);
        Assert.AreEqual(95, profile.CpuPoints[^1].TempC);
        Assert.AreEqual(5900, profile.CpuPoints[^1].TargetRpm);
    }

    [TestMethod]
    public void SchemaV3_To_V4_Migration_HoistsGlobalFanSettingsAndCapsOnlyFirmwarePoints()
    {
        string path = Path.Combine(Path.GetTempPath(), $"PreySenseFanGlobalMig-{Guid.NewGuid():N}.json");
        try
        {
            string twelvePoints = string.Join(",", Enumerable.Range(0, 12)
                .Select(i => $"{{\"TempC\":{40 + i * 5},\"BoostPercent\":{i * 8}}}"));
            File.WriteAllText(path, $$"""
                {
                  "SchemaVersion": 3,
                  "Fans": {
                    "UseSlider": true,
                    "Balanced": {
                      "ControlMode": 2,
                      "CustomMethod": 1,
                      "InterpolationMode": 0,
                      "HysteresisCelsius": 6,
                      "DecreaseDelaySeconds": 4,
                      "CpuPoints": [{{twelvePoints}}],
                      "GpuPoints": [{{twelvePoints}}],
                      "UnifiedNativePoints": [{{twelvePoints}}]
                    }
                  }
                }
                """);

            var cfg = new PreySense.Core.Configuration.ConfigurationService(path).GetCurrent();
            Assert.AreEqual(1, cfg.Fans.CustomMethod);
            Assert.AreEqual((int)FanCurveInterpolationMode.Linear, cfg.Fans.InterpolationMode);
            Assert.AreEqual(6, cfg.Fans.HysteresisCelsius);
            Assert.AreEqual(4, cfg.Fans.DecreaseDelaySeconds);
            Assert.IsNotNull(cfg.Fans.Balanced.CpuPoints);
            Assert.HasCount(12, cfg.Fans.Balanced.CpuPoints);
            Assert.AreEqual(40, cfg.Fans.Balanced.CpuPoints[0].TempC);
            Assert.AreEqual(95, cfg.Fans.Balanced.CpuPoints[^1].TempC);
            Assert.IsNotNull(cfg.Fans.Balanced.UnifiedNativePoints);
            Assert.HasCount(10, cfg.Fans.Balanced.UnifiedNativePoints);
        }
        finally { if (File.Exists(path)) File.Delete(path); }
    }
}
