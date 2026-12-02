namespace PreySense.Helpers;

internal sealed class DisplayPowerStateCache(Func<string, int?> query, TimeProvider time)
{
    private readonly object _gate = new();
    private string? _hardwareId;
    private int? _state;
    private long _sampleStarted;

    internal int? Read(string hardwareId)
    {
        lock (_gate)
        {
            long now = time.GetTimestamp();
            if (string.Equals(_hardwareId, hardwareId, StringComparison.OrdinalIgnoreCase)
                && time.GetElapsedTime(_sampleStarted, now) < TimeSpan.FromSeconds(1))
                return _state;

            _state = query(hardwareId);
            _hardwareId = hardwareId;
            _sampleStarted = now;
            return _state;
        }
    }

    internal void Invalidate()
    {
        lock (_gate) _hardwareId = null;
    }
}
