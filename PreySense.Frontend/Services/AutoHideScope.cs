namespace PreySense.Frontend.Services;

/// <summary>
/// Nestable, exception-safe suppression of Dashboard click-away auto-hide
/// (native file dialogs, Dashboard-owned popups that leave process foreground).
/// </summary>
public static class AutoHideScope
{
    private static int _depth;

    public static bool IsSuppressed => Volatile.Read(ref _depth) > 0;

    internal static event Action? ScopeExited;

    public static IDisposable Enter()
    {
        Interlocked.Increment(ref _depth);
        return new Releaser();
    }

    /// <summary>Test-only reset when parallel suites leave a stale depth.</summary>
    internal static void ResetForTests()
    {
        Interlocked.Exchange(ref _depth, 0);
        ScopeExited = null;
    }

    private sealed class Releaser : IDisposable
    {
        private int _disposed;

        public void Dispose()
        {
            if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
            if (Interlocked.Decrement(ref _depth) == 0)
                ScopeExited?.Invoke();
        }
    }
}
