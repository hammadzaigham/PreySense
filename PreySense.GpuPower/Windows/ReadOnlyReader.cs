using PreySense.GpuPower.Core;

namespace PreySense.GpuPower.Windows;

public sealed class ReadOnlyReader
{
    public Task<IReadOnlyList<PowerSnapshot>> ReadAsync(CancellationToken token = default) =>
        Task.Run(() => NativeGpuMetrics.ReadBatch(token), token);
}
