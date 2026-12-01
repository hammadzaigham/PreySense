using System;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using PreySense.Core.Configuration;

namespace PreySense.Tests;

[TestClass]
public class AppLoggerTests
{
    private static string CreateTempDir()
    {
        string path = Path.Combine(Path.GetTempPath(), "PreySense_AppLoggerTests_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(path);
        return path;
    }

    private static string ReadLogText(string path)
    {
        using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
        using var reader = new StreamReader(stream);
        return reader.ReadToEnd();
    }

    private static void SafeDeleteDir(string path)
    {
        try
        {
            if (Directory.Exists(path))
                Directory.Delete(path, recursive: true);
        }
        catch
        {
        }
    }

    [TestMethod]
    public void SeverityFiltering_SkipsDebugByDefault_AndAvoidsFormatting()
    {
        string dir = CreateTempDir();
        try
        {
            using var logger = new RollingFileLogger(dir, rateLimitWindow: TimeSpan.Zero);
            Assert.AreEqual(LogLevel.Information, logger.MinimumLevel);
            Assert.IsFalse(logger.IsDebugEnabled);

            bool factoryCalled = false;
            logger.Log(LogLevel.Debug, "should-not-write");
            if (logger.IsDebugEnabled)
            {
                factoryCalled = true;
                logger.Log(LogLevel.Debug, "expensive");
            }
            logger.Log(LogLevel.Information, "info-entry");
            logger.Log(LogLevel.Warning, "warn-entry");
            logger.Flush(TimeSpan.FromSeconds(2));

            Assert.IsFalse(factoryCalled);
            string content = ReadLogText(logger.ActiveLogFilePath);
            Assert.IsFalse(content.Contains("should-not-write", StringComparison.Ordinal));
            Assert.IsTrue(content.Contains("[INF] info-entry", StringComparison.Ordinal));
            Assert.IsTrue(content.Contains("[WRN] warn-entry", StringComparison.Ordinal));

            logger.MinimumLevel = LogLevel.Debug;
            Assert.IsTrue(logger.IsDebugEnabled);
            logger.Log(LogLevel.Debug, "debug-now-enabled");
            logger.Flush(TimeSpan.FromSeconds(2));

            content = ReadLogText(logger.ActiveLogFilePath);
            Assert.IsTrue(content.Contains("[DBG] debug-now-enabled", StringComparison.Ordinal));
        }
        finally
        {
            SafeDeleteDir(dir);
        }
    }

    [TestMethod]
    public void SingleLogFile_AppendsAcrossRestarts_ConsolidatesLegacyLogs_AndTruncatesOnClear()
    {
        string dir = CreateTempDir();
        try
        {
            string legacyDir = Path.Combine(dir, "logs");
            Directory.CreateDirectory(legacyDir);
            File.WriteAllText(Path.Combine(legacyDir, "preysense.1.log"), "legacy-archived-entry\n");
            File.WriteAllText(Path.Combine(legacyDir, "preysense.log"), "legacy-current-entry\n");
            string unrelatedFile = Path.Combine(dir, "preysense.json");
            File.WriteAllText(unrelatedFile, "{}");

            using (var logger1 = new RollingFileLogger(dir, rateLimitWindow: TimeSpan.Zero))
            {
                logger1.Log(LogLevel.Information, "session-1-entry");
                logger1.Flush(TimeSpan.FromSeconds(2));
            }

            string activePath = Path.Combine(dir, RollingFileLogger.DefaultLogFileName);
            Assert.IsTrue(File.Exists(activePath));
            Assert.IsFalse(Directory.Exists(legacyDir), "Legacy logs subdirectory should be removed after consolidation.");
            long sizeAfterSession1 = new FileInfo(activePath).Length;

            using (var logger2 = new RollingFileLogger(dir, rateLimitWindow: TimeSpan.Zero))
            {
                logger2.Log(LogLevel.Information, "session-2-entry");
                logger2.Flush(TimeSpan.FromSeconds(2));

                string afterReuse = ReadLogText(activePath);
                Assert.IsTrue(afterReuse.Contains("legacy-archived-entry", StringComparison.Ordinal));
                Assert.IsTrue(afterReuse.Contains("legacy-current-entry", StringComparison.Ordinal));
                Assert.IsTrue(afterReuse.Contains("session-1-entry", StringComparison.Ordinal));
                Assert.IsTrue(afterReuse.Contains("session-2-entry", StringComparison.Ordinal));
                Assert.IsGreaterThan(sizeAfterSession1, new FileInfo(activePath).Length);

                logger2.Clear();
                Assert.IsTrue(File.Exists(activePath));
                Assert.AreEqual(0L, new FileInfo(activePath).Length);
                Assert.IsTrue(File.Exists(unrelatedFile), "Clear must never delete unrelated files.");
            }

            var logFiles = Directory.GetFiles(dir, "preysense*.log");
            Assert.HasCount(1, logFiles);
        }
        finally
        {
            SafeDeleteDir(dir);
        }
    }

    [TestMethod]
    public void BoundedSingleFile_TrimsOldestCompleteEntries_AndPreservesChronologicalOrder()
    {
        string dir = CreateTempDir();
        try
        {
            using (var logger = new RollingFileLogger(dir, maxFileBytes: 1200, retainedBytes: 600, rateLimitWindow: TimeSpan.Zero))
            {
                for (int i = 0; i < 40; i++)
                    logger.Log(LogLevel.Information, $"bounded-entry-{i:D2}-" + new string('A', 40));
                logger.Flush(TimeSpan.FromSeconds(3));
            }

            string path = Path.Combine(dir, RollingFileLogger.DefaultLogFileName);
            Assert.IsTrue(File.Exists(path));
            Assert.IsLessThanOrEqualTo(1200L, new FileInfo(path).Length);
            string[] lines = File.ReadAllLines(path);
            Assert.IsTrue(lines.Length > 0);
            Assert.IsFalse(lines.Any(l => l.Contains("bounded-entry-00-", StringComparison.Ordinal)), "Oldest entries should be trimmed.");
            Assert.IsTrue(lines[^1].Contains("bounded-entry-39-", StringComparison.Ordinal), "Newest entry should be preserved.");
        }
        finally
        {
            SafeDeleteDir(dir);
        }
    }

    [TestMethod]
    public void Sanitization_RedactsSecretsPathsAndSerialsInLogsAndRecentIssues()
    {
        string dir = CreateTempDir();
        try
        {
            using var logger = new RollingFileLogger(dir, rateLimitWindow: TimeSpan.Zero);
            logger.Log(LogLevel.Error,
                @"Failed loading C:\Users\TestUser\AppData\Local\PreySense\preysense.json " +
                @"steamgriddb_api_key=sgdb_secret_987654 Authorization: Bearer tok_secret_abc " +
                @"SerialNumber=SN123456789 --api-key cli_secret_xyz");
            logger.Flush(TimeSpan.FromSeconds(2));

            string content = ReadLogText(logger.ActiveLogFilePath);
            Assert.IsFalse(content.Contains("TestUser", StringComparison.OrdinalIgnoreCase));
            Assert.IsFalse(content.Contains("sgdb_secret_987654", StringComparison.Ordinal));
            Assert.IsFalse(content.Contains("tok_secret_abc", StringComparison.Ordinal));
            Assert.IsFalse(content.Contains("SN123456789", StringComparison.Ordinal));
            Assert.IsFalse(content.Contains("cli_secret_xyz", StringComparison.Ordinal));

            var recent = logger.GetRecentWarningsAndErrors(5);
            Assert.HasCount(1, recent);
            Assert.IsFalse(recent[0].Contains("sgdb_secret_987654", StringComparison.Ordinal));
            Assert.IsFalse(recent[0].Contains("TestUser", StringComparison.OrdinalIgnoreCase));
        }
        finally
        {
            SafeDeleteDir(dir);
        }
    }

    [TestMethod]
    public async Task ConcurrentLogging_AndBoundedOverflow_NeverDeadlocksOrThrows()
    {
        string dir = CreateTempDir();
        try
        {
            using var logger = new RollingFileLogger(dir, queueCapacity: 32, rateLimitWindow: TimeSpan.Zero);
            var tasks = Enumerable.Range(0, 8).Select(worker => Task.Run(() =>
            {
                for (int i = 0; i < 100; i++)
                    logger.Log(LogLevel.Information, $"worker-{worker}-msg-{i}");
            })).ToArray();

            await Task.WhenAll(tasks);
            Assert.IsTrue(logger.Flush(TimeSpan.FromSeconds(5)));

            string content = ReadLogText(logger.ActiveLogFilePath);
            Assert.IsFalse(string.IsNullOrWhiteSpace(content));
        }
        finally
        {
            SafeDeleteDir(dir);
        }
    }

    [TestMethod]
    public void WriteFailures_FallBackGracefullyAndNeverThrow()
    {
        string tempRoot = CreateTempDir();
        string fileBlockingPrimaryDir = Path.Combine(tempRoot, "not-a-directory");
        File.WriteAllText(fileBlockingPrimaryDir, "occupy-path");
        string fallbackDir = Path.Combine(tempRoot, "fallback-logs");

        try
        {
            using var logger = new RollingFileLogger(fileBlockingPrimaryDir, fallbackDir, rateLimitWindow: TimeSpan.Zero);
            logger.Log(LogLevel.Error, "fallback-write-test");
            Assert.IsTrue(logger.Flush(TimeSpan.FromSeconds(2)));

            Assert.AreEqual(fallbackDir, logger.ActiveDirectory);
            Assert.IsTrue(File.Exists(logger.ActiveLogFilePath));
            Assert.IsTrue(ReadLogText(logger.ActiveLogFilePath).Contains("fallback-write-test", StringComparison.Ordinal));

            // Both primary and fallback blocked: must not throw.
            string blockedFallback = Path.Combine(tempRoot, "also-blocked");
            File.WriteAllText(blockedFallback, "occupy");
            using var disabledLogger = new RollingFileLogger(fileBlockingPrimaryDir, blockedFallback, rateLimitWindow: TimeSpan.Zero);
            disabledLogger.Log(LogLevel.Error, "unwritable-sink-entry");
            Assert.IsTrue(disabledLogger.Flush(TimeSpan.FromSeconds(2)));
        }
        finally
        {
            SafeDeleteDir(tempRoot);
        }
    }

    [TestMethod]
    public void RateLimiting_SuppressesRepeatedWarnings_AndClearRemovesLogs()
    {
        string dir = CreateTempDir();
        try
        {
            DateTimeOffset now = new(2026, 1, 1, 0, 0, 0, TimeSpan.Zero);
            using var logger = new RollingFileLogger(
                dir,
                rateLimitWindow: TimeSpan.FromSeconds(10),
                utcNow: () => now);

            for (int i = 0; i < 5; i++)
                logger.Log(LogLevel.Warning, "repeated-ec-warning");

            now = now.AddSeconds(15);
            logger.Log(LogLevel.Warning, "repeated-ec-warning");
            logger.Flush(TimeSpan.FromSeconds(2));

            string content = ReadLogText(logger.ActiveLogFilePath);
            Assert.IsTrue(content.Contains("(suppressed 4 similar)", StringComparison.Ordinal));

            logger.Clear();
            string clearedPath = Path.Combine(dir, RollingFileLogger.DefaultLogFileName);
            Assert.IsTrue(File.Exists(clearedPath));
            Assert.AreEqual(0L, new FileInfo(clearedPath).Length);
            Assert.IsEmpty(logger.GetRecentWarningsAndErrors(5));
        }
        finally
        {
            SafeDeleteDir(dir);
        }
    }

    [TestMethod]
    public void ConfigDefault_DebugLoggingIsFalse()
    {
        var config = new PreySenseConfig();
        Assert.IsFalse(config.General.DebugLogging);
    }
}
