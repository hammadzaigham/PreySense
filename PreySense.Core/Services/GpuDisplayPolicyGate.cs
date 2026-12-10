namespace PreySense.Core.Services;

/// <summary>
/// Serializes read-only DDS display-policy discovery and actual GPU display-mode switches
/// without holding <see cref="HardwareOperationGate"/> during read-only DDS initialization.
/// Lock order when both gates are needed: <see cref="GpuDisplayPolicyGate"/> (outer) -> <see cref="HardwareOperationGate"/> (inner).
/// </summary>
public static class GpuDisplayPolicyGate
{
    private static readonly SemaphoreSlim Gate = new(1, 1);

    public static async Task<IDisposable> EnterAsync(CancellationToken cancellationToken = default)
    {
        await Gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        return new Lease();
    }

    private sealed class Lease : IDisposable
    {
        private int _released;

        public void Dispose()
        {
            if (Interlocked.Exchange(ref _released, 1) == 0)
                Gate.Release();
        }
    }
}
