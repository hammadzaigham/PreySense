using System.Diagnostics;
using System.IO;
using PreySense.Helpers;

namespace PreySense.Tests;

[TestClass]
[TestCategory("Hardware")]
[DoNotParallelize]
public class AdvancedOptimusGameHardwareTests
{
    [TestMethod]
    public async Task AutomaticModeRoutesExternalGameToNvidiaAndReturnsAfterExit()
    {
        string? executable = Environment.GetEnvironmentVariable("PREYSENSE_OPTIMUS_GAME_EXE");
        if (string.IsNullOrWhiteSpace(executable))
            Assert.Inconclusive("Set PREYSENSE_OPTIMUS_GAME_EXE to an installed game executable known to trigger Automatic Optimus.");

        var file = new FileInfo(executable);
        Assert.IsTrue(file.Exists && file.Extension.Equals(".exe", StringComparison.OrdinalIgnoreCase),
            "The opt-in workload must be an existing game executable.");
        Assert.IsTrue(IsProcessRunning("PreySense"),
            "Start PreySense, minimize it to the tray and disable the overlay before the test.");
        Assert.IsFalse(IsProcessRunning(Path.GetFileNameWithoutExtension(file.Name)),
            "Close the game before starting the test.");
        string? startAdapter = ReadInternalAdapter();
        Assert.IsFalse(string.IsNullOrWhiteSpace(startAdapter), "Windows could not identify the internal panel.");
        Assert.IsFalse(IsNvidia(startAdapter), "Start in NVIDIA Automatic mode with the panel on the iGPU.");

        using var game = Process.Start(new ProcessStartInfo(file.FullName)
        {
            WorkingDirectory = file.DirectoryName!,
            UseShellExecute = true
        });
        Assert.IsNotNull(game);
        try
        {
            Assert.IsTrue(await WaitForAsync(() => !game.HasExited && IsNvidia(ReadInternalAdapter()), TimeSpan.FromSeconds(90)),
                "The internal panel did not move to NVIDIA while the game was running.");
            if (!game.HasExited)
                game.CloseMainWindow();
            Assert.IsTrue(await WaitForAsync(() => game.HasExited, TimeSpan.FromSeconds(60)),
                "The game did not exit after its normal close was requested.");
            Assert.IsTrue(await WaitForAsync(() => string.Equals(ReadInternalAdapter(), startAdapter,
                StringComparison.OrdinalIgnoreCase), TimeSpan.FromSeconds(60)),
                "The internal panel did not return to its original integrated adapter.");
        }
        finally
        {
            if (!game.HasExited)
                game.CloseMainWindow();
        }
    }

    private static string? ReadInternalAdapter()
    {
        DisplayManager.InvalidatePrimaryDisplayGpuNameCache();
        return DisplayManager.GetInternalDisplayGpuName();
    }

    private static bool IsNvidia(string? adapter) =>
        adapter?.Contains("NVIDIA", StringComparison.OrdinalIgnoreCase) == true;

    private static bool IsProcessRunning(string name)
    {
        var processes = Process.GetProcessesByName(name);
        foreach (var process in processes)
            process.Dispose();
        return processes.Length != 0;
    }

    private static async Task<bool> WaitForAsync(Func<bool> check, TimeSpan timeout)
    {
        long start = Stopwatch.GetTimestamp();
        do
        {
            if (check()) return true;
            await Task.Delay(500);
        } while (Stopwatch.GetElapsedTime(start) < timeout);
        return false;
    }
}
