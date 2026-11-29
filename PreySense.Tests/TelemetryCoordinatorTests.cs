using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Threading;
using System.Threading.Tasks;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Services;

namespace PreySense.Tests
{
    [TestClass]
    [DoNotParallelize]
    public partial class TelemetryCoordinatorTests
    {
        [TestInitialize]
        public void Setup()
        {
            TelemetryCoordinator.Reset();
            TelemetryCoordinator.SetOverlayMetrics(TelemetryMetrics.All);
        }

        [TestCleanup]
        public void Cleanup()
        {
            TelemetryCoordinator.Reset();
        }

        [TestMethod]
        public void FailedHeartbeat_DoesNotBlockOtherConsumersOrHardwareSampling()
        {
            int samples = 0, heartbeats = 0, deliveries = 0;
            TelemetryCoordinator.ConfigureSampler(() =>
            {
                samples++;
                return TelemetrySnapshot.Empty with { IsValid = true, TimestampTicks = Stopwatch.GetTimestamp() };
            });
            TelemetryCoordinator.SetDemand(TelemetryDemand.MainWindow, true);
            TelemetryCoordinator.Heartbeat += () => throw new InvalidOperationException("Simulated overlay failure");
            TelemetryCoordinator.Heartbeat += () => heartbeats++;
            TelemetryCoordinator.SnapshotAvailable += _ => deliveries++;
            TelemetryCoordinator.RunMasterCycle();
            Assert.AreEqual(1, samples);
            Assert.AreEqual(1, heartbeats);
            Assert.AreEqual(1, deliveries);
        }

        [TestMethod]
        public void SharedSnapshot_BroadcastsIdenticalSnapshot_ToMultipleSubscribers()
        {
            int hardwareReadCount = 0;
            long now = Stopwatch.GetTimestamp();
            var expectedSnapshot = new TelemetrySnapshot(
                TimestampTicks: now,
                CpuUsage: 15,
                CpuMaxCoreUsage: 25,
                CpuPCoreUsage: 20,
                CpuECoreUsage: 10,
                RamUsage: 45,
                RamUsedMb: 7200,
                CpuTemp: 65,
                GpuTemp: 58,
                CpuRpm: 2400,
                GpuRpm: 2100,
                CpuFanMaxRpm: 5800,
                GpuFanMaxRpm: 5600,
                CpuPkgPowerWatts: 45.5f,
                GpuPowerWatts: 80.0f,
                CpuVoltage: 1.15f,
                GpuVoltage: 0.95f,
                CpuClockMhz: 4800,
                ECoreClockMhz: 3600,
                GpuClockMhz: 2100,
                GpuUsage: 75,
                VramUsedMb: 4000,
                VramTotalMb: 8192,
                VramSpeedMhz: 7000,
                GpuInUse: true,
                BatteryPercent: 100f,
                IsAcConnected: true,
                PowerSource: PowerSourceKind.Ac,
                IsValid: true,
                ThermalTimestampTicks: now);

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref hardwareReadCount);
                    return expectedSnapshot;
                },
                fanOnlySampler: null);

            var subscriber1Snapshots = new List<TelemetrySnapshot>();
            var subscriber2Snapshots = new List<TelemetrySnapshot>();

            Action<TelemetrySnapshot> sub1 = s => subscriber1Snapshots.Add(s);
            Action<TelemetrySnapshot> sub2 = s => subscriber2Snapshots.Add(s);

            try
            {
                TelemetryCoordinator.SnapshotAvailable += sub1;
                TelemetryCoordinator.SnapshotAvailable += sub2;

                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay | TelemetryDemand.Overlay, true);
                TelemetryCoordinator.Poll();

                // Exactly ONE hardware read should have been performed
                Assert.AreEqual(1, hardwareReadCount, "Single polling producer should eliminate duplicate reads for multiple subscribers");

                // Both subscribers received identical snapshot
                Assert.HasCount(1, subscriber1Snapshots, "Subscriber 1 received snapshot");
                Assert.HasCount(1, subscriber2Snapshots, "Subscriber 2 received snapshot");

                Assert.AreEqual(expectedSnapshot.CpuUsage, subscriber1Snapshots[0].CpuUsage);
                Assert.AreEqual(expectedSnapshot.CpuMaxCoreUsage, subscriber1Snapshots[0].CpuMaxCoreUsage);
                Assert.AreEqual(expectedSnapshot.CpuTemp, subscriber1Snapshots[0].CpuTemp);
                Assert.AreEqual(expectedSnapshot.GpuTemp, subscriber1Snapshots[0].GpuTemp);
                Assert.AreEqual(expectedSnapshot.CpuClockMhz, subscriber1Snapshots[0].CpuClockMhz);

                Assert.AreEqual(subscriber1Snapshots[0], subscriber2Snapshots[0], "Both subscribers received identical telemetry snapshot");
                Assert.AreEqual(expectedSnapshot, TelemetryCoordinator.CurrentSnapshot, "Current cached snapshot matches published snapshot");

                // Instrumentation verification
                Assert.AreEqual(1, TelemetryInstrumentation.TotalSnapshotsProduced);
                Assert.AreEqual(2, TelemetryInstrumentation.TotalSnapshotsDelivered);
            }
            finally
            {
                TelemetryCoordinator.SnapshotAvailable -= sub1;
                TelemetryCoordinator.SnapshotAvailable -= sub2;
            }
        }

        [TestMethod]
        public void DemandTransitions_ZeroReadsWhenBothWindowsHidden_ResumesWhenVisible()
        {
            int hardwarePolls = 0;
            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref hardwarePolls);
                    return new TelemetrySnapshot { IsValid = true, CpuUsage = 10, CpuTemp = 50, GpuTemp = 50 };
                },
                fanOnlySampler: null);

            // Initially no demand -> Poll() should do nothing
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, false);

            Assert.IsFalse(TelemetryCoordinator.HasActiveDemand);
            TelemetryCoordinator.Poll();
            Assert.AreEqual(0, hardwarePolls, "No hardware reads when all consumers are idle/hidden");

            // MainWindow becomes visible
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            Assert.IsTrue(TelemetryCoordinator.HasActiveDemand);
            Assert.IsTrue(TelemetryCoordinator.HasUiDemand);

            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, hardwarePolls, "Polled when MainWindow became visible");

            // HardwareOverlay also becomes visible -> still only 1 poll per tick (not 2x)
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            Assert.IsTrue(TelemetryCoordinator.HasUiDemand);
            Assert.AreEqual(TelemetryDemand.Overlay | TelemetryDemand.Overlay, TelemetryCoordinator.ActiveDemand);

            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, hardwarePolls, "Showing another UI cannot bypass the one-second sampling limit.");

            // Both windows hide
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            Assert.IsFalse(TelemetryCoordinator.HasActiveDemand);

            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, hardwarePolls, "Telemetry paused when both windows hidden");
        }

        [TestMethod]
        public void FanControlIndependence_CustomCurveRunsFanOnly_AutoMaxIdlesWhenHidden()
        {
            int fullReads = 0;
            int fanReads = 0;

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref fullReads);
                    return new TelemetrySnapshot { IsValid = true, CpuTemp = 60, GpuTemp = 55 };
                },
                fanOnlySampler: () =>
                {
                    Interlocked.Increment(ref fanReads);
                    return new TelemetrySnapshot { IsValid = true, CpuTemp = 62, GpuTemp = 57, ThermalTimestampTicks = Stopwatch.GetTimestamp() };
                });

            // Scenario 1: Windows are hidden, Fan Controller is in Custom mode (needs temperatures)
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, true);

            Assert.IsTrue(TelemetryCoordinator.HasActiveDemand);
            Assert.IsFalse(TelemetryCoordinator.HasUiDemand);
            Assert.IsTrue(TelemetryCoordinator.HasFanOnlyDemand);

            TelemetryCoordinator.Poll();

            Assert.AreEqual(0, fullReads, "Full UI telemetry did NOT run when windows are hidden");
            Assert.AreEqual(1, fanReads, "Fan temperature read ran in background for custom curve safety");

            // Scenario 2: Fan mode switches to Auto or Max (firmware control, no query needed when hidden)
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, false);
            Assert.IsFalse(TelemetryCoordinator.HasActiveDemand);

            TelemetryCoordinator.Poll();
            Assert.AreEqual(0, fullReads);
            Assert.AreEqual(1, fanReads, "No polling occurs when fan is Auto/Max and windows are hidden");

            // Scenario 3: Independent fresh temperature request (Fan profile apply)
            var fresh = TelemetryCoordinator.GetFanTemperaturesSnapshot();
            Assert.AreEqual(62, fresh.CpuTemp, "Fan settings consume the last shared sample.");
            Assert.AreEqual(1, fanReads, "Fan snapshot access must not invoke the sampler.");
        }

        [TestMethod]
        public void GateContention_DoesNotBlockOrCrash_GracefullySkipsWhenGateBusy()
        {
            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () => new TelemetrySnapshot { IsValid = true, CpuTemp = 70 },
                fanOnlySampler: null);

            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);

            // Simulate another hardware operation holding the gate
            using (var blockingLease = HardwareOperationGate.TryEnterTelemetry(100))
            {
                Assert.IsNotNull(blockingLease, "Acquired gate lock");

                // Attempting to poll while gate is held should safely skip without throwing
                TelemetryCoordinator.Poll();
            }

            // After gate releases, coordinator can sample normally
            int samplesProduced = 0;
            Action<TelemetrySnapshot> handler = _ => samplesProduced++;
            try
            {
                TelemetryCoordinator.SnapshotAvailable += handler;
                TelemetryCoordinator.Poll();
                Assert.AreEqual(1, samplesProduced, "Successfully sampled after gate released");
            }
            finally
            {
                TelemetryCoordinator.SnapshotAvailable -= handler;
            }
        }

        [TestMethod]
        public void InvalidationAndCleanup_ResetsCacheAndRemovesHandlersCleanly()
        {
            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () => new TelemetrySnapshot { IsValid = true, CpuUsage = 50 },
                fanOnlySampler: null);

            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            TelemetryCoordinator.Poll();

            Assert.AreEqual(50, TelemetryCoordinator.CurrentSnapshot.CpuUsage);

            TelemetryCoordinator.InvalidateCurrentSnapshot();
            Assert.AreEqual(0, TelemetryCoordinator.CurrentSnapshot.TimestampTicks);
            Assert.IsNull(TelemetryCoordinator.CurrentSnapshot.CpuUsage);

            TelemetryCoordinator.Reset();
            Assert.IsFalse(TelemetryCoordinator.HasActiveDemand);
            Assert.AreEqual(0, TelemetryInstrumentation.TotalSnapshotsProduced);
        }

        [TestMethod]
        public void DeadlockPrevention_GateLockReleasedBeforeEventDispatch()
        {
            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () => new TelemetrySnapshot { IsValid = true, CpuUsage = 40, CpuTemp = 60 },
                fanOnlySampler: null);

            bool subscriberAcquiredLock = false;
            Action<TelemetrySnapshot> handler = _ =>
            {
                // Attempt to acquire gate inside event subscriber.
                // If coordinator held the gate across event invocation, this would fail (return null) or deadlock!
                using var lease = HardwareOperationGate.TryEnterTelemetry(50);
                subscriberAcquiredLock = (lease != null);
            };

            try
            {
                TelemetryCoordinator.SnapshotAvailable += handler;
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
                TelemetryCoordinator.Poll();

                Assert.IsTrue(subscriberAcquiredLock, "Subscriber must be able to acquire HardwareOperationGate because coordinator released it prior to event dispatch");
            }
            finally
            {
                TelemetryCoordinator.SnapshotAvailable -= handler;
            }
        }

        [TestMethod]
        public void FanOnlySnapshot_PreservesPriorMetricsAndFreshness()
        {
            long now = Stopwatch.GetTimestamp();
            var initial = new TelemetrySnapshot(
                TimestampTicks: now,
                CpuUsage: 35,
                CpuMaxCoreUsage: 50,
                CpuPCoreUsage: 40,
                CpuECoreUsage: 25,
                RamUsage: 60,
                RamUsedMb: 9600,
                CpuTemp: 70,
                GpuTemp: 65,
                CpuRpm: 3000,
                GpuRpm: 2800,
                CpuFanMaxRpm: 5800,
                GpuFanMaxRpm: 5600,
                CpuPkgPowerWatts: 45.0f,
                GpuPowerWatts: 75.0f,
                CpuVoltage: 1.2f,
                GpuVoltage: 0.95f,
                CpuClockMhz: 4600,
                ECoreClockMhz: 3400,
                GpuClockMhz: 2000,
                GpuUsage: 80,
                VramUsedMb: 4500,
                VramTotalMb: 8192,
                VramSpeedMhz: 7000,
                GpuInUse: true,
                BatteryPercent: 100f,
                IsAcConnected: true,
                PowerSource: PowerSourceKind.Ac,
                IsValid: true,
                IsFanOnly: false);

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () => initial,
                fanOnlySampler: () => new TelemetrySnapshot { IsValid = true, CpuTemp = 82, GpuTemp = 78, IsFanOnly = true, TimestampTicks = 0, ThermalTimestampTicks = now }, timestampProvider: () => now);

            // 1. Full sample runs
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            TelemetryCoordinator.Poll();

            var snap1 = TelemetryCoordinator.CurrentSnapshot;
            Assert.AreEqual(35, snap1.CpuUsage);
            Assert.AreEqual(70, snap1.CpuTemp);
            Assert.AreEqual(75.0f, snap1.GpuPowerWatts);

            // 2. Advance one second before the next shared sample.
            now += Stopwatch.Frequency;
            // UI demand is turned off, Custom fan demand runs
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, true);
            TelemetryCoordinator.Poll();

            var snap2 = TelemetryCoordinator.CurrentSnapshot;
            Assert.IsTrue(snap2.IsValid);
            Assert.AreEqual(82, snap2.CpuTemp, "CPU temperature updated by fan-only sample");
            Assert.AreEqual(78, snap2.GpuTemp, "GPU temperature updated by fan-only sample");
            Assert.AreEqual(initial.TimestampTicks, snap2.TimestampTicks, "Full telemetry timestamp must NOT be refreshed by fan-only sample");
            Assert.AreEqual(now, snap2.EffectiveThermalTicks, "Thermal timestamp updated by fan-only sample");

            // Non-thermal fields MUST BE PRESERVED (not wiped or set to null/0)
            Assert.AreEqual(35, snap2.CpuUsage, "CPU usage preserved during fan-only update");
            Assert.AreEqual(50, snap2.CpuMaxCoreUsage, "CpuMaxCoreUsage preserved");
            Assert.AreEqual(60, snap2.RamUsage, "RAM usage preserved");
            Assert.AreEqual(75.0f, snap2.GpuPowerWatts, "GPU power preserved");
            Assert.AreEqual(4600, snap2.CpuClockMhz, "CPU clock preserved");
            Assert.AreEqual(100f, snap2.BatteryPercent, "Battery percent preserved");
            Assert.IsTrue(snap2.IsAcConnected, "AC connection preserved");
        }

        [TestMethod]
        public void DemandResumeUsesTheSingleTimer()
        {
            int polls = 0;
            var resetEvent = new ManualResetEventSlim(false);

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref polls);
                    resetEvent.Set();
                    return new TelemetrySnapshot { IsValid = true, CpuUsage = 20 };
                },
                fanOnlySampler: null);

            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);

            bool signaled = resetEvent.Wait(2000);
            Assert.IsTrue(signaled, "Prompt sample on demand resume executed immediately on thread pool without waiting for timer interval");
            Assert.IsGreaterThanOrEqualTo(1, polls, "Hardware sample completed promptly");
        }

        [TestMethod]
        public void ExpiredSnapshot_IsMarkedInvalidAfterStaleThreshold()
        {
            long mockTime = 10_000_000;
            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () => new TelemetrySnapshot { IsValid = true, CpuUsage = 25, TimestampTicks = mockTime },
                fanOnlySampler: null,
                timestampProvider: () => mockTime);

            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            TelemetryCoordinator.Poll();

            Assert.IsFalse(TelemetryCoordinator.IsSnapshotExpired(), "Fresh snapshot is not expired");
            Assert.AreEqual(25, TelemetryCoordinator.CurrentSnapshot.CpuUsage);

            // Advance time past 4.0s (Stopwatch.Frequency ticks * 5)
            mockTime += System.Diagnostics.Stopwatch.Frequency * 5;

            Assert.IsTrue(TelemetryCoordinator.IsSnapshotExpired(), "Snapshot older than 4 seconds is marked expired");

            // Demand resume from 0 purges expired reading
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            Assert.AreEqual(0, TelemetryCoordinator.CurrentSnapshot.TimestampTicks, "Expired reading invalidated on demand resume");
        }
    }
}
