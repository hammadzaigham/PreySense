

namespace PreySense.GpuPower.Runtime;

public interface IRuntimeTransport : IDisposable
{
    Task<RuntimeObservation> ReadAsync(string? identity, CancellationToken token);
    async Task<NativeGpuPowerLimits> GetNativeGpuPowerLimitsAsync(string? identity, CancellationToken token)
    {
        var obs = await ReadAsync(identity, token);
        return new(
            obs.Identity,
            obs.GpuName,
            DateTimeOffset.UtcNow,
            new(obs.EnforcedWatts, "RuntimeObservation.EnforcedWatts",
                obs.EnforcedWatts.HasValue ? TelemetryConfidence.Observed : TelemetryConfidence.Unavailable),
            new(obs.RawF7, "Raw RM 0x2080A632 (0xF7)",
                obs.RawF7 is > 0 and < uint.MaxValue ? TelemetryConfidence.Observed : TelemetryConfidence.Unavailable),
            new(null, "NVML Default Limit", TelemetryConfidence.Unavailable),
            new(obs.MaximumWatts, "NVML Constraints Max",
                obs.MaximumWatts.HasValue ? TelemetryConfidence.Observed : TelemetryConfidence.Unavailable),
            new(obs.MinimumWatts, "NVML Constraints Min",
                obs.MinimumWatts.HasValue ? TelemetryConfidence.Observed : TelemetryConfidence.Unavailable),
            new(null, "PCF V2 Bank 0 Total", TelemetryConfidence.Unavailable),
            new(null, "PCF V2 Bank 0 Target", TelemetryConfidence.Unavailable),
            new(obs.PcfRuntimeMw, "PCF V2 Bank 5 rec+0x80",
                obs.PcfRuntimeMw.HasValue ? TelemetryConfidence.Observed : TelemetryConfidence.Unavailable),
            new(obs.F8, "Raw RM 0x2080A632 (0xF8)",
                obs.F8.HasValue ? TelemetryConfidence.Observed : TelemetryConfidence.Unavailable),
            new(obs.FE, "Raw RM 0x2080A632 (0xFE)",
                obs.FE.HasValue ? TelemetryConfidence.Observed : TelemetryConfidence.Unavailable),
            new(null, "PCF V2 Bank 0 Target + Bank 3 MAGA", TelemetryConfidence.Unavailable),
            new(obs.DrawWatts, "NVML Power Usage",
                obs.DrawWatts.HasValue ? TelemetryConfidence.Observed : TelemetryConfidence.Unavailable));
    }
    Task SetPcfRuntimeAsync(string identity, uint target, CancellationToken token);
    Task SetRawF7Async(string identity, uint target, CancellationToken token);
    Task ClearPcfRuntimeAsync(string identity, CancellationToken token) =>
        throw new NotSupportedException("PCF Runtime clear is unavailable on this transport.");
    Task<SleepSafeWriteResult> SetPcfRuntimeSleepSafeAsync(SleepSafePcfContext context, uint targetMw, CancellationToken token) =>
        Task.FromResult(new SleepSafeWriteResult(RuntimeState.UnsupportedDriver, "Sleep-safe PCF SET is unavailable on this transport.", targetMw, false, false));
    Task<SleepSafeWriteResult> ClearPcfRuntimeSleepSafeAsync(SleepSafePcfContext context, CancellationToken token) =>
        Task.FromResult(new SleepSafeWriteResult(RuntimeState.UnsupportedDriver, "Sleep-safe PCF CLEAR is unavailable on this transport.", null, false, false));
}

public interface IRuntimeRecovery
{
    RecoveryAssessment Inspect();
    void Prepare(string identity, uint target, RuntimeObservation original);
    void Record(RuntimeState state, string details);
}

public enum RuntimePath { RawF7Only, PcfFirst, PcfUpstream }

public sealed class RuntimeCoordinator
{
    private readonly IRuntimeTransport transport;
    private readonly Func<CancellationToken, Task> settle;
    private readonly RuntimePath path;
    private readonly SemaphoreSlim gate = new(1, 1);

    public RuntimeCoordinator(IRuntimeTransport transport, IRuntimeRecovery recovery,
        Func<CancellationToken, Task>? settle = null, RuntimePath path = RuntimePath.RawF7Only)
    {
        this.path = path;
        this.transport = transport;
        _ = recovery;
        this.settle = settle ?? (token => Task.Delay(135, token));
    }

    public async Task<RuntimeResult> ApplyAsync(string identity, decimal watts, CancellationToken token)
    {
        await gate.WaitAsync(token);
        RuntimeObservation? latest = null;
        RuntimeResult Result(RuntimeState state, string details) => new(state, details, watts, latest);
        try
        {
            latest = await ReadBoundAsync(identity, token);
            if (watts <= 0 || watts * 1000m != decimal.Truncate(watts * 1000m) ||
                latest.MaximumWatts is not decimal max || latest.MinimumWatts is not decimal minimum ||
                watts < minimum || watts > max || watts > uint.MaxValue / 1000m)
                return Result(RuntimeState.ExternalConstraint, "Enter a whole-milliwatt target within independently readable GPU minimum and maximum limits.");
            uint target = (uint)(watts * 1000m);
            if (!latest.Qualification.CanWrite)
                return Result(RuntimeState.UnsupportedDriver, latest.Qualification.Details);

            token.ThrowIfCancellationRequested();
            if (path == RuntimePath.RawF7Only)
                await transport.SetRawF7Async(identity, target, token);
            else
                await transport.SetPcfRuntimeAsync(identity, target, token);

            await settle(token);
            latest = await ReadBoundAsync(identity, token, latest);
            if (path == RuntimePath.PcfUpstream && latest.PcfRuntimeMw != target)
                throw new InvalidOperationException("PCF Runtime override readback did not retain the target.");
            return Result(RuntimeState.Verified, "Runtime power cap applied.");
        }
        catch (OperationCanceledException)
        {
            return Result(RuntimeState.Cancelled, "Cancelled.");
        }
        catch (Exception ex) when (ex is not OutOfMemoryException)
        {
            return Result(RuntimeState.TransportUnavailable, ex.Message);
        }
        finally { gate.Release(); }
    }

    public async Task<RuntimeResult> ClearAuthorizedAsync(string identity, CancellationToken token)
    {
        await gate.WaitAsync(token);
        RuntimeObservation? latest = null;
        RuntimeResult Result(RuntimeState state, string details) => new(state, details, null, latest);
        try
        {
            latest = await ReadBoundAsync(identity, token);
            if (!latest.Qualification.CanWrite)
                return Result(RuntimeState.UnsupportedDriver, latest.Qualification.Details);

            token.ThrowIfCancellationRequested();
            await transport.ClearPcfRuntimeAsync(identity, token);
            await settle(token);
            latest = await ReadBoundAsync(identity, token, latest);
            if (latest.PcfRuntimeMw is not (0 or uint.MaxValue))
                throw new InvalidOperationException("PCF Runtime override readback did not verify the clear.");
            return Result(RuntimeState.Verified, "PCF Bank 5 Runtime override cleared.");
        }
        catch (OperationCanceledException)
        {
            return Result(RuntimeState.Cancelled, "Cancelled.");
        }
        catch (Exception ex) when (ex is not OutOfMemoryException)
        {
            return Result(RuntimeState.TransportUnavailable, ex.Message);
        }
        finally { gate.Release(); }
    }

    public async Task<SleepSafeWriteResult> ApplySleepSafeAsync(SleepSafePcfContext context, decimal watts, CancellationToken token)
    {
        await gate.WaitAsync(token);
        try
        {
            if (watts <= 0 || watts * 1000m != decimal.Truncate(watts * 1000m) ||
                watts < context.MinimumWatts || watts > context.MaximumWatts || watts > uint.MaxValue / 1000m)
            {
                return new(RuntimeState.ExternalConstraint,
                    "Enter a whole-milliwatt target within the qualified GPU minimum and maximum limits.",
                    null, AppliedInD3: false, AdapterAwake: false);
            }
            uint target = (uint)(watts * 1000m);
            token.ThrowIfCancellationRequested();
            return await transport.SetPcfRuntimeSleepSafeAsync(context, target, token);
        }
        catch (OperationCanceledException)
        {
            return new(RuntimeState.Cancelled, "Cancelled.", null, AppliedInD3: false, AdapterAwake: false);
        }
        catch (Exception ex) when (ex is not OutOfMemoryException)
        {
            return new(RuntimeState.TransportUnavailable, ex.Message, null, AppliedInD3: false, AdapterAwake: false);
        }
        finally { gate.Release(); }
    }

    public async Task<SleepSafeWriteResult> ClearSleepSafeAsync(SleepSafePcfContext context, CancellationToken token)
    {
        await gate.WaitAsync(token);
        try
        {
            token.ThrowIfCancellationRequested();
            return await transport.ClearPcfRuntimeSleepSafeAsync(context, token);
        }
        catch (OperationCanceledException)
        {
            return new(RuntimeState.Cancelled, "Cancelled.", null, AppliedInD3: false, AdapterAwake: false);
        }
        catch (Exception ex) when (ex is not OutOfMemoryException)
        {
            return new(RuntimeState.TransportUnavailable, ex.Message, null, AppliedInD3: false, AdapterAwake: false);
        }
        finally { gate.Release(); }
    }

    private async Task<RuntimeObservation> ReadBoundAsync(string identity, CancellationToken token, RuntimeObservation? expected = null)
    {
        var result = await transport.ReadAsync(identity, token);
        if (string.IsNullOrWhiteSpace(identity) || result.Identity != identity)
            throw new InvalidOperationException("Physical GPU identity changed or could not be bound.");
        if (expected != null && (result.Driver != expected.Driver || result.Vbios != expected.Vbios ||
            result.MaximumWatts != expected.MaximumWatts))
            throw new InvalidOperationException("Driver, firmware or active maximum changed during the Runtime transaction.");
        return result;
    }
}
