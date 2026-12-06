using System;
using System.Globalization;
using System.Runtime.InteropServices;
using PreySense.Core.Configuration;
using PreySense.Core.Services;

namespace PreySense.Battery;

/// <summary>Outcome reported by Acer WMI event <c>0x0B</c> (<c>byte1</c>).</summary>
public enum BatteryCalibrationEventOutcome
{
    FailedOrInterrupted = 0,
    Succeeded = 1
}

/// <summary>Firmware-reported state from <c>root\WMI:BatteryControl.GetBatteryHealthControlStatus</c>.</summary>
public enum BatteryHealthControlState
{
    Full = 0,
    Optimized = 1,
    Calibration = 2,
    Unsupported = 3,
    Unknown = 4,
    TemporarilyInaccessible = 5
}

/// <summary>
/// Separates WMI class presence, read capability, calibration write qualification,
/// and runtime availability for Acer Battery Calibration.
/// </summary>
public sealed record BatteryCalibrationCapability(
    bool HasBatteryControlWmiClass,
    bool CanReadHealthControlStatus,
    bool IsCalibrationWriteQualified,
    RuntimeCapabilityState RuntimeState,
    string Reason);

/// <summary>Read-only firmware battery-control status snapshot.</summary>
public sealed record BatteryHealthControlReading(
    BatteryHealthControlState State,
    byte? RawStatusByte,
    ushort? ReturnCode,
    bool IsWmiClassPresent,
    string Detail,
    byte? FunctionListMask = null)
{
    /// <summary>
    /// True when <c>GetBatteryHealthControlStatus.uFunctionList</c> advertises bit 1 (<c>0x02</c>),
    /// matching Acer <c>AcerCCAgent</c>'s Battery Calibration capability check.
    /// </summary>
    public bool IsCalibrationSupported => FunctionListMask is { } mask && (mask & 0x02) != 0;
}

/// <summary>Result of a pre-flight check or calibration start attempt.</summary>
public sealed record BatteryCalibrationPreflightResult(
    bool CanStart,
    string Reason);

/// <summary>Result of a calibration start request.</summary>
public sealed record BatteryCalibrationStartResult(
    bool Started,
    BatteryCalibrationCapability Capability,
    BatteryHealthControlReading? Reading,
    string Message);

/// <summary>
/// Dedicated Acer firmware Battery Calibration service.
/// Keeps calibration isolated from <see cref="BatteryControl"/> charge-limit persistence
/// and gates writes until firmware setter parameters and lifecycle are verified.
/// </summary>
public static class BatteryCalibrationService
{
    private static readonly object OperationGate = new();
    private static int _sleepGuardActive;

    private const uint EsContinuous = 0x80000000;
    private const uint EsSystemRequired = 0x00000001;
    private const uint EsDisplayRequired = 0x00000002;
    internal const uint CalibrationExecutionStateFlags = EsContinuous | EsSystemRequired | EsDisplayRequired; // 0x80000003
    internal const uint RestoreExecutionStateFlags = EsContinuous; // 0x80000000

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern uint SetThreadExecutionState(uint esFlags);

    internal static Action<uint> ExecutionStateSetter { get; set; } = flags => SetThreadExecutionState(flags);

    public static bool IsSleepGuardActive => System.Threading.Volatile.Read(ref _sleepGuardActive) == 1;

    public static void AcquireSleepGuard()
    {
        if (System.Threading.Interlocked.Exchange(ref _sleepGuardActive, 1) == 0)
            ExecutionStateSetter(CalibrationExecutionStateFlags);
    }

    public static void ReleaseSleepGuard()
    {
        if (System.Threading.Interlocked.Exchange(ref _sleepGuardActive, 0) == 1)
            ExecutionStateSetter(RestoreExecutionStateFlags);
    }

    public static bool TryParseCalibrationEvent(
        byte category,
        byte subEventId,
        out BatteryCalibrationEventOutcome outcome)
    {
        if (category == 0x0B && subEventId <= 1)
        {
            outcome = subEventId == 1
                ? BatteryCalibrationEventOutcome.Succeeded
                : BatteryCalibrationEventOutcome.FailedOrInterrupted;
            return true;
        }

        outcome = default;
        return false;
    }

    public static void RecordCalibrationStarted(
        Action<Action<PreySenseConfig>>? updateConfig = null,
        Action? acquireSleepGuard = null)
    {
        updateConfig ??= cfg => ConfigurationService.Instance.Update(cfg);
        acquireSleepGuard ??= AcquireSleepGuard;
        updateConfig(cfg => cfg.Battery.CalibrationInProgress = true);
        acquireSleepGuard();
    }

    public static bool HandleCalibrationEvent(
        BatteryCalibrationEventOutcome outcome,
        DateTimeOffset timestampUtc,
        Action<Action<PreySenseConfig>>? updateConfig = null,
        Action? releaseSleepGuard = null)
    {
        updateConfig ??= cfg => ConfigurationService.Instance.Update(cfg);
        releaseSleepGuard ??= ReleaseSleepGuard;

        return ExecuteSerialized(() =>
        {
            bool correlated = false;
            updateConfig(cfg =>
            {
                if (!cfg.Battery.CalibrationInProgress)
                    return;

                cfg.Battery.CalibrationInProgress = false;
                if (outcome == BatteryCalibrationEventOutcome.Succeeded)
                    cfg.Battery.LastCalibratedUtc = timestampUtc;
                correlated = true;
            });
            releaseSleepGuard();
            return correlated;
        });
    }

    public static void HandleCalibrationCancelled(
        Action<Action<PreySenseConfig>>? updateConfig = null,
        Action? releaseSleepGuard = null)
    {
        updateConfig ??= cfg => ConfigurationService.Instance.Update(cfg);
        releaseSleepGuard ??= ReleaseSleepGuard;
        updateConfig(cfg => cfg.Battery.CalibrationInProgress = false);
        releaseSleepGuard();
    }

    /// <summary>
    /// Reconciles persisted <c>CalibrationInProgress</c> against live firmware state.
    /// Clearing the active flag without a confirmed <c>0x0B (byte1=1)</c> event never updates <c>LastCalibratedUtc</c>.
    /// </summary>
    public static void ReconcileFirmwareState(
        BatteryHealthControlState currentState,
        bool persistedCalibrationInProgress,
        Action<Action<PreySenseConfig>>? updateConfig = null,
        Action? acquireSleepGuard = null,
        Action? releaseSleepGuard = null)
    {
        updateConfig ??= cfg => ConfigurationService.Instance.Update(cfg);
        acquireSleepGuard ??= AcquireSleepGuard;
        releaseSleepGuard ??= ReleaseSleepGuard;

        if (currentState == BatteryHealthControlState.Calibration)
        {
            if (!persistedCalibrationInProgress)
                updateConfig(cfg => cfg.Battery.CalibrationInProgress = true);
            acquireSleepGuard();
            return;
        }

        if (persistedCalibrationInProgress &&
            currentState is BatteryHealthControlState.Full or BatteryHealthControlState.Optimized or BatteryHealthControlState.Unsupported)
        {
            updateConfig(cfg => cfg.Battery.CalibrationInProgress = false);
        }
        releaseSleepGuard();
    }

    public static string FormatLastCalibrated(
        DateTimeOffset? lastCalibratedUtc,
        string neverText,
        CultureInfo? culture = null) =>
        lastCalibratedUtc is { } utc
            ? utc.ToLocalTime().ToString("MMM d, yyyy", culture ?? CultureInfo.CurrentUICulture)
            : neverText;

    /// <summary>
    /// Serializes battery charge-limit and calibration operations so concurrent calls cannot interleave.
    /// </summary>
    internal static T ExecuteSerialized<T>(Func<T> action)
    {
        ArgumentNullException.ThrowIfNull(action);
        lock (OperationGate)
            return action();
    }

    public static BatteryHealthControlReading DecodeHealthControlStatus(
        object? uFunctionStatus,
        object? uReturn,
        object? returnValue,
        bool isWmiClassPresent = true,
        object? uFunctionList = null)
    {
        ushort? firmwareReturn = uReturn switch
        {
            ushort us => us,
            byte b => b,
            byte[] bytes when bytes.Length >= 2 => (ushort)(bytes[0] | (bytes[1] << 8)),
            byte[] bytes when bytes.Length == 1 => bytes[0],
            int i when i is >= 0 and <= ushort.MaxValue => (ushort)i,
            uint ui when ui <= ushort.MaxValue => (ushort)ui,
            _ => null
        };

        byte? functionListMask = uFunctionList switch
        {
            byte b => b,
            ushort us when us <= byte.MaxValue => (byte)us,
            int i when i is >= 0 and <= byte.MaxValue => (byte)i,
            uint ui when ui <= byte.MaxValue => (byte)ui,
            byte[] bytes when bytes.Length > 0 => bytes[0],
            _ => null
        };

        bool wmiAccepted = returnValue is null or true or (uint)0 or 0;
        if (!wmiAccepted || (firmwareReturn is not null && firmwareReturn != 0))
        {
            return new(
                BatteryHealthControlState.Unknown,
                RawStatusByte: null,
                ReturnCode: firmwareReturn,
                IsWmiClassPresent: isWmiClassPresent,
                Detail: $"GetBatteryHealthControlStatus returned uReturn={firmwareReturn?.ToString() ?? "null"}, ReturnValue={returnValue ?? "null"}.",
                FunctionListMask: functionListMask);
        }

        byte? statusByte = uFunctionStatus switch
        {
            byte[] bytes when bytes.Length > 1 && bytes[1] == 1 => 2,
            byte[] bytes when bytes.Length > 0 => bytes[0],
            ushort[] ushorts when ushorts.Length > 1 && ushorts[1] == 1 => 2,
            ushort[] ushorts when ushorts.Length > 0 && ushorts[0] <= byte.MaxValue => (byte)ushorts[0],
            byte b => b,
            int i when i is >= 0 and <= byte.MaxValue => (byte)i,
            _ => null
        };

        if (statusByte is null)
        {
            return new(
                BatteryHealthControlState.Unknown,
                RawStatusByte: null,
                ReturnCode: firmwareReturn,
                IsWmiClassPresent: isWmiClassPresent,
                Detail: "GetBatteryHealthControlStatus returned no status byte.",
                FunctionListMask: functionListMask);
        }

        var state = statusByte.Value switch
        {
            0 => BatteryHealthControlState.Full,
            1 => BatteryHealthControlState.Optimized,
            2 => BatteryHealthControlState.Calibration,
            _ => BatteryHealthControlState.Unknown
        };

        string detail = state switch
        {
            BatteryHealthControlState.Full => "Firmware reports Full (100%) mode.",
            BatteryHealthControlState.Optimized => "Firmware reports Optimized (80%) charge-limit mode.",
            BatteryHealthControlState.Calibration => "Firmware reports Battery Calibration mode active.",
            _ => $"Firmware returned unrecognized BatteryControl status byte 0x{statusByte.Value:X2}."
        };

        return new(state, statusByte.Value, firmwareReturn, isWmiClassPresent, detail, functionListMask);
    }

    public static BatteryCalibrationCapability EvaluateCapability(
        BatteryHealthControlReading reading,
        bool isCalibrationWriteQualified = false)
    {
        ArgumentNullException.ThrowIfNull(reading);

        if (!reading.IsWmiClassPresent || reading.State == BatteryHealthControlState.Unsupported)
        {
            return new(
                HasBatteryControlWmiClass: false,
                CanReadHealthControlStatus: false,
                IsCalibrationWriteQualified: false,
                RuntimeState: RuntimeCapabilityState.Unavailable,
                Reason: reading.Detail);
        }

        if (reading.State == BatteryHealthControlState.TemporarilyInaccessible)
        {
            return new(
                HasBatteryControlWmiClass: true,
                CanReadHealthControlStatus: false,
                IsCalibrationWriteQualified: false,
                RuntimeState: RuntimeCapabilityState.TemporarilyInaccessible,
                Reason: reading.Detail);
        }

        bool canRead = reading.State is BatteryHealthControlState.Full
            or BatteryHealthControlState.Optimized
            or BatteryHealthControlState.Calibration;

        if (!isCalibrationWriteQualified)
        {
            string reason = reading.FunctionListMask is { } mask && (mask & 0x02) == 0
                ? $"Firmware BatteryControl uFunctionList (0x{mask:X2}) does not advertise Battery Calibration support."
                : "Battery Calibration is not supported or verified on this firmware.";
            return new(
                HasBatteryControlWmiClass: true,
                CanReadHealthControlStatus: canRead,
                IsCalibrationWriteQualified: false,
                RuntimeState: canRead ? RuntimeCapabilityState.Available : RuntimeCapabilityState.Unavailable,
                Reason: reason);
        }

        return new(
            HasBatteryControlWmiClass: true,
            CanReadHealthControlStatus: canRead,
            IsCalibrationWriteQualified: true,
            RuntimeState: canRead ? RuntimeCapabilityState.Available : RuntimeCapabilityState.TemporarilyInaccessible,
            Reason: reading.Detail);
    }

    public static BatteryCalibrationPreflightResult EvaluatePreflight(
        BatteryPowerReading? powerReading,
        BatteryHealthControlReading? healthReading,
        BatteryCalibrationCapability capability)
    {
        ArgumentNullException.ThrowIfNull(capability);

        if (!capability.HasBatteryControlWmiClass)
            return new(false, "BatteryControl WMI interface is not present on this system.");
        if (capability.RuntimeState == RuntimeCapabilityState.TemporarilyInaccessible)
            return new(false, "BatteryControl WMI interface is temporarily inaccessible.");
        if (!capability.CanReadHealthControlStatus || healthReading is null)
            return new(false, "Firmware battery-control state could not be read.");
        if (healthReading.State == BatteryHealthControlState.Calibration)
            return new(false, "Battery calibration is already active in firmware.");
        if (!capability.IsCalibrationWriteQualified)
            return new(false, capability.Reason);
        if (powerReading is not { } power || power.IsUnsupported || !power.HasBattery)
            return new(false, "No battery detected.");
        if (!power.IsAcConnected)
            return new(false, "Connect AC power before starting battery calibration.");

        return new(true, "Pre-flight checks passed.");
    }

    /// <summary>
    /// Detects whether firmware has exited Calibration mode since the previous snapshot.
    /// Does not claim battery health improved when only the gauge state transitioned.
    /// </summary>
    public static bool HasExitedCalibration(
        BatteryHealthControlState previousState,
        BatteryHealthControlState currentState) =>
        previousState == BatteryHealthControlState.Calibration &&
        currentState is BatteryHealthControlState.Full or BatteryHealthControlState.Optimized;

    /// <summary>
    /// Attempts to start firmware battery calibration. Refuses unless write qualification and
    /// pre-flight checks both pass; never mutates saved <c>Battery.ChargeLimitEnabled</c>.
    /// </summary>
    public static BatteryCalibrationStartResult TryStartCalibration(
        Func<BatteryHealthControlReading> readStatus,
        BatteryPowerReading? powerReading,
        Func<bool>? invokeQualifiedCalibrationWrite = null,
        bool isCalibrationWriteQualified = false)
    {
        ArgumentNullException.ThrowIfNull(readStatus);

        return ExecuteSerialized<BatteryCalibrationStartResult>(() =>
        {
            var initial = readStatus();
            var capability = EvaluateCapability(initial, isCalibrationWriteQualified);
            var preflight = EvaluatePreflight(powerReading, initial, capability);
            if (!preflight.CanStart)
                return new(false, capability, initial, preflight.Reason);

            if (invokeQualifiedCalibrationWrite is null || !invokeQualifiedCalibrationWrite())
                return new(false, capability, initial, "Firmware rejected the battery calibration request.");

            var confirmed = readStatus();
            if (confirmed.State != BatteryHealthControlState.Calibration)
                return new(false, capability, confirmed, "Firmware did not confirm entry into calibration mode.");

            return new(true, capability, confirmed, "Firmware entered battery calibration mode.");
        });
    }

    /// <summary>
    /// Attempts to cancel an active firmware battery calibration cycle via
    /// <c>SetBatteryHealthControl(1, 2, 0, [0,0,0,0,0])</c>. Never mutates saved <c>Battery.ChargeLimitEnabled</c>.
    /// </summary>
    public static BatteryCalibrationStartResult TryStopCalibration(
        Func<BatteryHealthControlReading> readStatus,
        Func<bool>? invokeCalibrationStop = null)
    {
        ArgumentNullException.ThrowIfNull(readStatus);

        return ExecuteSerialized<BatteryCalibrationStartResult>(() =>
        {
            var initial = readStatus();
            var capability = EvaluateCapability(initial, initial.IsCalibrationSupported);
            if (!capability.HasBatteryControlWmiClass)
                return new(false, capability, initial, "BatteryControl WMI interface is not present on this system.");
            if (initial.State != BatteryHealthControlState.Calibration)
                return new(false, capability, initial, "Battery calibration is not currently active in firmware.");
            if (invokeCalibrationStop is null || !invokeCalibrationStop())
                return new(false, capability, initial, "Firmware rejected the battery calibration stop request.");

            var confirmed = readStatus();
            if (confirmed.State == BatteryHealthControlState.Calibration)
                return new(false, capability, confirmed, "Firmware reported calibration still active after stop request.");

            return new(true, capability, confirmed, "Battery calibration cancelled.");
        });
    }
}
