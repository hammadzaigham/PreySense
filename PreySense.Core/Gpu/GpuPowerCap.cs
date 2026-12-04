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
    private static readonly GpuPowerCap Instance = new();

    private GpuPowerCap() { }

    public static GpuPowerCap Find() => Instance;

    public GpuPowerCapState Read(bool allowWake = false)
    {
        using var transport = new NativeRuntimeTransport(authorizedExperiment: true, allowWake: allowWake);
        using var timeout = new CancellationTokenSource(OperationTimeout);
        return ToState(transport.ReadAsync(null, timeout.Token).GetAwaiter().GetResult(), managedCap: false);
    }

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

    public GpuPowerCapState Apply(int watts, Action<GpuPowerCapState>? onLimitsRead = null, GpuPowerCapState? owned = null, bool allowWake = false)
    {
        using var transport = new NativeRuntimeTransport(authorizedExperiment: true, allowWake: allowWake);
        using var timeout = new CancellationTokenSource(OperationTimeout);
        var client = CreateClient(transport);
        var state = ToState(transport.ReadAsync(null, timeout.Token).GetAwaiter().GetResult(), managedCap: false);
        onLimitsRead?.Invoke(state);
        if (watts < state.MinimumWatts || watts > state.MaximumWatts)
            throw new InvalidOperationException($"GPU power cap must be between {state.MinimumWatts} and {state.MaximumWatts} W.");

        var result = client.ApplyAuthorizedAsync(state.AdapterId, watts, timeout.Token).GetAwaiter().GetResult();
        if (!result.Success || result.Observation is null)
            throw new InvalidOperationException(result.Details);
        return ToState(result.Observation, managedCap: true);
    }

    public void Release(GpuPowerCapState? owned = null, bool allowWake = false, bool explicitReset = false)
    {
        if (owned is null && !explicitReset)
            return;
        using var transport = new NativeRuntimeTransport(authorizedExperiment: true, allowWake: allowWake);
        using var timeout = new CancellationTokenSource(OperationTimeout);
        var client = CreateClient(transport);
        var state = ToState(transport.ReadAsync(null, timeout.Token).GetAwaiter().GetResult(), managedCap: false);
        if (!state.CapMilliwatts.HasValue || (owned is not null &&
            (state.AdapterId != owned.AdapterId || state.CapMilliwatts != owned.CapMilliwatts)))
            return;

        var result = client.ClearAuthorizedAsync(state.AdapterId, timeout.Token).GetAwaiter().GetResult();
        if (!result.Success)
            throw new InvalidOperationException(result.Details);
    }

    private static RuntimeClient CreateClient(NativeRuntimeTransport transport) =>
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
