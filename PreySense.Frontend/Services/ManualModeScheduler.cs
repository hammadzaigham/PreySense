using PreySense.Core.Hardware;

namespace PreySense.Frontend.Services;

/// <summary>
/// Applies the first selection immediately and coalesces later selections during
/// each fixed EC settle window. The shared mode gate is held only for an attempt.
/// </summary>
internal sealed class ManualModeScheduler(
    Func<CancellationToken, Task<bool>> tryEnterGate,
    Action exitGate,
    Func<byte, CancellationToken, Task<bool>> needsSwitch,
    Func<byte, Task<bool>> apply,
    Func<TimeSpan, CancellationToken, Task>? delay = null)
{
    private readonly object _sync = new();
    private readonly Func<TimeSpan, CancellationToken, Task> _delay = delay ?? Task.Delay;
    private CancellationTokenSource? _worker;
    private byte? _pending;
    private bool _stopped;

    // Local firmware echoes must stay suppressed even during an empty settle window.
    public bool IsPending { get { lock (_sync) return _worker is not null; } }
    public byte? PendingMode { get { lock (_sync) return _pending; } }

    public Task RequestAsync(byte mode)
    {
        CancellationToken token;
        lock (_sync)
        {
            if (_stopped) return Task.CompletedTask;
            _pending = mode;
            if (_worker is not null) return Task.CompletedTask;
            _worker = new CancellationTokenSource();
            token = _worker.Token;
        }
        return ApplyNextAsync(token, first: true);
    }

    public void Cancel() => Cancel(stop: false);
    public void Stop() => Cancel(stop: true);

    private void Cancel(bool stop)
    {
        CancellationTokenSource? worker;
        lock (_sync)
        {
            _stopped |= stop;
            worker = _worker;
            _worker = null;
            _pending = null;
        }
        worker?.Cancel();
        worker?.Dispose();
    }

    private bool IsCurrent(CancellationToken token, byte mode)
    {
        lock (_sync) return _worker?.Token == token && _pending == mode;
    }

    private async Task ApplyNextAsync(CancellationToken token, bool first)
    {
        bool entered = false;
        byte? selected = null;
        Task? cooldown = null;
        try
        {
            entered = await tryEnterGate(token);
            if (entered)
            {
                // New requests may have replaced the selection while waiting for the gate.
                lock (_sync)
                {
                    if (_worker?.Token != token) return;
                    selected = _pending;
                }
                if (selected is byte mode && await needsSwitch(mode, token) && IsCurrent(token, mode))
                {
                    // Only the first window overlaps the write. Trailing windows start on confirmation.
                    if (first) cooldown = _delay(AcerOperatingModeTiming.TransitionDelay, token);
                    if (await apply(mode) && !first && !token.IsCancellationRequested)
                        cooldown = _delay(AcerOperatingModeTiming.TransitionDelay, token);
                }
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { return; }
        catch (Exception ex) { AppLogger.Error($"Manual mode selection failed: {ex.Message}"); }
        finally
        {
            if (entered) exitGate();
        }

        lock (_sync)
        {
            if (_worker?.Token != token) return;
            if (!entered || _pending == selected) _pending = null;
            if (cooldown is null && !HasNextOrRetireLocked()) return;
        }
        _ = ContinueAsync(token, cooldown);
    }

    private async Task ContinueAsync(CancellationToken token, Task? cooldown)
    {
        if (cooldown is not null)
        {
            try { await cooldown.ConfigureAwait(false); }
            catch (OperationCanceledException) when (token.IsCancellationRequested) { return; }

            lock (_sync)
            {
                if (_worker?.Token != token || !HasNextOrRetireLocked()) return;
            }
        }
        await ApplyNextAsync(token, first: false);
    }

    // Retire atomically with the pending check so a new request always has a worker.
    private bool HasNextOrRetireLocked()
    {
        if (_pending is not null) return true;
        _worker!.Dispose();
        _worker = null;
        return false;
    }
}
