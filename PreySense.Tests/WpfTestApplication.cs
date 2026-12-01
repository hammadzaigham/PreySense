using System.Windows;
using System.Windows.Threading;

namespace PreySense.Tests;

internal static class WpfTestApplication
{
    private static readonly object Gate = new();
    private static Application? _app;

    public static Application Ensure()
    {
        lock (Gate)
        {
            if (Application.Current is { } existing && existing.Dispatcher.Thread.IsAlive)
                return existing;
            if (_app is { } cached && cached.Dispatcher.Thread.IsAlive)
                return cached;

            var ready = new ManualResetEventSlim();
            var thread = new Thread(() =>
            {
                var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
                _app = app;
                ready.Set();
                Dispatcher.Run();
            })
            {
                IsBackground = true,
                Name = "PreySense.Tests.WpfApp"
            };
            thread.SetApartmentState(ApartmentState.STA);
            thread.Start();
            ready.Wait();
            return _app!;
        }
    }

    public static void Invoke(Action action)
    {
        var app = Ensure();
        if (app.Dispatcher.CheckAccess())
            action();
        else
            app.Dispatcher.Invoke(action);
    }
}
