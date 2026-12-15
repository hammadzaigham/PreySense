using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class StartupDiagnosticsTests
{
    [TestMethod]
    public void FutureConfigurationFailure_IsReportableWithoutChangingTheFile()
    {
        string directory = Path.Combine(Path.GetTempPath(), "PreySenseStartup-" + Guid.NewGuid());
        Directory.CreateDirectory(directory);
        try
        {
            string path = Path.Combine(directory, "preysense.json");
            const string original = "{\"SchemaVersion\":999,\"Important\":true}";
            File.WriteAllText(path, original);
            var exception = Assert.Throws<InvalidOperationException>(() => new ConfigurationService(path));
            string report = StartupDiagnostics.CreateReport(exception);
            Assert.Contains(path, report);
            Assert.Contains("SchemaVersion", report);
            Assert.Contains(AppLogger.LogPath, report);
            Assert.Contains(
                $"Configuration SchemaVersion 999 is newer than this build ({PreySenseConfig.CurrentSchemaVersion}). The file was not modified.",
                ReadDebugLog());
            Assert.AreEqual(original, File.ReadAllText(path));
        }
        finally { Directory.Delete(directory, true); }
    }

    [TestMethod]
    public void StartupErrors_AppendToTheExistingDebugLog()
    {
        string token = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds().ToString();
        string first = "First startup error " + token + "A";
        string second = "Second startup error " + token + "B";
        StartupDiagnostics.CreateReport(new Exception(first));
        StartupDiagnostics.CreateReport(new Exception(second));
        string log = ReadDebugLog();
        Assert.Contains(first, log);
        Assert.Contains(second, log);
        Assert.AreEqual("preysense.log", Path.GetFileName(AppLogger.LogPath));
    }
    private static string ReadDebugLog()
    {
        using var stream = new FileStream(AppLogger.LogPath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
        using var reader = new StreamReader(stream);
        return reader.ReadToEnd();
    }
}
