using PreySense.GpuPower.Core;

namespace PreySense.GpuPower.Windows;

public sealed class ReadOnlyReader
{
    public Task<IReadOnlyList<PowerSnapshot>> ReadAsync(CancellationToken token = default, bool allowWake = false) =>
        Task.Run(() => NativeGpuMetrics.ReadBatch(token, allowWake), token);
}
