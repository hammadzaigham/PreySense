namespace PreySense.GpuPower.Runtime;

/// <summary>Host applications own the transport lifetime and serialize all their power writers.</summary>
public sealed class RuntimeClient
{
    private readonly IRuntimeTransport transport;
    private readonly RuntimeCoordinator coordinator;

    public RuntimeClient(IRuntimeTransport transport, IRuntimeRecovery recovery, RuntimePath path = RuntimePath.RawF7Only)
    {
        this.transport = transport;
        coordinator = new(transport, recovery, path: path);
    }

    public Task<RuntimeObservation> ReadAsync(string identity, CancellationToken token = default) =>
        transport.ReadAsync(identity, token);

    public Task<NativeGpuPowerLimits> GetNativeGpuPowerLimitsAsync(string? identity = null, CancellationToken token = default) =>
        transport.GetNativeGpuPowerLimitsAsync(identity, token);

    // The caller obtains user authorization before calling this operation.
    public Task<RuntimeResult> ApplyAuthorizedAsync(string identity, decimal watts, CancellationToken token = default) =>
        coordinator.ApplyAsync(identity, watts, token);

    public Task<RuntimeResult> ClearAuthorizedAsync(string identity, CancellationToken token = default) =>
        coordinator.ClearAuthorizedAsync(identity, token);

    public Task<SleepSafeWriteResult> ApplySleepSafeAuthorizedAsync(SleepSafePcfContext context, decimal watts, CancellationToken token = default) =>
        coordinator.ApplySleepSafeAsync(context, watts, token);

    public Task<SleepSafeWriteResult> ClearSleepSafeAuthorizedAsync(SleepSafePcfContext context, CancellationToken token = default) =>
        coordinator.ClearSleepSafeAsync(context, token);
}
