using System.Runtime.InteropServices;

namespace PreySense.Frontend.Services;

internal static class StartupDiagnostics
{
    internal static string CreateReport(Exception exception)
    {
        // Distinct startup failures must not share the logger's rate-limit prefix.
        AppLogger.Error($"{exception.GetType().Name}: {exception.Message}\n" +
            $"PreySense {typeof(App).Assembly.GetName().Version} startup/application failure\n" +
            $"{RuntimeInformation.OSDescription}\n{RuntimeInformation.FrameworkDescription}\n{exception}");
        AppLogger.Flush();
        return "PreySense could not start.\n\n" + exception.Message + "\n\nError log: " + AppLogger.LogPath;
    }
}
