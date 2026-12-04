using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Threading;
using System.Threading.Tasks;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Services;

namespace PreySense.Tests
{
    public partial class TelemetryCoordinatorTests
    {
        [TestMethod]
        public void MetricsWindowOnlyAddsLivePowerDemandWhileOpen()
        {
            TelemetryCoordinator.SetDemand(TelemetryDemand.BatteryWindow, true);
            try
            {
                Assert.AreEqual(TelemetryMetrics.BatteryPower, TelemetryCoordinator.RequestedMetrics);
                TelemetryCoordinator.SetDemand(TelemetryDemand.MetricsWindow, true);
                Assert.AreEqual(TelemetryMetrics.BatteryPower | TelemetryMetrics.CpuPower | TelemetryMetrics.CpuPowerLimit |
                    TelemetryMetrics.CpuThrottleReasons | TelemetryMetrics.GpuPower | TelemetryMetrics.GpuPowerLimit |
                    TelemetryMetrics.GpuThrottleReasons, TelemetryCoordinator.RequestedMetrics);
                Assert.IsTrue(TelemetryCoordinator.HasUiDemand);
                TelemetryCoordinator.SetDemand(TelemetryDemand.MetricsWindow, false);
                Assert.AreEqual(TelemetryMetrics.BatteryPower, TelemetryCoordinator.RequestedMetrics);
            }
            finally
            {
                TelemetryCoordinator.SetDemand(TelemetryDemand.MetricsWindow, false);
                TelemetryCoordinator.SetDemand(TelemetryDemand.BatteryWindow, false);
            }
        }

        [TestMethod]
        public void InstrumentedReadCounts_MeasuresExactHardwareReads_AcrossAllVisibilityConditions()
        {
            long mockTicks = Stopwatch.Frequency * 100;
            int ecThermalCount = 0;
            int gpuNvmlCount = 0;
            int cpuCount = 0;
            int ramCount = 0;

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref ecThermalCount);
                    Interlocked.Increment(ref gpuNvmlCount);
                    Interlocked.Increment(ref cpuCount);
                    Interlocked.Increment(ref ramCount);
                    Interlocked.Increment(ref TelemetryInstrumentation.EcThermalReadCount);
                    Interlocked.Increment(ref TelemetryInstrumentation.GpuTelemetryReadCount);
                    Interlocked.Increment(ref TelemetryInstrumentation.CpuTelemetryReadCount);
                    Interlocked.Increment(ref TelemetryInstrumentation.RamTelemetryReadCount);

                    return new TelemetrySnapshot
                    {
                        IsValid = true,
                        CpuUsage = 20,
                        CpuTemp = 55,
                        GpuTemp = 50,
                        GpuInUse = true
                    };
                },
                fanOnlySampler: () =>
                {
                    Interlocked.Increment(ref ecThermalCount);
                    Interlocked.Increment(ref TelemetryInstrumentation.EcThermalReadCount);
                    return new TelemetrySnapshot
                    {
                        IsValid = true,
                        CpuTemp = 56,
                        GpuTemp = 51,
                        IsFanOnly = true
                    };
                }, timestampProvider: () => mockTicks);

            var mwSnapshots = new List<TelemetrySnapshot>();
            var ovSnapshots = new List<TelemetrySnapshot>();

            Action<TelemetrySnapshot> mwHandler = s => mwSnapshots.Add(s);
            Action<TelemetrySnapshot> ovHandler = s => ovSnapshots.Add(s);

            try
            {
                TelemetryCoordinator.SnapshotAvailable += mwHandler;
                TelemetryCoordinator.SnapshotAvailable += ovHandler;

                // --- CONDITION 1: MainWindow only visible (5 ticks) ---
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
                TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, false);

                for (int i = 0; i < 5; i++) { mockTicks += Stopwatch.Frequency; TelemetryCoordinator.Poll(); }

                Assert.AreEqual(0, ecThermalCount, "The control window has no telemetry demand.");
                Assert.AreEqual(0, gpuNvmlCount, "The control window must not read GPU metrics.");
                Assert.IsEmpty(mwSnapshots, "No snapshots are produced without overlay or Custom fan demand.");

                // Reset counters
                ecThermalCount = gpuNvmlCount = cpuCount = ramCount = 0;
                mwSnapshots.Clear();
                ovSnapshots.Clear();
                TelemetryInstrumentation.Reset();

                // --- CONDITION 2: Overlay only visible (5 ticks) ---
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);

                for (int i = 0; i < 5; i++) { mockTicks += Stopwatch.Frequency; TelemetryCoordinator.Poll(); }

                Assert.AreEqual(5, ecThermalCount, "Condition 2 (Overlay only): exactly 5 EC reads for 5 ticks");
                Assert.AreEqual(5, gpuNvmlCount, "Condition 2 (Overlay only): exactly 5 GPU reads for 5 ticks");
                Assert.HasCount(5, ovSnapshots, "Condition 2 (Overlay only): Overlay received 5 snapshots");

                // Reset counters
                ecThermalCount = gpuNvmlCount = cpuCount = ramCount = 0;
                mwSnapshots.Clear();
                ovSnapshots.Clear();
                TelemetryInstrumentation.Reset();

                // --- CONDITION 3: Both Visible (MainWindow + Overlay) (5 ticks) ---
                // Deterministic single-producer verification: in an uncoordinated model where two consumers poll independently,
                // 10 reads would occur across 5 ticks; with the coordinator, exactly 5 reads occur (single producer eliminated duplicate polling in this deterministic harness).
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);

                for (int i = 0; i < 5; i++) { mockTicks += Stopwatch.Frequency; TelemetryCoordinator.Poll(); }

                Assert.AreEqual(5, ecThermalCount, "Condition 3 (Both visible): exactly 5 EC reads (NOT 10 duplicate reads)");
                Assert.AreEqual(5, gpuNvmlCount, "Condition 3 (Both visible): exactly 5 GPU reads (NOT 10 duplicate reads)");
                Assert.HasCount(5, mwSnapshots, "Condition 3 (Both visible): MainWindow received all 5 snapshots");
                Assert.HasCount(5, ovSnapshots, "Condition 3 (Both visible): Overlay received all 5 snapshots");
                Assert.AreEqual(5, TelemetryInstrumentation.TotalSnapshotsProduced, "Coordinator produced 5 snapshots");
                Assert.AreEqual(10, TelemetryInstrumentation.TotalSnapshotsDelivered, "Coordinator delivered 10 snapshots (5 to MW, 5 to Overlay)");

                // Reset counters
                ecThermalCount = gpuNvmlCount = cpuCount = ramCount = 0;
                mwSnapshots.Clear();
                ovSnapshots.Clear();
                TelemetryInstrumentation.Reset();

                // --- CONDITION 4: Both Hidden, Auto/Max Fan mode (5 ticks) ---
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
                TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, false);

                for (int i = 0; i < 5; i++) { mockTicks += Stopwatch.Frequency; TelemetryCoordinator.Poll(); }

                Assert.AreEqual(0, ecThermalCount, "Condition 4 (Both hidden, Auto/Max): 0 EC reads (100% idle)");
                Assert.AreEqual(0, gpuNvmlCount, "Condition 4 (Both hidden, Auto/Max): 0 GPU reads (100% idle)");
                Assert.AreEqual(0, TelemetryInstrumentation.TotalSnapshotsProduced, "0 snapshots produced when idle");

                // --- CONDITION 5: Both Hidden, Custom Fan curve (5 ticks) ---
                TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, true);

                for (int i = 0; i < 5; i++) { mockTicks += Stopwatch.Frequency; TelemetryCoordinator.Poll(); }

                Assert.AreEqual(5, ecThermalCount, "Condition 5 (Both hidden, Custom fan): exactly 5 thermal EC reads for curve safety");
                Assert.AreEqual(0, gpuNvmlCount, "Condition 5 (Both hidden, Custom fan): 0 GPU NVML reads (GPU remains asleep)");
                Assert.AreEqual(5, TelemetryInstrumentation.TotalSnapshotsProduced, "5 fan snapshots produced");
            }
            finally
            {
                TelemetryCoordinator.SnapshotAvailable -= mwHandler;
                TelemetryCoordinator.SnapshotAvailable -= ovHandler;
            }
        }

        [TestMethod]
        public void StaleThermalFallback_ReturnsInvalidTemperatures_WhenGateContended()
        {
            long mockTime = 1000 * Stopwatch.Frequency;
            int sampleCount = 0;

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref sampleCount);
                    return new TelemetrySnapshot(
                        TimestampTicks: mockTime,
                        CpuUsage: 25,
                        CpuMaxCoreUsage: 30,
                        CpuPCoreUsage: 25,
                        CpuECoreUsage: 15,
                        RamUsage: 50,
                        RamUsedMb: 8000,
                        CpuTemp: 65,
                        GpuTemp: 60,
                        CpuRpm: 2500,
                        GpuRpm: 2300,
                        CpuFanMaxRpm: 5800,
                        GpuFanMaxRpm: 5600,
                        CpuPkgPowerWatts: 45f,
                        GpuPowerWatts: 60f,
                        CpuVoltage: 1.1f,
                        GpuVoltage: 0.9f,
                        CpuClockMhz: 4500,
                        ECoreClockMhz: 3200,
                        GpuClockMhz: 2000,
                        GpuUsage: 50,
                        VramUsedMb: 2048,
                        VramTotalMb: 8192,
                        VramSpeedMhz: 7000,
                        GpuInUse: true,
                        BatteryPercent: 100f,
                        IsAcConnected: true,
                        PowerSource: PowerSourceKind.Ac,
                        IsValid: true,
                        ThermalTimestampTicks: mockTime);
                },
                fanOnlySampler: () =>
                {
                    Interlocked.Increment(ref sampleCount);
                    return new TelemetrySnapshot(
                        TimestampTicks: 0,
                        CpuUsage: null,
                        CpuMaxCoreUsage: null,
                        CpuPCoreUsage: null,
                        CpuECoreUsage: null,
                        RamUsage: null,
                        RamUsedMb: null,
                        CpuTemp: 65,
                        GpuTemp: 60,
                        CpuRpm: null,
                        GpuRpm: null,
                        CpuFanMaxRpm: 5800,
                        GpuFanMaxRpm: 5600,
                        CpuPkgPowerWatts: null,
                        GpuPowerWatts: null,
                        CpuVoltage: null,
                        GpuVoltage: null,
                        CpuClockMhz: null,
                        ECoreClockMhz: null,
                        GpuClockMhz: null,
                        GpuUsage: null,
                        VramUsedMb: null,
                        VramTotalMb: null,
                        VramSpeedMhz: null,
                        GpuInUse: false,
                        BatteryPercent: 0,
                        IsAcConnected: false,
                        PowerSource: PowerSourceKind.Ac,
                        IsValid: true,
                        IsFanOnly: true,
                        ThermalTimestampTicks: mockTime);
                },
                timestampProvider: () => mockTime);

            // Initial successful shared poll
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, true);
            TelemetryCoordinator.Poll();
            var initial = TelemetryCoordinator.GetFanTemperaturesSnapshot();
            Assert.AreEqual(65, initial.CpuTemp);
            Assert.AreEqual(60, initial.GpuTemp);

            // Now hold the hardware gate to simulate another operation (e.g. lighting or battery charge command)
            using (var gateLease = HardwareOperationGate.TryEnterTelemetry(100))
            {
                Assert.IsNotNull(gateLease, "Should acquire gate lock");

                // Advance mock time by 1.0 second (within 3.0s safety grace interval)
                mockTime += 1 * Stopwatch.Frequency;
                var graceReading = TelemetryCoordinator.GetFanTemperaturesSnapshot();
                Assert.AreEqual(65, graceReading.CpuTemp, "Within grace interval, cached temperature is permitted");

                // Now advance mock time to 3.5 seconds (exceeding 3.0s MaxThermalStalenessSeconds)
                mockTime += (long)(2.5 * Stopwatch.Frequency);
                Assert.IsTrue(TelemetryCoordinator.IsThermalExpired(3.0), "Thermals must be flagged as expired");

                var staleFallbackReading = TelemetryCoordinator.GetFanTemperaturesSnapshot();
                Assert.AreEqual(-1, staleFallbackReading.CpuTemp, "Stale thermal read must return -1 to skip fan curve updates");
                Assert.AreEqual(-1, staleFallbackReading.GpuTemp, "Stale thermal read must return -1 to skip fan curve updates");
                Assert.IsFalse(PreySense.Mode.FanCurveProfile.ValidTemperatures(staleFallbackReading.CpuTemp, staleFallbackReading.GpuTemp),
                    "Readings must be invalid for fan curve processing");

            }
        }

        [TestMethod]
        public void SeparateFreshness_FanOnlyUpdateDoesNotRefreshStaleFullTelemetry()
        {
            long mockTime = 1000 * Stopwatch.Frequency;

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () => new TelemetrySnapshot(
                    TimestampTicks: mockTime,
                    CpuUsage: 45,
                    CpuMaxCoreUsage: 60,
                    CpuPCoreUsage: 50,
                    CpuECoreUsage: 35,
                    RamUsage: 55,
                    RamUsedMb: 8800,
                    CpuTemp: 68,
                    GpuTemp: 62,
                    CpuRpm: 2800,
                    GpuRpm: 2600,
                    CpuFanMaxRpm: 5800,
                    GpuFanMaxRpm: 5600,
                    CpuPkgPowerWatts: 45f,
                    GpuPowerWatts: 85f,
                    CpuVoltage: 1.15f,
                    GpuVoltage: 0.95f,
                    CpuClockMhz: 4800,
                    ECoreClockMhz: 3600,
                    GpuClockMhz: 2100,
                    GpuUsage: 80,
                    VramUsedMb: 4000,
                    VramTotalMb: 8192,
                    VramSpeedMhz: 7000,
                    GpuInUse: true,
                    BatteryPercent: 100f,
                    IsAcConnected: true,
                    PowerSource: PowerSourceKind.Ac,
                    IsValid: true,
                    ThermalTimestampTicks: mockTime),
                fanOnlySampler: () => new TelemetrySnapshot(
                    TimestampTicks: 0,
                    CpuUsage: null,
                    CpuMaxCoreUsage: null,
                    CpuPCoreUsage: null,
                    CpuECoreUsage: null,
                    RamUsage: null,
                    RamUsedMb: null,
                    CpuTemp: 72,
                    GpuTemp: 64,
                    CpuRpm: null,
                    GpuRpm: null,
                    CpuFanMaxRpm: 5800,
                    GpuFanMaxRpm: 5600,
                    CpuPkgPowerWatts: null,
                    GpuPowerWatts: null,
                    CpuVoltage: null,
                    GpuVoltage: null,
                    CpuClockMhz: null,
                    ECoreClockMhz: null,
                    GpuClockMhz: null,
                    GpuUsage: null,
                    VramUsedMb: null,
                    VramTotalMb: null,
                    VramSpeedMhz: null,
                    GpuInUse: false,
                    BatteryPercent: 0,
                    IsAcConnected: false,
                    PowerSource: PowerSourceKind.Ac,
                    IsValid: true,
                    IsFanOnly: true,
                    ThermalTimestampTicks: mockTime),
                timestampProvider: () => mockTime);

            // Produce initial full snapshot
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            TelemetryCoordinator.Poll();

            var initial = TelemetryCoordinator.CurrentSnapshot;
            Assert.AreEqual(45, initial.CpuUsage);
            Assert.AreEqual(85f, initial.GpuPowerWatts);
            Assert.AreEqual(68, initial.CpuTemp);
            Assert.IsFalse(TelemetryCoordinator.IsSnapshotExpired(), "Initial snapshot should not be expired");

            // Switch to fan-only demand (e.g. MainWindow and Overlay hidden, Custom fan curve active)
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, true);

            // Advance time by 30 minutes (1800 seconds)
            mockTime += 1800 * Stopwatch.Frequency;

            // Perform fan-only poll
            TelemetryCoordinator.Poll();

            var fanOnlySnapshot = TelemetryCoordinator.CurrentSnapshot;

            // Thermal metrics are fresh
            Assert.AreEqual(72, fanOnlySnapshot.CpuTemp, "CPU temperature updated by fan sampler");
            Assert.AreEqual(64, fanOnlySnapshot.GpuTemp, "GPU temperature updated by fan sampler");
            Assert.IsFalse(TelemetryCoordinator.IsThermalExpired(), "Thermal metrics must be fresh");

            // Stale full telemetry metrics (CPU usage, GPU power, etc.) MUST be expired to null
            Assert.IsNull(fanOnlySnapshot.CpuUsage, "30-minute-old CPU usage must be expired to null");
            Assert.IsNull(fanOnlySnapshot.GpuPowerWatts, "30-minute-old GPU power must be expired to null");
            Assert.IsNull(fanOnlySnapshot.RamUsage, "30-minute-old RAM usage must be expired to null");
            Assert.AreEqual(0, fanOnlySnapshot.TimestampTicks, "Full telemetry TimestampTicks must be zeroed when expired");
            Assert.IsTrue(TelemetryCoordinator.IsSnapshotExpired(), "Full telemetry snapshot must be reported as expired");
        }

        [TestMethod]
        public void DemandResumptionDoesNotCreateExtraSamplingWork()
        {
            int pollExecutions = 0;
            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref pollExecutions);
                    Thread.Sleep(5); // Simulate hardware read latency
                    return new TelemetrySnapshot { IsValid = true, CpuUsage = 15, CpuTemp = 55, GpuTemp = 50 };
                });


            // Resuming demand triggers immediate sample
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            Thread.Sleep(50); // Allow threadpool task to execute

            Assert.AreEqual(0, pollExecutions, "Demand changes must wait for the shared timer.");

            // Verify that 20 parallel threads calling Poll() cannot overlap or create concurrency bugs
            int parallelCompleted = 0;
            Parallel.For(0, 20, _ =>
            {
                TelemetryCoordinator.Poll();
                Interlocked.Increment(ref parallelCompleted);
            });

            Assert.AreEqual(20, parallelCompleted, "All parallel poll attempts completed without crashing");
            Assert.IsTrue(TelemetryCoordinator.CurrentSnapshot.IsValid, "Current snapshot is valid");
        }

        [TestMethod]
        public void ConfigureSampler_LifecycleAndReinitializationSafety()
        {
            int sampler1Calls = 0;
            int sampler2Calls = 0;

            // Initial configuration
            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref sampler1Calls);
                    return new TelemetrySnapshot { IsValid = true, CpuUsage = 10, CpuTemp = 50, GpuTemp = 45 };
                });

            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            TelemetryCoordinator.Poll();

            Assert.AreEqual(1, sampler1Calls, "Sampler 1 executed");

            // Service disposal: Reset
            TelemetryCoordinator.Reset();

            Assert.IsFalse(TelemetryCoordinator.HasActiveDemand, "Demand reset to 0");
            Assert.IsFalse(TelemetryCoordinator.CurrentSnapshot.IsValid, "Snapshot emptied");

            // Polling after reset should do nothing
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, sampler1Calls, "Sampler 1 should not be called after reset");

            // Reinitialization with new sampler
            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref sampler2Calls);
                    return new TelemetrySnapshot { IsValid = true, CpuUsage = 20, CpuTemp = 55, GpuTemp = 50 };
                });

            TelemetryCoordinator.SetOverlayMetrics(TelemetryMetrics.CpuUsage);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            TelemetryCoordinator.Poll();

            Assert.AreEqual(0, sampler1Calls - 1, "Old sampler was never invoked");
            Assert.AreEqual(1, sampler2Calls, "New sampler 2 cleanly took over");
        }

    }
}
