using System.ComponentModel;
using System.ServiceProcess;
using PreySense.GpuPower.Runtime;
using PreySense.GpuPower.Runtime.Windows;
using PreySense.GpuPower.Windows;

namespace PreySense.Gpu;

public sealed record GpuPowerCapState(
    string AdapterId,
    int MaximumWatts,
    int? EnforcedMilliwatts,
    int? CapMilliwatts,
    bool ManagedCap,
    int MinimumWatts = 5,
    int? UnoverriddenBaselineMilliwatts = null,
    int? HigherPriorityOverrideMilliwatts = null,
    int? HigherPriorityOverrideBank = null);

/// <summary>Applies a driver runtime limit through the verified GPU power transaction API.</summary>
public sealed class GpuPowerCap
{
    private static readonly TimeSpan OperationTimeout = TimeSpan.FromSeconds(15);
    internal static readonly TimeSpan QualifiedContextLifetime = TimeSpan.FromHours(12);
    private static readonly GpuPowerCap Instance = new();

    private readonly Func<bool, IRuntimeTransport> _transportFactory;
    private readonly Func<string> _pcfDriverStatus;
    private readonly TimeProvider _timeProvider;
    private readonly object _contextGate = new();
    private SleepSafePcfContext? _qualifiedContext;

    private GpuPowerCap()
        : this(allowWake => new NativeRuntimeTransport(authorizedExperiment: true, allowWake: allowWake), TimeProvider.System)
    {
    }

    internal GpuPowerCap(Func<bool, IRuntimeTransport> transportFactory, TimeProvider? timeProvider = null,
        Func<string>? pcfDriverStatus = null)
    {
        _transportFactory = transportFactory;
        _pcfDriverStatus = pcfDriverStatus ?? ReadPcfDriverStatus;
        _timeProvider = timeProvider ?? TimeProvider.System;
    }

    public static GpuPowerCap Find() => Instance;

    public SleepSafePcfContext? QualifiedContext
    {
        get
        {
            lock (_contextGate)
                return GetValidQualifiedContextLocked();
        }
    }

    public void InvalidateQualification()
    {
        lock (_contextGate)
            _qualifiedContext = null;
    }

    public GpuPowerCapState Read(bool allowWake = false) =>
        ReadForDiscovery(allowWake, out var reason) ?? throw new InvalidOperationException(reason);

    public GpuPowerCapState? ReadForDiscovery(bool allowWake, out string? unavailableReason)
    {
        unavailableReason = null;
        using var transport = _transportFactory(allowWake);
        using var timeout = new CancellationTokenSource(OperationTimeout);
        var observation = transport.ReadAsync(null, timeout.Token).GetAwaiter().GetResult();
        UpdateQualificationFromObservation(observation);
        if (!observation.Qualification.CanWrite && observation.Qualification.PcfInitializationStatus is int rc)
        {
            unavailableReason = DescribePcfUnavailable(rc, _pcfDriverStatus());
            return null;
        }
        return ToState(observation, managedCap: false);
    }

    // Check the driver only after a failed acquisition. Neither an ACPI device
    // nor a readable NVML power range proves that the PCF driver is available.
    private static string ReadPcfDriverStatus()
    {
        try
        {
            using var driver = new ServiceController("nvpcf");
            return driver.Status.ToString();
        }
        catch (InvalidOperationException ex) when (ex.InnerException is Win32Exception { NativeErrorCode: 1060 })
        {
            return "Missing";
        }
        catch (Exception ex) when (ex is InvalidOperationException or Win32Exception or UnauthorizedAccessException)
        {
            return $"Unknown (0x{ex.HResult:X8})";
        }
    }

    internal static string DescribePcfUnavailable(int rc, string status) => status switch
    {
        "Missing" => $"NVIDIA Platform Controllers and Framework driver (nvpcf) is missing. Install the full NVIDIA laptop driver and restart Windows (PCF rc={rc}).",
        "Stopped" => $"NVIDIA Platform Controllers and Framework driver (nvpcf) is stopped. Check that it is enabled in Device Manager (PCF rc={rc}).",
        _ => $"NVIDIA GPU power control is unavailable (nvpcf: {status}, PCF rc={rc})."
    };

    /// <summary>
    /// Clamps a requested GPU power-cap wattage to the driver-reported range without quantization.
    /// NVML/PCF accept milliwatt-backed integer watts; PreySense must not silently snap to 5 W steps.
    /// </summary>
    public static int ClampRequestedWatts(int watts, int minimumWatts, int maximumWatts)
    {
        int lo = Math.Max(1, minimumWatts);
        int hi = Math.Max(lo, maximumWatts);
        return Math.Clamp(watts, lo, hi);
    }

    public GpuPowerCapState Apply(int watts, Action<GpuPowerCapState>? onLimitsRead = null, GpuPowerCapState? owned = null,
        bool allowWake = false, bool preserveExternalCap = false, CancellationToken cancellationToken = default)
    {
        using var transport = _transportFactory(allowWake);
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        timeout.CancelAfter(OperationTimeout);
        var client = CreateClient(transport);
        var observation = transport.ReadAsync(null, timeout.Token).GetAwaiter().GetResult();
        UpdateQualificationFromObservation(observation);
        var state = ToState(observation, managedCap: false);
        onLimitsRead?.Invoke(state);
        bool isOwned = owned is not null && state.AdapterId == owned.AdapterId &&
            state.CapMilliwatts == owned.CapMilliwatts;
        if (preserveExternalCap && state.CapMilliwatts is > 0 && !isOwned)
            return state;
        if (watts < state.MinimumWatts || watts > state.MaximumWatts)
            throw new InvalidOperationException($"GPU power cap must be between {state.MinimumWatts} and {state.MaximumWatts} W.");
        if (isOwned && state.CapMilliwatts == watts * 1000)
            return state with { ManagedCap = true };

        var result = client.ApplyAuthorizedAsync(state.AdapterId, watts, timeout.Token).GetAwaiter().GetResult();
        if (!result.Success || result.Observation is null)
            throw new InvalidOperationException(result.Details);
        UpdateQualificationFromObservation(result.Observation);
        return ToState(result.Observation, managedCap: true);
    }

    public GpuPowerCapState? Release(GpuPowerCapState? owned = null, bool allowWake = false, bool explicitReset = false,
        CancellationToken cancellationToken = default)
    {
        if (owned is null && !explicitReset)
            return null;
        using var transport = _transportFactory(allowWake);
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        timeout.CancelAfter(OperationTimeout);
        var client = CreateClient(transport);
        var observation = transport.ReadAsync(null, timeout.Token).GetAwaiter().GetResult();
        UpdateQualificationFromObservation(observation);
        var state = ToState(observation, managedCap: false);
        if (!state.CapMilliwatts.HasValue || (owned is not null &&
            (state.AdapterId != owned.AdapterId || state.CapMilliwatts != owned.CapMilliwatts)))
            return state;

        var result = client.ClearAuthorizedAsync(state.AdapterId, timeout.Token).GetAwaiter().GetResult();
        if (!result.Success)
            throw new InvalidOperationException(result.Details);
        if (result.Observation is null)
            throw new InvalidOperationException("GPU power-cap clear did not return verified readback.");
        UpdateQualificationFromObservation(result.Observation, clearedToOriginal: true);
        return ToState(result.Observation, managedCap: false);
    }

    public GpuPowerCapState? TryApplySleepSafe(int watts, out bool adapterAwake, out bool contextStale)
    {
        adapterAwake = false;
        contextStale = false;
        SleepSafePcfContext? ctx;
        lock (_contextGate)
            ctx = GetValidQualifiedContextLocked();

        if (ctx is null || watts < ctx.MinimumWatts || watts > ctx.MaximumWatts)
        {
            contextStale = true;
            return null;
        }

        using var transport = _transportFactory(false);
        using var timeout = new CancellationTokenSource(OperationTimeout);
        var client = CreateClient(transport);
        var result = client.ApplySleepSafeAuthorizedAsync(ctx, watts, timeout.Token).GetAwaiter().GetResult();
        if (result.AppliedInD3)
        {
            int lower = (int)Math.Max(5, Math.Ceiling(ctx.MinimumWatts));
            int upper = (int)Math.Min(999, Math.Floor(ctx.MaximumWatts));
            return new GpuPowerCapState(ctx.Identity, upper, EnforcedMilliwatts: null, CapMilliwatts: watts * 1000,
                ManagedCap: true, MinimumWatts: lower);
        }

        adapterAwake = result.AdapterAwake;
        if (!adapterAwake)
        {
            if (result.State == RuntimeState.ExternalStateChanged)
                InvalidateQualification();
            contextStale = true;
        }
        return null;
    }

    public bool TryReleaseSleepSafe(GpuPowerCapState owned, out bool adapterAwake, out bool contextStale)
    {
        adapterAwake = false;
        contextStale = false;
        SleepSafePcfContext? ctx;
        lock (_contextGate)
            ctx = GetValidQualifiedContextLocked();

        if (ctx is null || ctx.Identity != owned.AdapterId || ctx.OriginalBank5OverrideMw != 0)
        {
            contextStale = true;
            return false;
        }

        using var transport = _transportFactory(false);
        using var timeout = new CancellationTokenSource(OperationTimeout);
        var client = CreateClient(transport);
        var result = client.ClearSleepSafeAuthorizedAsync(ctx, timeout.Token).GetAwaiter().GetResult();
        if (result.AppliedInD3)
            return true;

        adapterAwake = result.AdapterAwake;
        if (!adapterAwake)
        {
            if (result.State == RuntimeState.ExternalStateChanged)
                InvalidateQualification();
            contextStale = true;
        }
        return false;
    }

    private SleepSafePcfContext? GetValidQualifiedContextLocked()
    {
        if (_qualifiedContext is not { } ctx)
            return null;
        if (_timeProvider.GetUtcNow() - ctx.QualifiedUtc > QualifiedContextLifetime)
        {
            _qualifiedContext = null;
            return null;
        }
        return ctx;
    }

    private void UpdateQualificationFromObservation(RuntimeObservation obs, bool clearedToOriginal = false)
    {
        lock (_contextGate)
        {
            if (!obs.Qualification.CanWrite ||
                string.IsNullOrWhiteSpace(obs.Identity) ||
                string.IsNullOrWhiteSpace(obs.Bdf) ||
                obs.MinimumWatts is not (> 0 and decimal min) ||
                obs.MaximumWatts is not decimal max || max < min ||
                obs.PcfRuntimeMw is not uint pcfMw)
            {
                _qualifiedContext = null;
                return;
            }

            string binding = obs.DriverBinding ?? "";
            uint originalOverrideMw;
            if (clearedToOriginal || pcfMw == 0 || pcfMw == uint.MaxValue)
            {
                originalOverrideMw = 0;
            }
            else if (_qualifiedContext is { } existing &&
                     existing.Identity == obs.Identity &&
                     string.Equals(existing.Bdf, obs.Bdf, StringComparison.OrdinalIgnoreCase) &&
                     string.Equals(existing.DriverBinding, binding, StringComparison.OrdinalIgnoreCase) &&
                     existing.Driver == obs.Driver &&
                     existing.Vbios == obs.Vbios)
            {
                originalOverrideMw = existing.OriginalBank5OverrideMw;
            }
            else
            {
                originalOverrideMw = pcfMw;
            }

            _qualifiedContext = new SleepSafePcfContext(
                obs.Identity,
                obs.Bdf,
                binding,
                obs.Driver,
                obs.Vbios,
                min,
                max,
                originalOverrideMw,
                _timeProvider.GetUtcNow());
        }
    }

    private static RuntimeClient CreateClient(IRuntimeTransport transport) =>
        new(transport, new RuntimeRecovery(currentBootSession: BootSession.GetId), RuntimePath.PcfUpstream);

    private static GpuPowerCapState ToState(RuntimeObservation observation, bool managedCap)
    {
        if (!observation.Qualification.CanWrite)
            throw new InvalidOperationException(observation.Qualification.Details);
        if (string.IsNullOrWhiteSpace(observation.Identity) || observation.PcfRuntimeMw is null)
            throw new InvalidOperationException("Could not read PCF Runtime Bank 5 for the bound GPU.");
        if (observation.MinimumWatts is not (> 0 and decimal minimum) ||
            observation.MaximumWatts is not decimal maximum || maximum < minimum)
            throw new InvalidOperationException("PCF Runtime Bank 5 is readable, but NVML did not return the active minimum and maximum power limits.");

        int lower = (int)Math.Max(5, Math.Ceiling(minimum));
        int upper = (int)Math.Min(999, Math.Floor(maximum));
        if (upper < lower)
            throw new InvalidOperationException("The GPU did not report a supported power-cap range.");
        int? enforced = observation.EnforcedWatts is decimal watts
            ? (int)Math.Round(watts * 1000) : null;
        int? cap = observation.PcfRuntimeMw is > 0 and < int.MaxValue
            ? (int)observation.PcfRuntimeMw.Value : null;
        int? baseline = observation.UnoverriddenBaselineMw is > 0 and < int.MaxValue
            ? (int)observation.UnoverriddenBaselineMw.Value : null;
        int? higherOverrideMw = null;
        int? higherOverrideBank = null;
        if (observation.Bank7OverrideMw is > 0 and < int.MaxValue)
        {
            higherOverrideMw = (int)observation.Bank7OverrideMw.Value;
            higherOverrideBank = 7;
        }
        else if (observation.Bank6OverrideMw is > 0 and < int.MaxValue)
        {
            higherOverrideMw = (int)observation.Bank6OverrideMw.Value;
            higherOverrideBank = 6;
        }
        return new(observation.Identity, upper, enforced, cap, managedCap, lower,
            baseline, higherOverrideMw, higherOverrideBank);
    }
}
