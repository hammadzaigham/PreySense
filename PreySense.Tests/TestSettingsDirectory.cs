namespace PreySense.Tests;

/// <summary>Keep singleton app settings out of build output and user configuration files.</summary>
[TestClass]
public sealed class TestSettingsDirectory
{
    private static string _originalDirectory = null!;
    private static string _settingsDirectory = null!;

    [AssemblyInitialize]
    public static void Initialize(TestContext context)
    {
        _originalDirectory = Directory.GetCurrentDirectory();
        _settingsDirectory = Path.Combine(Path.GetTempPath(), "PreySenseTests-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_settingsDirectory);
        PreySense.Core.Configuration.ConfigurationService.SingletonConfigPath =
            Path.Combine(_settingsDirectory, PreySense.Core.Configuration.ConfigurationService.ConfigFileName);
        Directory.SetCurrentDirectory(_settingsDirectory);
        PreySense.Frontend.Services.StartupTaskService.Current = new IsolatedStartupTaskService();
    }

    private sealed class IsolatedStartupTaskService : PreySense.Frontend.Services.IStartupTaskService
    {
        public bool IsStartupEnabled() => false;
        public bool SetStartupEnabled(bool enable) => false;
        public bool ReconcileExistingTask() => false;
    }

    [AssemblyCleanup]
    public static void Cleanup()
    {
        Directory.SetCurrentDirectory(_originalDirectory);
        // Only remove this run's explicitly created directory, never an app settings folder.
        string tempRoot = Path.GetFullPath(Path.GetTempPath()).TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;
        string settingsPath = Path.GetFullPath(_settingsDirectory);
        if (!settingsPath.StartsWith(tempRoot, StringComparison.OrdinalIgnoreCase) ||
            !Path.GetFileName(settingsPath).StartsWith("PreySenseTests-", StringComparison.Ordinal) ||
            !Directory.Exists(settingsPath))
            return;

        // Windows may briefly keep log/config handles after MainViewModel disposal; retry then allow orphan temps.
        for (int attempt = 0; attempt < 10; attempt++)
        {
            try
            {
                Directory.Delete(settingsPath, recursive: true);
                return;
            }
            catch (IOException) when (attempt < 9)
            {
                Thread.Sleep(50);
            }
            catch (UnauthorizedAccessException) when (attempt < 9)
            {
                Thread.Sleep(50);
            }
            catch (IOException)
            {
                return;
            }
            catch (UnauthorizedAccessException)
            {
                return;
            }
        }
    }
}
