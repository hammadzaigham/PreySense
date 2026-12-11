using System;
using System.ComponentModel;
using System.Globalization;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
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
    private static readonly object SleepGuardGate = new();
    private static int _sleepGuardActive;
    private static SafePowerRequestHandle? _sleepRequest;

    private const uint PowerRequestContextVersion = 0;
    private const uint PowerRequestContextSimpleString = 0x00000001;
    private const string SleepGuardReason = "PreySense battery calibration is active.";

    private enum PowerRequestType : uint
    {
        DisplayRequired = 0,
        SystemRequired = 1,
        AwayModeRequired = 2,
        ExecutionRequired = 3
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PowerReasonContext
    {
        public uint Version;
        public uint Flags;
        public IntPtr SimpleReasonString;
    }

    private sealed class SafePowerRequestHandle : SafeHandleZeroOrMinusOneIsInvalid
    {
        public SafePowerRequestHandle() : base(ownsHandle: true) { }

        protected override bool ReleaseHandle() => CloseHandle(handle);
    }

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern SafePowerRequestHandle PowerCreateRequest(ref PowerReasonContext context);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern bool PowerSetRequest(SafePowerRequestHandle request, PowerRequestType requestType);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern bool PowerClearRequest(SafePowerRequestHandle request, PowerRequestType requestType);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern bool CloseHandle(IntPtr handle);

    internal static Func<bool> PowerRequestAcquirer { get; set; } = CreateNativePowerRequest;
    internal static Action PowerRequestReleaser { get; set; } = ReleaseNativePowerRequest;

    public static bool IsSleepGuardActive => System.Threading.Volatile.Read(ref _sleepGuardActive) == 1;

    public static void AcquireSleepGuard()
    {
        lock (SleepGuardGate)
            AcquireSleepGuardCore();
    }

    private static void AcquireSleepGuardCore()
    {
        if (_sleepGuardActive == 1)
            return;

        try
        {
            if (!PowerRequestAcquirer())
            {
                AppLogger.Log("Battery calibration sleep prevention could not be enabled.");
                return;
            }

            System.Threading.Volatile.Write(ref _sleepGuardActive, 1);
        }
        catch (Exception ex)
        {
            AppLogger.Log($"Battery calibration sleep prevention failed: {ex.Message}");
        }
    }

    public static void ReleaseSleepGuard()
    {
        lock (SleepGuardGate)
        {
            if (_sleepGuardActive == 0)
                return;

            try
            {
                PowerRequestReleaser();
            }
            catch (Exception ex)
            {
                AppLogger.Log($"Battery calibration sleep prevention could not be released: {ex.Message}");
            }
            finally
            {
                System.Threading.Volatile.Write(ref _sleepGuardActive, 0);
            }
        }
    }

    /// <summary>
    /// Recreates the process power request after resume. Windows may terminate system-required
    /// requests when the user explicitly suspends the computer.
    /// </summary>
    public static void RefreshSleepGuard()
    {
        lock (SleepGuardGate)
        {
            if (_sleepGuardActive == 0)
            {
                AcquireSleepGuardCore();
                return;
            }

            try
            {
                PowerRequestReleaser();
            }
            catch (Exception ex)
            {
                AppLogger.Log($"Battery calibration sleep request refresh cleanup failed: {ex.Message}");
            }
            finally
            {
                System.Threading.Volatile.Write(ref _sleepGuardActive, 0);
            }

            AcquireSleepGuardCore();
        }
    }

    private static bool CreateNativePowerRequest()
    {
        IntPtr reasonString = IntPtr.Zero;
        SafePowerRequestHandle? request = null;
        try
        {
            reasonString = Marshal.StringToHGlobalUni(SleepGuardReason);
            var context = new PowerReasonContext
            {
                Version = PowerRequestContextVersion,
                Flags = PowerRequestContextSimpleString,
                SimpleReasonString = reasonString
            };

            request = PowerCreateRequest(ref context);
            if (request is null || request.IsInvalid)
                throw new Win32Exception(Marshal.GetLastWin32Error(), "PowerCreateRequest failed.");

            if (!PowerSetRequest(request, PowerRequestType.SystemRequired))
                throw new Win32Exception(Marshal.GetLastWin32Error(), "PowerSetRequest(SystemRequired) failed.");

            _sleepRequest = request;
            request = null;
            return true;
        }
        catch (Exception ex)
        {
            AppLogger.Log($"Battery calibration power request creation failed: {ex.Message}");
            return false;
        }
        finally
        {
            request?.Dispose();
            if (reasonString != IntPtr.Zero)
                Marshal.FreeHGlobal(reasonString);
        }
    }

    private static void ReleaseNativePowerRequest()
    {
        var request = _sleepRequest;
        _sleepRequest = null;
        if (request is null)
            return;

        try
        {
            if (!request.IsInvalid && !request.IsClosed &&
                !PowerClearRequest(request, PowerRequestType.SystemRequired))
            {
                int error = Marshal.GetLastWin32Error();
                AppLogger.Log($"Battery calibration PowerClearRequest failed (Win32 {error}).");
            }
        }
        catch (Exception ex)
        {
            AppLogger.Log($"Battery calibration power request cleanup failed: {ex.Message}");
        }
        finally
        {
            request.Dispose();
        }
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

        _ = ExecuteSerialized(() =>
        {
            try
            {
                updateConfig(cfg => cfg.Battery.CalibrationInProgress = true);
            }
            catch (Exception ex)
            {
                AppLogger.Log($"Could not persist active battery calibration state: {ex.Message}");
            }

            try
            {
                acquireSleepGuard();
            }
            catch (Exception ex)
            {
                AppLogger.Log($"Could not enable battery calibration sleep prevention: {ex.Message}");
            }

            return true;
        });
    }

    public static bool HandleCalibrationEvent(
        BatteryCalibrationEventOutcome outcome,
        DateTimeOffset timestampUtc,
        Action<Action<PreySenseConfig>>? updateConfig = null,
        Action? releaseSleepGuard = null,
        Func<BatteryHealthControlReading>? readStatus = null)
    {
        updateConfig ??= cfg => ConfigurationService.Instance.Update(cfg);
        releaseSleepGuard ??= ReleaseSleepGuard;

        return ExecuteSerialized(() =>
        {
            if (readStatus is not null && !HasExitedCalibration(BatteryHealthControlState.Calibration, readStatus().State))
                return false;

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
            if (correlated)
                releaseSleepGuard();
            return correlated;
        });
    }

    /// <summary>Reads and reconciles firmware state atomically with respect to calibration and charge-limit writes.</summary>
    public static (BatteryHealthControlReading Reading, bool CanRestoreChargeLimit) ReconcileLiveFirmwareState(
        Func<BatteryHealthControlReading> readStatus, bool refreshSleepGuard = false)
    {
        ArgumentNullException.ThrowIfNull(readStatus);
        return ExecuteSerialized(() =>
        {
            bool persistedInProgress = true;
            try
            {
                persistedInProgress = ConfigurationService.Instance.GetCurrent().Battery.CalibrationInProgress;
            }
            catch (Exception ex)
            {
                AppLogger.Log($"Could not read persisted battery calibration state: {ex.Message}");
            }

            BatteryHealthControlReading reading;
            try
            {
                reading = readStatus();
            }
            catch (Exception ex)
            {
                reading = new(BatteryHealthControlState.TemporarilyInaccessible, null, null, true,
                    $"BatteryControl status read failed: {ex.Message}");
            }

            ReconcileFirmwareState(reading, persistedInProgress);
            if (refreshSleepGuard && IsSleepGuardActive)
                RefreshSleepGuard();
            return (reading, CanApplyChargeLimit(reading, persistedInProgress));
        });
    }

    public static void HandleCalibrationCancelled(
        Action<Action<PreySenseConfig>>? updateConfig = null,
        Action? releaseSleepGuard = null)
    {
        updateConfig ??= cfg => ConfigurationService.Instance.Update(cfg);
        releaseSleepGuard ??= ReleaseSleepGuard;

        _ = ExecuteSerialized(() =>
        {
            try
            {
                updateConfig(cfg => cfg.Battery.CalibrationInProgress = false);
            }
            catch (Exception ex)
            {
                AppLogger.Log($"Could not persist battery calibration cancellation: {ex.Message}");
            }
            finally
            {
                releaseSleepGuard();
            }

            return true;
        });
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

        _ = ExecuteSerialized(() =>
        {
            if (currentState == BatteryHealthControlState.Calibration)
            {
                if (!persistedCalibrationInProgress)
                {
                    try
                    {
                        updateConfig(cfg => cfg.Battery.CalibrationInProgress = true);
                    }
                    catch (Exception ex)
                    {
                        AppLogger.Log($"Could not persist firmware-reported battery calibration state: {ex.Message}");
                    }
                }

                acquireSleepGuard();
                return true;
            }

            if (currentState is BatteryHealthControlState.Full
                or BatteryHealthControlState.Optimized
                or BatteryHealthControlState.Unsupported)
            {
                if (persistedCalibrationInProgress)
                {
                    try
                    {
                        updateConfig(cfg => cfg.Battery.CalibrationInProgress = false);
                    }
                    catch (Exception ex)
                    {
                        AppLogger.Log($"Could not clear completed battery calibration state: {ex.Message}");
                    }
                }

                releaseSleepGuard();
                return true;
            }

            // Unknown and temporarily inaccessible are not proof that calibration has ended.
            // Preserve the persisted state and any existing sleep request until firmware can be read.
            if (persistedCalibrationInProgress)
                acquireSleepGuard();

            return true;
        });
    }

    /// <summary>
    /// Only restore a saved charge limit when firmware state is readable and stable.
    /// Reapplying the limit while calibration is active can interrupt the firmware cycle.
    /// </summary>
    public static void ReconcileFirmwareState(
        BatteryHealthControlReading reading,
        bool persistedCalibrationInProgress,
        Action<Action<PreySenseConfig>>? updateConfig = null,
        Action? acquireSleepGuard = null,
        Action? releaseSleepGuard = null)
    {
        ArgumentNullException.ThrowIfNull(reading);

        // A present WMI class with a missing status method is not proof that calibration ended.
        if (reading.State == BatteryHealthControlState.Unsupported && reading.IsWmiClassPresent)
        {
            acquireSleepGuard ??= AcquireSleepGuard;
            _ = ExecuteSerialized(() =>
            {
                if (persistedCalibrationInProgress)
                    acquireSleepGuard();
                return true;
            });
            return;
        }

        ReconcileFirmwareState(
            reading.State,
            persistedCalibrationInProgress,
            updateConfig,
            acquireSleepGuard,
            releaseSleepGuard);
    }

    /// <summary>
    /// Only restore a saved charge limit when calibration is inactive or the status class is absent.
    /// An unavailable status method on a present class cannot prove that calibration has ended.
    /// </summary>
    public static bool CanApplyChargeLimit(
        BatteryHealthControlReading reading,
        bool persistedCalibrationInProgress = false)
    {
        ArgumentNullException.ThrowIfNull(reading);

        if (reading.State is BatteryHealthControlState.Full or BatteryHealthControlState.Optimized)
            return true;
        if (reading.State != BatteryHealthControlState.Unsupported)
            return false;
        if (!reading.IsWmiClassPresent)
            return true;

        // Preserve charge-limit support on older WMI implementations unless a calibration
        // is known to be active or its sleep request is still held.
        return !persistedCalibrationInProgress && !IsSleepGuardActive;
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
        bool isCalibrationWriteQualified = false,
        Action? onStarted = null)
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

            onStarted?.Invoke();
            return new(true, capability, confirmed, "Firmware entered battery calibration mode.");
        });
    }

    /// <summary>
    /// Attempts to cancel an active firmware battery calibration cycle via
    /// <c>SetBatteryHealthControl(1, 2, 0, [0,0,0,0,0])</c>. Never mutates saved <c>Battery.ChargeLimitEnabled</c>.
    /// </summary>
    public static BatteryCalibrationStartResult TryStopCalibration(
        Func<BatteryHealthControlReading> readStatus,
        Func<bool>? invokeCalibrationStop = null,
        Action? onStopped = null)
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
            if (!HasExitedCalibration(initial.State, confirmed.State))
                return new(false, capability, confirmed, "Firmware did not confirm exit from calibration mode.");

            onStopped?.Invoke();
            return new(true, capability, confirmed, "Battery calibration cancelled.");
        });
    }
}
