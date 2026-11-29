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
        public void SharedBudgetSurvivesFanRequestsInvalidationAndDemandChanges()
        {
            long ticks = Stopwatch.Frequency * 100;
            int reads = 0;
            TelemetrySnapshot Sample()
            {
                reads++;
                return TelemetrySnapshot.Empty with
                {
                    IsValid = true, CpuTemp = 60, GpuTemp = 50,
                    TimestampTicks = ticks, ThermalTimestampTicks = ticks
                };
            }
            TelemetryCoordinator.ConfigureSampler(Sample, Sample, () => ticks);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            TelemetryCoordinator.Poll();
            for (int i = 0; i < 20; i++)
            {
                TelemetryCoordinator.GetFanTemperaturesSnapshot();
                TelemetryCoordinator.Poll();
            }
            Assert.AreEqual(1, reads);
            ticks += Stopwatch.Frequency / 2;
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, true);
            TelemetryCoordinator.InvalidateCurrentSnapshot();
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, reads, "Neither invalidation nor fan demand may reset the sampling budget.");
            ticks += Stopwatch.Frequency / 2;
            TelemetryCoordinator.Poll();
            Assert.AreEqual(2, reads);
        }

        [TestMethod]
        public void SingleTimerRunsOverlayHousekeepingAndPublishesOneSnapshotThenStops()
        {
            int heartbeats = 0, reads = 0, deliveries = 0;
            using var delivered = new ManualResetEventSlim();
            TelemetryCoordinator.ConfigureSampler(() =>
            {
                Interlocked.Increment(ref reads);
                return TelemetrySnapshot.Empty with { IsValid = true, TimestampTicks = Stopwatch.GetTimestamp() };
            });
            TelemetryCoordinator.Heartbeat += () =>
            {
                Interlocked.Increment(ref heartbeats);
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            };
            TelemetryCoordinator.SnapshotAvailable += _ =>
            {
                Interlocked.Increment(ref deliveries);
                delivered.Set();
            };
            TelemetryCoordinator.SetOverlayActive(true);
            Assert.IsTrue(delivered.Wait(2500), "The shared timer must drive both visibility and sampling.");
            Assert.AreEqual(1, heartbeats);
            Assert.AreEqual(1, reads);
            Assert.AreEqual(1, deliveries);
            TelemetryCoordinator.SetOverlayActive(false);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            Thread.Sleep(1100);
            Assert.AreEqual(1, heartbeats, "No second timer may keep the overlay ticking after it stops.");
            Assert.AreEqual(1, reads);
        }

        [TestMethod]
        public void SlowReadRequiresAnotherSecondAfterCompletion()
        {
            long ticks = Stopwatch.Frequency * 100;
            int reads = 0;
            TelemetryCoordinator.ConfigureSampler(() =>
            {
                reads++;
                ticks += Stopwatch.Frequency * 2;
                return TelemetrySnapshot.Empty with { IsValid = true, TimestampTicks = ticks };
            }, timestampProvider: () => ticks);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            TelemetryCoordinator.Poll();
            ticks += Stopwatch.Frequency / 2;
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, reads);
            ticks += Stopwatch.Frequency / 2;
            TelemetryCoordinator.Poll();
            Assert.AreEqual(2, reads);
        }

        [TestMethod]
        public void BackgroundPolling_IsRateLimited_ToPreventFastFlips()
        {
            int sampleCount = 0;
            long mockTicks = 10_000_000;

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref sampleCount);
                    return new TelemetrySnapshot { IsValid = true, CpuUsage = 15, CpuTemp = 50, GpuTemp = 45 };
                },
                fanOnlySampler: null,
                timestampProvider: () => mockTicks);

            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);

            // First poll produces snapshot
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, sampleCount, "Initial poll must execute");

            // Rapid follow-up polls within 500ms (Stopwatch.Frequency / 2 ticks)
            mockTicks += (long)(Stopwatch.Frequency * 0.5);
            TelemetryCoordinator.Poll();
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, sampleCount, "Subsequent demand polls within 1.0s must be throttled to prevent rapid updates");

            // Advance time past 1 second (1000ms + 10ms margin)
            mockTicks += (long)(Stopwatch.Frequency * 0.51); // Total > 1.0s elapsed
            TelemetryCoordinator.Poll();
            Assert.AreEqual(2, sampleCount, "Poll after 1.0s interval must be permitted");
        }

        [TestMethod]
        public void MasterTimer_HonorsRateLimitAndConcurrency()
        {
            int sampleCount = 0;
            long mockTicks = 20_000_000;
            var inSampler = new ManualResetEventSlim(false);
            var blockGate = new ManualResetEventSlim(false);

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref sampleCount);
                    inSampler.Set();
                    blockGate.Wait(1000);
                    return new TelemetrySnapshot { IsValid = true, CpuUsage = 25, CpuTemp = 55, GpuTemp = 50 };
                },
                fanOnlySampler: null,
                timestampProvider: () => mockTicks);

            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);

            // 1. Initial master tick produces sample
            blockGate.Set();
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, sampleCount);

            // 2. Authoritative master timer ticks at 995ms (slightly under 1.0s due to timer jitter)
            mockTicks += (long)(Stopwatch.Frequency * 0.995);
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, sampleCount, "Even a timer tick cannot sample before one second.");
            mockTicks += Stopwatch.Frequency;

            // 3. Concurrency protection: if a slow read is in-flight, MasterTimer tick must NOT overlap
            blockGate.Reset();
            inSampler.Reset();
            var task = System.Threading.Tasks.Task.Run(() => TelemetryCoordinator.Poll());
            Assert.IsTrue(inSampler.Wait(500), "Background task must enter sampler");

            // A second master tick arrives while the slow read is still in flight
            TelemetryCoordinator.Poll();
            blockGate.Set();
            task.Wait();

            Assert.AreEqual(2, sampleCount, "In-flight poll concurrency protection must prevent overlapping reads");
        }

        [TestMethod]
        public void SetDemand_DoesNotQueueRedundantPoll_IfSnapshotIsFresh()
        {
            int sampleCount = 0;
            long mockTicks = 50_000_000;

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    Interlocked.Increment(ref sampleCount);
                    return new TelemetrySnapshot
                    {
                        IsValid = true,
                        CpuUsage = 20,
                        CpuTemp = 55,
                        TimestampTicks = mockTicks,
                        ThermalTimestampTicks = mockTicks
                    };
                },
                fanOnlySampler: null,
                timestampProvider: () => mockTicks);


            // Initially establish demand and sample
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, sampleCount);

            // Demand toggles within 200ms (snapshot is fresh, < 1.0s old)
            mockTicks += (long)(Stopwatch.Frequency * 0.2);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, false);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);

            // Give ThreadPool a short window if anything was queued
            Thread.Sleep(50);
            Assert.AreEqual(1, sampleCount, "Fresh snapshot must prevent queuing duplicate poll on resume");
        }

        [TestMethod]
        public void SharedSnapshotsDeliverToAllConsumersAtOneHz()
        {
            var rawSnapshots = new List<TelemetrySnapshot>();
            var displaySnapshots = new List<TelemetrySnapshot>();
            var displayTimestamps = new List<long>();
            int currentTemp = 50;
            long mockTicks = 100_000_000;

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    currentTemp += 2;
                    return new TelemetrySnapshot
                    {
                        IsValid = true,
                        CpuTemp = currentTemp,
                        GpuTemp = 50,
                        CpuUsage = 20,
                        TimestampTicks = mockTicks,
                        ThermalTimestampTicks = mockTicks
                    };
                },
                fanOnlySampler: null,
                timestampProvider: () => mockTicks);

            void OnRaw(TelemetrySnapshot s) => rawSnapshots.Add(s);
            void OnDisplay(TelemetrySnapshot s)
            {
                displaySnapshots.Add(s);
                displayTimestamps.Add(mockTicks);
            }

            TelemetryCoordinator.SnapshotAvailable += OnRaw;
            TelemetryCoordinator.SnapshotAvailable += OnDisplay;

            try
            {
                // Enable UI demand (MainWindow visible)
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);

                // Initial poll produces first snapshot (Temp = 52)
                TelemetryCoordinator.Poll();
                Assert.HasCount(1, rawSnapshots, "Raw hardware snapshot produced for fan safety");
                Assert.HasCount(1, displaySnapshots, "Initial display tick primes UI display");
                Assert.AreEqual(52, displaySnapshots[0].CpuTemp);

                // 4 rapid hardware samples arrive within 400ms (at 100ms intervals)
                for (int i = 0; i < 4; i++)
                {
                    mockTicks += (long)(Stopwatch.Frequency * 0.1); // +100ms
                    TelemetryCoordinator.Poll();
                }

                // Fan safety received all 5 hardware readings immediately
                Assert.HasCount(1, rawSnapshots, "Fan curves cannot receive separate rapid hardware samples.");
                Assert.AreEqual(52, rawSnapshots.Last().CpuTemp, "Latest raw temperature updated in cache");

                // BUT visual display clock MUST NOT have fired on any of the rapid hardware samples!
                Assert.HasCount(1, displaySnapshots, "Display clock decoupled: visual metrics did NOT flicker during rapid hardware reads");

                // Advance clock by remaining time to reach a full 1,000 ms display tick
                mockTicks += (long)(Stopwatch.Frequency * 0.6); // Total 1.0s elapsed
                TelemetryCoordinator.Poll();

                Assert.HasCount(2, displaySnapshots, "1 Hz display clock delivered next synchronized visual update");
                Assert.AreEqual(54, displaySnapshots[1].CpuTemp, "Visual update consumed the latest cached hardware snapshot");

                // Explicitly check the time between visible metric updates
                double secondsBetweenUpdates = (double)(displayTimestamps[1] - displayTimestamps[0]) / Stopwatch.Frequency;
                Assert.IsGreaterThanOrEqualTo(1.0, secondsBetweenUpdates, $"Visible metric updates must be separated by at least 1.0s (was {secondsBetweenUpdates:F3}s)");
            }
            finally
            {
                TelemetryCoordinator.SnapshotAvailable -= OnRaw;
                TelemetryCoordinator.SnapshotAvailable -= OnDisplay;
            }
        }

        [TestMethod]
        public void HistoricalGraphsReceiveExactlyOneSamplePerSharedSnapshot()
        {
            var graphHistory = new List<float>();
            int currentTemp = 40;
            long mockTicks = 50_000_000;

            TelemetryCoordinator.ConfigureSampler(
                fullSampler: () =>
                {
                    currentTemp += 1;
                    return new TelemetrySnapshot
                    {
                        IsValid = true,
                        CpuTemp = currentTemp,
                        GpuTemp = 45,
                        CpuUsage = 15,
                        TimestampTicks = mockTicks,
                        ThermalTimestampTicks = mockTicks
                    };
                },
                fanOnlySampler: null,
                timestampProvider: () => mockTicks);

            // Simulate HardwareOverlay subscribing to DisplayTick for graph recording
            void OnOverlayDisplayTick(TelemetrySnapshot snapshot)
            {
                graphHistory.Add((float)(snapshot.CpuTemp ?? 0));
            }

            TelemetryCoordinator.SnapshotAvailable += OnOverlayDisplayTick;

            try
            {
                // Enable overlay demand
                TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);

                // Initial poll on startup/show primes graph with 1st point (Temp = 41)
                TelemetryCoordinator.Poll();
                Assert.HasCount(1, graphHistory, "Initial display tick records initial graph sample");
                Assert.AreEqual(41f, graphHistory[0]);

                // Over the next 3 seconds, multiple rapid hardware polls occur (e.g. 3 polls per second = 9 polls)
                for (int second = 1; second <= 3; second++)
                {
                    for (int subPoll = 0; subPoll < 3; subPoll++)
                    {
                        mockTicks += (long)(Stopwatch.Frequency * 0.25); // +250ms
                        TelemetryCoordinator.Poll();
                    }

                    // Advance clock to the 1-second display tick boundary
                    mockTicks += (long)(Stopwatch.Frequency * 0.25); // Completes the full second
                    TelemetryCoordinator.Poll();
                    TelemetryCoordinator.Poll();

                    // Graph must have added exactly ONE sample for this second
                    Assert.HasCount(second + 1, graphHistory, $"Graph history must have exactly {second + 1} samples after second {second}");
                }

                // Total hardware polls: 1 initial + 9 periodic = 10 polls.
                // Graph history must contain strictly 4 samples (initial + 3 display ticks), not 10.
                Assert.HasCount(4, graphHistory, "Historical graphs must receive exactly one sample per display tick regardless of hardware poll bursts");
                // The recorded temperatures must reflect the latest hardware state at each tick
                Assert.AreEqual(41f, graphHistory[0]);
                Assert.AreEqual(42f, graphHistory[1]);
                Assert.AreEqual(43f, graphHistory[2]);
                Assert.AreEqual(44f, graphHistory[3]);
            }
            finally
            {
                TelemetryCoordinator.SnapshotAvailable -= OnOverlayDisplayTick;
            }
        }
    }
}
