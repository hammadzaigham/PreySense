using System.Diagnostics;
using PreySense.Core.Games;
using PreySense.Mode;

namespace PreySense.Tests.Games;

[TestClass]
public class GameDirectoryScannerTests
{
    [TestMethod]
    public async Task ScannerFiltersUtilityExesGroupsByFolderAndDetectsDuplicates()
    {
        string root = Path.Combine(Path.GetTempPath(), "preysense-scan-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            // Game A with utility exes and excluded redist dir
            string gameADir = Path.Combine(root, "SpaceGame");
            string gameABin = Path.Combine(gameADir, "Binaries", "Win64");
            string redistDir = Path.Combine(gameADir, "_CommonRedist", "vcredist");
            Directory.CreateDirectory(gameABin);
            Directory.CreateDirectory(redistDir);

            string gameAExe = Path.Combine(gameABin, "SpaceGame-Win64-Shipping.exe");
            File.WriteAllBytes(gameAExe, new byte[4096]);
            File.WriteAllBytes(Path.Combine(gameADir, "unins000.exe"), new byte[2048]);
            File.WriteAllBytes(Path.Combine(gameADir, "UnityCrashHandler64.exe"), new byte[2048]);
            File.WriteAllBytes(Path.Combine(gameADir, "EasyAntiCheat_Setup.exe"), new byte[2048]);
            File.WriteAllBytes(Path.Combine(redistDir, "vc_redist.x64.exe"), new byte[8192]);

            // Game B already exists in profiles
            string gameBDir = Path.Combine(root, "AlreadyAdded");
            Directory.CreateDirectory(gameBDir);
            string gameBExe = Path.Combine(gameBDir, "AlreadyAdded.exe");
            File.WriteAllBytes(gameBExe, new byte[2048]);

            var existing = new[]
            {
                new GameProfile { Id = "existing-b", ExecutablePath = gameBExe, DisplayName = "AlreadyAdded" }
            };

            var scanner = new GameDirectoryScanner();
            var candidates = await scanner.ScanAsync([root], existing);

            Assert.HasCount(2, candidates);

            var spaceGame = candidates.Single(c => c.InstallDirectory.Equals(gameADir, StringComparison.OrdinalIgnoreCase));
            Assert.AreEqual(gameAExe, spaceGame.PrimaryExecutablePath);
            Assert.HasCount(1, spaceGame.ExecutablePaths);
            Assert.IsFalse(spaceGame.AlreadyExists);

            var addedGame = candidates.Single(c => c.InstallDirectory.Equals(gameBDir, StringComparison.OrdinalIgnoreCase));
            Assert.IsTrue(addedGame.AlreadyExists);
            Assert.AreEqual("existing-b", addedGame.ExistingProfileId);
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [TestMethod]
    public async Task ScannerSkipsDirectoryJunctionsToPreventLoops()
    {
        string root = Path.Combine(Path.GetTempPath(), "preysense-junction-" + Guid.NewGuid().ToString("N"));
        string targetDir = Path.Combine(root, "RealGame");
        string junctionPath = Path.Combine(targetDir, "LoopJunction");
        Directory.CreateDirectory(targetDir);

        try
        {
            string realExe = Path.Combine(targetDir, "RealGame.exe");
            File.WriteAllBytes(realExe, new byte[1024]);

            // Create a junction pointing back to root (would loop infinitely if followed)
            var psi = new ProcessStartInfo("cmd.exe", $"/c mklink /J \"{junctionPath}\" \"{root}\"")
            {
                CreateNoWindow = true,
                UseShellExecute = false
            };
            using (var proc = Process.Start(psi))
            {
                proc?.WaitForExit(5000);
            }

            var scanner = new GameDirectoryScanner();
            using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(5));
            var candidates = await scanner.ScanAsync([root], cancellationToken: cts.Token);

            Assert.HasCount(1, candidates);
            Assert.AreEqual(realExe, candidates[0].PrimaryExecutablePath);
        }
        finally
        {
            if (Directory.Exists(junctionPath))
            {
                try { Directory.Delete(junctionPath, recursive: false); } catch { }
            }
            if (Directory.Exists(root))
            {
                try { Directory.Delete(root, recursive: true); } catch { }
            }
        }
    }
}
