using System;
using System.Collections.Generic;
using System.Globalization;
using System.Threading;
using System.Threading.Tasks;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Battery;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Helpers;

namespace PreySense.Tests;

[TestClass]
public sealed class BatteryCalibrationTests
{
    private static BatteryPowerReading MakeAcBatteryReading(bool acConnected = true, bool hasBattery = true) =>
        new(
            PowerWatts: 0.0,
            RateMilliwatts: 0,
            IsAcConnected: acConnected,
            BatteryPercent: 78f,
            State: BatteryPowerState.Idle,
            IsRelativeUnits: false,
            IsUnsupported: !hasBattery,
            HasBattery: hasBattery,
            RemainingMwh: 60_000,
            VoltageMv: 15_400,
            RuntimeSeconds: null);

    [TestMethod]
    [DataRow((byte)0, BatteryHealthControlState.Full, RuntimeCapabilityState.Available)]
    [DataRow((byte)1, BatteryHealthControlState.Optimized, RuntimeCapabilityState.Available)]
    [DataRow((byte)2, BatteryHealthControlState.Calibration, RuntimeCapabilityState.Available)]
    [DataRow((byte)99, BatteryHealthControlState.Unknown, RuntimeCapabilityState.Unavailable)]
    public void DecodeHealthControlStatus_MapsFirmwareBytesAccurately(
        byte rawByte,
        BatteryHealthControlState expectedState,
        RuntimeCapabilityState expectedRuntimeState)
    {
        var reading = BatteryCalibrationService.DecodeHealthControlStatus(
            new byte[] { rawByte, 0 }, (ushort)0, (uint)0, isWmiClassPresent: true);

        Assert.AreEqual(expectedState, reading.State);
        Assert.AreEqual(rawByte, reading.RawStatusByte);
        Assert.AreEqual((ushort)0, reading.ReturnCode);

        var cap = BatteryCalibrationService.EvaluateCapability(reading, isCalibrationWriteQualified: false);
        Assert.IsTrue(cap.HasBatteryControlWmiClass);
        Assert.IsFalse(cap.IsCalibrationWriteQualified);
        Assert.AreEqual(expectedRuntimeState, cap.RuntimeState);
    }

    [TestMethod]
    [DataRow(new byte[] { 0, 0, 0, 0, 0 }, (byte)3, BatteryHealthControlState.Full, true)]
    [DataRow(new byte[] { 1, 0, 0, 0, 0 }, (byte)3, BatteryHealthControlState.Optimized, true)]
    [DataRow(new byte[] { 1, 1, 0, 0, 0 }, (byte)3, BatteryHealthControlState.Calibration, true)]
    [DataRow(new byte[] { 1, 0, 0, 0, 0 }, (byte)1, BatteryHealthControlState.Optimized, false)]
    public void DecodeHealthControlStatus_MultiByteStatusAndFunctionList_QualifiesCalibration(
        byte[] functionStatus,
        byte functionList,
        BatteryHealthControlState expectedState,
        bool expectedCalibrationSupported)
    {
        var reading = BatteryCalibrationService.DecodeHealthControlStatus(
            functionStatus,
            new byte[] { 0, 0 },
            (uint)0,
            isWmiClassPresent: true,
            uFunctionList: functionList);

        Assert.AreEqual(expectedState, reading.State);
        Assert.AreEqual((ushort)0, reading.ReturnCode);
        Assert.AreEqual(expectedCalibrationSupported, reading.IsCalibrationSupported);

        var cap = BatteryCalibrationService.EvaluateCapability(reading, reading.IsCalibrationSupported);
        Assert.AreEqual(expectedCalibrationSupported, cap.IsCalibrationWriteQualified);
    }

    [TestMethod]
    [DataRow((byte)1, (byte)0)]
    [DataRow((byte)1, (byte)1)]
    [DataRow((byte)2, (byte)1)]
    [DataRow((byte)2, (byte)0)]
    public void BuildSetBatteryHealthControlArgs_UsesVerifiedPredatorSenseContract(
        byte expectedMask,
        byte expectedStatus)
    {
        var args = WmiController.BuildSetBatteryHealthControlArgs(expectedMask, expectedStatus);
        Assert.AreEqual((byte)1, args.BatteryNo);
        Assert.AreEqual(expectedMask, args.FunctionMask);
        Assert.AreEqual(expectedStatus, args.FunctionStatus);
        CollectionAssert.AreEqual(new byte[] { 0, 0, 0, 0, 0 }, args.ReservedIn);
    }

    [TestMethod]
    public void EvaluateCapability_SeparatesUnsupportedAndTemporarilyInaccessible()
    {
        var unsupported = new BatteryHealthControlReading(
            BatteryHealthControlState.Unsupported, null, null, IsWmiClassPresent: false, "Missing BatteryControl");
        var unsupportedCap = BatteryCalibrationService.EvaluateCapability(unsupported, isCalibrationWriteQualified: true);
        Assert.IsFalse(unsupportedCap.HasBatteryControlWmiClass);
        Assert.IsFalse(unsupportedCap.CanReadHealthControlStatus);
        Assert.IsFalse(unsupportedCap.IsCalibrationWriteQualified);
        Assert.AreEqual(RuntimeCapabilityState.Unavailable, unsupportedCap.RuntimeState);

        var transient = new BatteryHealthControlReading(
            BatteryHealthControlState.TemporarilyInaccessible, null, null, IsWmiClassPresent: true, "COM timeout");
        var transientCap = BatteryCalibrationService.EvaluateCapability(transient, isCalibrationWriteQualified: true);
        Assert.IsTrue(transientCap.HasBatteryControlWmiClass);
        Assert.IsFalse(transientCap.CanReadHealthControlStatus);
        Assert.IsFalse(transientCap.IsCalibrationWriteQualified);
        Assert.AreEqual(RuntimeCapabilityState.TemporarilyInaccessible, transientCap.RuntimeState);
    }

    [TestMethod]
    public void TryStartCalibration_RejectsUnqualifiedWritesAndDoesNotTouchConfig()
    {
        bool previousChargeLimit = ConfigurationService.Instance.GetCurrent().Battery.ChargeLimitEnabled;
        int writeCalls = 0;

        var result = BatteryCalibrationService.TryStartCalibration(
            () => new BatteryHealthControlReading(BatteryHealthControlState.Optimized, 1, 0, true, "Optimized"),
            MakeAcBatteryReading(acConnected: true, hasBattery: true),
            invokeQualifiedCalibrationWrite: () => { writeCalls++; return true; },
            isCalibrationWriteQualified: false);

        Assert.IsFalse(result.Started);
        Assert.AreEqual(0, writeCalls);
        Assert.IsFalse(result.Capability.IsCalibrationWriteQualified);
        Assert.AreEqual(previousChargeLimit, ConfigurationService.Instance.GetCurrent().Battery.ChargeLimitEnabled);
    }

    [TestMethod]
    public void TryStartCalibration_HandlesPreflightAcceptedRejectedAndDuplicateStarts()
    {
        // Duplicate start prevented when firmware already reports Calibration
        int writeCalls = 0;
        var alreadyRunning = BatteryCalibrationService.TryStartCalibration(
            () => new BatteryHealthControlReading(BatteryHealthControlState.Calibration, 2, 0, true, "Active"),
            MakeAcBatteryReading(),
            () => { writeCalls++; return true; },
            isCalibrationWriteQualified: true);
        Assert.IsFalse(alreadyRunning.Started);
        Assert.AreEqual(0, writeCalls);

        // On battery -> rejected before write
        var onBattery = BatteryCalibrationService.TryStartCalibration(
            () => new BatteryHealthControlReading(BatteryHealthControlState.Full, 0, 0, true, "Full"),
            MakeAcBatteryReading(acConnected: false),
            () => { writeCalls++; return true; },
            isCalibrationWriteQualified: true);
        Assert.IsFalse(onBattery.Started);
        Assert.AreEqual(0, writeCalls);

        // Firmware rejects write
        var rejected = BatteryCalibrationService.TryStartCalibration(
            () => new BatteryHealthControlReading(BatteryHealthControlState.Full, 0, 0, true, "Full"),
            MakeAcBatteryReading(),
            () => false,
            isCalibrationWriteQualified: true);
        Assert.IsFalse(rejected.Started);

        // Firmware accepts and confirms state 2
        int readStep = 0;
        var accepted = BatteryCalibrationService.TryStartCalibration(
            () => (readStep++) == 0
                ? new BatteryHealthControlReading(BatteryHealthControlState.Optimized, 1, 0, true, "Optimized", 3)
                : new BatteryHealthControlReading(BatteryHealthControlState.Calibration, 2, 0, true, "Calibration", 3),
            MakeAcBatteryReading(),
            () => true,
            isCalibrationWriteQualified: true);
        Assert.IsTrue(accepted.Started);
        Assert.AreEqual(BatteryHealthControlState.Calibration, accepted.Reading?.State);
    }

    [TestMethod]
    public void TryStopCalibration_CancelsActiveCalibrationAndPreservesChargeLimit()
    {
        bool previousChargeLimit = ConfigurationService.Instance.GetCurrent().Battery.ChargeLimitEnabled;

        var notActive = BatteryCalibrationService.TryStopCalibration(
            () => new BatteryHealthControlReading(BatteryHealthControlState.Optimized, 1, 0, true, "Optimized", 3),
            () => true);
        Assert.IsFalse(notActive.Started);

        int step = 0;
        var cancelled = BatteryCalibrationService.TryStopCalibration(
            () => (step++) == 0
                ? new BatteryHealthControlReading(BatteryHealthControlState.Calibration, 2, 0, true, "Calibration", 3)
                : new BatteryHealthControlReading(BatteryHealthControlState.Optimized, 1, 0, true, "Optimized", 3),
            () => true);
        Assert.IsTrue(cancelled.Started);
        Assert.AreEqual(BatteryHealthControlState.Optimized, cancelled.Reading?.State);
        Assert.AreEqual(previousChargeLimit, ConfigurationService.Instance.GetCurrent().Battery.ChargeLimitEnabled);
    }

    [TestMethod]
    public void HasExitedCalibration_DetectsFirmwareCompletionTransitions()
    {
        Assert.IsTrue(BatteryCalibrationService.HasExitedCalibration(BatteryHealthControlState.Calibration, BatteryHealthControlState.Full));
        Assert.IsTrue(BatteryCalibrationService.HasExitedCalibration(BatteryHealthControlState.Calibration, BatteryHealthControlState.Optimized));
        Assert.IsFalse(BatteryCalibrationService.HasExitedCalibration(BatteryHealthControlState.Calibration, BatteryHealthControlState.Calibration));
        Assert.IsFalse(BatteryCalibrationService.HasExitedCalibration(BatteryHealthControlState.Optimized, BatteryHealthControlState.Full));
    }

    [TestMethod]
    public async Task ExecuteSerialized_PreventsConcurrentBatteryOperations()
    {
        using var entered = new ManualResetEventSlim(false);
        using var release = new ManualResetEventSlim(false);
        int active = 0;
        int maxConcurrent = 0;

        var first = Task.Run(() => BatteryCalibrationService.ExecuteSerialized(() =>
        {
            int now = Interlocked.Increment(ref active);
            maxConcurrent = Math.Max(maxConcurrent, now);
            entered.Set();
            release.Wait(TimeSpan.FromSeconds(5));
            Interlocked.Decrement(ref active);
            return true;
        }));

        Assert.IsTrue(entered.Wait(TimeSpan.FromSeconds(5)));
        var second = Task.Run(() => BatteryCalibrationService.ExecuteSerialized(() =>
        {
            int now = Interlocked.Increment(ref active);
            maxConcurrent = Math.Max(maxConcurrent, now);
            Interlocked.Decrement(ref active);
            return true;
        }));

        await Task.Delay(50);
        Assert.IsFalse(second.IsCompleted);
        release.Set();
        Assert.IsTrue(await first);
        Assert.IsTrue(await second);
        Assert.AreEqual(1, maxConcurrent);
    }

    [TestMethod]
    [DataRow((byte)0x0B, (byte)1, true, BatteryCalibrationEventOutcome.Succeeded)]
    [DataRow((byte)0x0B, (byte)0, true, BatteryCalibrationEventOutcome.FailedOrInterrupted)]
    [DataRow((byte)0x0B, (byte)2, false, default(BatteryCalibrationEventOutcome))]
    [DataRow((byte)0x08, (byte)1, false, default(BatteryCalibrationEventOutcome))]
    public void TryParseCalibrationEvent_DecodesAcerWmiEvent0x0B(
        byte category,
        byte subEventId,
        bool expectedParsed,
        BatteryCalibrationEventOutcome expectedOutcome)
    {
        bool parsed = BatteryCalibrationService.TryParseCalibrationEvent(category, subEventId, out var outcome);
        Assert.AreEqual(expectedParsed, parsed);
        if (expectedParsed)
            Assert.AreEqual(expectedOutcome, outcome);
    }

    [TestMethod]
    public void CalibrationLifecycle_HandlesSuccessFailureRestartCancellationAndSleepGuard()
    {
        var recordedFlags = new List<uint>();
        var previousSetter = BatteryCalibrationService.ExecutionStateSetter;
        BatteryCalibrationService.ExecutionStateSetter = flags => recordedFlags.Add(flags);
        try
        {
            BatteryCalibrationService.ReleaseSleepGuard();
            recordedFlags.Clear();

            var cfg = new PreySenseConfig();
            var completedAt = new DateTimeOffset(2026, 12, 6, 18, 0, 0, TimeSpan.Zero);

            // Start -> CalibrationInProgress=true + ES_CONTINUOUS|ES_SYSTEM_REQUIRED|ES_DISPLAY_REQUIRED
            BatteryCalibrationService.RecordCalibrationStarted(u => u(cfg));
            Assert.IsTrue(cfg.Battery.CalibrationInProgress);
            Assert.IsNull(cfg.Battery.LastCalibratedUtc);
            Assert.IsTrue(BatteryCalibrationService.IsSleepGuardActive);
            CollectionAssert.AreEqual(new[] { BatteryCalibrationService.CalibrationExecutionStateFlags }, recordedFlags);

            // Restart while firmware still calibrating -> re-acquires sleep guard, preserves LastCalibratedUtc=null
            BatteryCalibrationService.ReleaseSleepGuard();
            recordedFlags.Clear();
            BatteryCalibrationService.ReconcileFirmwareState(
                BatteryHealthControlState.Calibration, cfg.Battery.CalibrationInProgress, u => u(cfg));
            Assert.IsTrue(cfg.Battery.CalibrationInProgress);
            Assert.IsNull(cfg.Battery.LastCalibratedUtc);
            CollectionAssert.AreEqual(new[] { BatteryCalibrationService.CalibrationExecutionStateFlags }, recordedFlags);

            // Active flag clears without 0x0B success event -> clears CalibrationInProgress, releases sleep guard, does NOT set LastCalibratedUtc
            BatteryCalibrationService.ReconcileFirmwareState(
                BatteryHealthControlState.Optimized, cfg.Battery.CalibrationInProgress, u => u(cfg));
            Assert.IsFalse(cfg.Battery.CalibrationInProgress);
            Assert.IsNull(cfg.Battery.LastCalibratedUtc);
            Assert.IsFalse(BatteryCalibrationService.IsSleepGuardActive);
            Assert.AreEqual(BatteryCalibrationService.RestoreExecutionStateFlags, recordedFlags[^1]);

            // Failure event (0x0B, byte1=0) -> clears CalibrationInProgress, releases sleep guard, does NOT set LastCalibratedUtc
            BatteryCalibrationService.RecordCalibrationStarted(u => u(cfg));
            BatteryCalibrationService.HandleCalibrationEvent(
                BatteryCalibrationEventOutcome.FailedOrInterrupted, completedAt, u => u(cfg));
            Assert.IsFalse(cfg.Battery.CalibrationInProgress);
            Assert.IsNull(cfg.Battery.LastCalibratedUtc);
            Assert.IsFalse(BatteryCalibrationService.IsSleepGuardActive);

            // Cancellation -> clears CalibrationInProgress, releases sleep guard, does NOT set LastCalibratedUtc
            BatteryCalibrationService.RecordCalibrationStarted(u => u(cfg));
            BatteryCalibrationService.HandleCalibrationCancelled(u => u(cfg));
            Assert.IsFalse(cfg.Battery.CalibrationInProgress);
            Assert.IsNull(cfg.Battery.LastCalibratedUtc);
            Assert.IsFalse(BatteryCalibrationService.IsSleepGuardActive);

            // Unrelated or stale 0x0B success event with no active calibration -> ignored, LastCalibratedUtc stays null
            Assert.IsFalse(BatteryCalibrationService.HandleCalibrationEvent(
                BatteryCalibrationEventOutcome.Succeeded, completedAt, u => u(cfg)));
            Assert.IsNull(cfg.Battery.LastCalibratedUtc);
            Assert.IsFalse(cfg.Battery.CalibrationInProgress);

            // Confirmed success event (0x0B, byte1=1) -> persists LastCalibratedUtc, clears CalibrationInProgress, releases sleep guard
            BatteryCalibrationService.RecordCalibrationStarted(u => u(cfg));
            Assert.IsTrue(BatteryCalibrationService.HandleCalibrationEvent(
                BatteryCalibrationEventOutcome.Succeeded, completedAt, u => u(cfg)));
            Assert.IsFalse(cfg.Battery.CalibrationInProgress);
            Assert.AreEqual(completedAt, cfg.Battery.LastCalibratedUtc);
            Assert.IsFalse(BatteryCalibrationService.IsSleepGuardActive);
            Assert.AreEqual("Dec 6, 2026", BatteryCalibrationService.FormatLastCalibrated(
                cfg.Battery.LastCalibratedUtc, "Never", CultureInfo.GetCultureInfo("en-US")));
            Assert.AreEqual("Never", BatteryCalibrationService.FormatLastCalibrated(
                null, "Never", CultureInfo.GetCultureInfo("en-US")));

            // Stale 0x0B success event after completion -> does not overwrite existing LastCalibratedUtc
            var laterStaleTime = completedAt.AddHours(2);
            Assert.IsFalse(BatteryCalibrationService.HandleCalibrationEvent(
                BatteryCalibrationEventOutcome.Succeeded, laterStaleTime, u => u(cfg)));
            Assert.AreEqual(completedAt, cfg.Battery.LastCalibratedUtc);

            // Disposing TurboKeyWatcher cannot leave the sleep guard active
            BatteryCalibrationService.AcquireSleepGuard();
            Assert.IsTrue(BatteryCalibrationService.IsSleepGuardActive);
            new TurboKeyWatcher(null).Dispose();
            Assert.IsFalse(BatteryCalibrationService.IsSleepGuardActive);
        }
        finally
        {
            BatteryCalibrationService.ReleaseSleepGuard();
            BatteryCalibrationService.ExecutionStateSetter = previousSetter;
        }
    }
}
