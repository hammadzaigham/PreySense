using System;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class UpdateCheckFrequencyTests
{
    private sealed class StubHttpHandler(Func<HttpRequestMessage, CancellationToken, Task<HttpResponseMessage>> handler) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken) =>
            handler(request, cancellationToken);
    }

    private const string UpToDateReleaseJson = """
    {
      "tag_name": "v3.1.6",
      "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v3.1.6",
      "assets": [
        { "name": "PreySense.exe", "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.1.6/PreySense.exe", "size": 8192 }
      ]
    }
    """;

    private const string NewerReleaseJson = """
    {
      "tag_name": "v3.2.1",
      "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v3.2.1",
      "assets": [
        { "name": "PreySense.exe", "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.2.1/PreySense.exe", "size": 8192 }
      ]
    }
    """;

    [TestCleanup]
    public void Cleanup()
    {
        UpdateCheckService.TestHandlerFactory = null;
        UpdateCheckService.TestCurrentVersionProvider = null;
        UpdateCheckService.TestIsGameSessionActiveProvider = null;
        UpdateCheckService.TestLauncher = null;
        UpdateCheckService.TestUtcNowProvider = null;
        UpdateCheckService.ResetForTests();
    }

    [TestMethod]
    public void Config_MissingFrequencyInSchemaV4_DefaultsToDaily_AndRoundTripsAllValues()
    {
        const string schemaV4WithoutFreq = """
        {
          "SchemaVersion": 4,
          "General": {
            "Language": "en-US",
            "Theme": "Dark"
          }
        }
        """;

        string tempDir = Path.Combine(Path.GetTempPath(), "PreySenseUpdateFreq_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tempDir);
        try
        {
            string configPath = Path.Combine(tempDir, ConfigurationService.ConfigFileName);
            File.WriteAllText(configPath, schemaV4WithoutFreq);
            using var service = new ConfigurationService(configPath);
            var loaded = service.GetCurrent();
            Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, loaded.SchemaVersion);
            Assert.AreEqual(UpdateCheckFrequency.Daily, loaded.General.UpdateCheckFrequency);

            foreach (var freq in Enum.GetValues<UpdateCheckFrequency>())
            {
                service.Update(c => c.General.UpdateCheckFrequency = freq);
                var reloaded = service.Reload();
                Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, reloaded.SchemaVersion);
                Assert.AreEqual(freq, reloaded.General.UpdateCheckFrequency);
            }

            const string invalidFreqJson = """
            {
              "SchemaVersion": 4,
              "General": {
                "UpdateCheckFrequency": "Hourly"
              }
            }
            """;
            File.WriteAllText(configPath, invalidFreqJson);
            var fallback = service.Reload();
            Assert.AreEqual(UpdateCheckFrequency.Daily, fallback.General.UpdateCheckFrequency);
        }
        finally
        {
            try { Directory.Delete(tempDir, true); } catch { }
        }
    }

    [TestMethod]
    public void GetDelayUntilNextAutoCheck_RespectsAllFrequencies()
    {
        var now = new DateTimeOffset(2026, 12, 1, 12, 0, 0, TimeSpan.Zero);

        var never = new GeneralConfig { UpdateCheckFrequency = UpdateCheckFrequency.Never, LastUpdateCheckUtc = null };
        Assert.IsNull(UpdateCheckService.GetDelayUntilNextAutoCheck(never, now, hasCheckedOnStartup: false));

        var onStartup = new GeneralConfig { UpdateCheckFrequency = UpdateCheckFrequency.OnStartup, LastUpdateCheckUtc = now.AddMinutes(-1) };
        Assert.AreEqual(TimeSpan.Zero, UpdateCheckService.GetDelayUntilNextAutoCheck(onStartup, now, hasCheckedOnStartup: false));
        Assert.IsNull(UpdateCheckService.GetDelayUntilNextAutoCheck(onStartup, now, hasCheckedOnStartup: true));

        var dailyNull = new GeneralConfig { UpdateCheckFrequency = UpdateCheckFrequency.Daily, LastUpdateCheckUtc = null };
        Assert.AreEqual(TimeSpan.Zero, UpdateCheckService.GetDelayUntilNextAutoCheck(dailyNull, now, hasCheckedOnStartup: false));

        var dailyRecent = new GeneralConfig { UpdateCheckFrequency = UpdateCheckFrequency.Daily, LastUpdateCheckUtc = now.AddHours(-10) };
        Assert.AreEqual(TimeSpan.FromHours(14), UpdateCheckService.GetDelayUntilNextAutoCheck(dailyRecent, now, hasCheckedOnStartup: false));

        var dailyDue = new GeneralConfig { UpdateCheckFrequency = UpdateCheckFrequency.Daily, LastUpdateCheckUtc = now.AddHours(-24) };
        Assert.AreEqual(TimeSpan.Zero, UpdateCheckService.GetDelayUntilNextAutoCheck(dailyDue, now, hasCheckedOnStartup: false));

        var weeklyRecent = new GeneralConfig { UpdateCheckFrequency = UpdateCheckFrequency.Weekly, LastUpdateCheckUtc = now.AddDays(-3) };
        Assert.AreEqual(TimeSpan.FromDays(4), UpdateCheckService.GetDelayUntilNextAutoCheck(weeklyRecent, now, hasCheckedOnStartup: false));

        var weeklyDue = new GeneralConfig { UpdateCheckFrequency = UpdateCheckFrequency.Weekly, LastUpdateCheckUtc = now.AddDays(-7) };
        Assert.AreEqual(TimeSpan.Zero, UpdateCheckService.GetDelayUntilNextAutoCheck(weeklyDue, now, hasCheckedOnStartup: false));
    }

    [TestMethod]
    public async Task OnStartupFrequency_ChecksOncePerLaunch_AndSkipsSubsequentStartupCalls()
    {
        var store = ConfigurationService.Instance;
        var originalFreq = store.GetCurrent().General.UpdateCheckFrequency;
        var originalLastCheck = store.GetCurrent().General.LastUpdateCheckUtc;
        int requestCount = 0;

        try
        {
            var fixedNow = new DateTimeOffset(2026, 12, 1, 12, 0, 0, TimeSpan.Zero);
            UpdateCheckService.TestUtcNowProvider = () => fixedNow;
            UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
            UpdateCheckService.TestIsGameSessionActiveProvider = () => false;
            UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((_, _) =>
            {
                Interlocked.Increment(ref requestCount);
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent(UpToDateReleaseJson, Encoding.UTF8, "application/json")
                });
            });

            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = UpdateCheckFrequency.OnStartup;
                c.General.LastUpdateCheckUtc = fixedNow.AddMinutes(-5);
            });

            await UpdateCheckService.CheckForUpdatesOnStartupAsync();
            Assert.AreEqual(1, requestCount);
            Assert.AreEqual(UpdateState.UpToDate, UpdateCheckService.State);

            // Second call in the same launch must not check again.
            await UpdateCheckService.CheckForUpdatesOnStartupAsync();
            Assert.AreEqual(1, requestCount);
        }
        finally
        {
            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = originalFreq;
                c.General.LastUpdateCheckUtc = originalLastCheck;
            });
            store.Flush();
        }
    }

    [TestMethod]
    public async Task ScheduledStartupCheck_RemainsSingleAfterCompletion()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent().General;
        var originalFreq = original.UpdateCheckFrequency;
        var originalLastCheck = original.LastUpdateCheckUtc;
        var originalLastVersion = original.LastUpdateCheckVersion;
        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        int requests = 0;
        using var lifetime = new CancellationTokenSource();
        try
        {
            UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
            UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((_, _) =>
            {
                Interlocked.Increment(ref requests);
                started.TrySetResult();
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent(UpToDateReleaseJson, Encoding.UTF8, "application/json")
                });
            });
            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = UpdateCheckFrequency.OnStartup;
                c.General.LastUpdateCheckUtc = null;
                c.General.LastUpdateCheckVersion = null;
            });
            // Replace delayed schedules repeatedly, then allow only the newest to run.
            for (int i = 0; i < 20; i++)
                UpdateCheckService.StartAutoCheckScheduler(lifetime.Token, TimeSpan.FromMinutes(1));
            UpdateCheckService.StartAutoCheckScheduler(lifetime.Token, TimeSpan.Zero);
            await started.Task.WaitAsync(TimeSpan.FromSeconds(5));
            await UpdateCheckService.CheckForUpdatesOnStartupAsync();
            await Task.Delay(100);
            Assert.AreEqual(1, Volatile.Read(ref requests));
            Assert.AreEqual(UpdateState.UpToDate, UpdateCheckService.State);
        }
        finally
        {
            lifetime.Cancel();
            UpdateCheckService.ResetForTests();
            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = originalFreq;
                c.General.LastUpdateCheckUtc = originalLastCheck;
                c.General.LastUpdateCheckVersion = originalLastVersion;
            });
            store.Flush();
        }
    }

    [TestMethod]
    public async Task WeeklyFrequency_SkipsWithinSevenDays_AndRunsWhenElapsed()
    {
        var store = ConfigurationService.Instance;
        var originalFreq = store.GetCurrent().General.UpdateCheckFrequency;
        var originalLastCheck = store.GetCurrent().General.LastUpdateCheckUtc;
        int requestCount = 0;

        try
        {
            var fixedNow = new DateTimeOffset(2026, 12, 1, 12, 0, 0, TimeSpan.Zero);
            UpdateCheckService.TestUtcNowProvider = () => fixedNow;
            UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
            UpdateCheckService.TestIsGameSessionActiveProvider = () => false;
            UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((_, _) =>
            {
                Interlocked.Increment(ref requestCount);
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent(UpToDateReleaseJson, Encoding.UTF8, "application/json")
                });
            });

            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = UpdateCheckFrequency.Weekly;
                c.General.LastUpdateCheckUtc = fixedNow.AddDays(-6);
            });

            await UpdateCheckService.CheckForUpdatesOnStartupAsync();
            Assert.AreEqual(0, requestCount);

            store.Update(c => c.General.LastUpdateCheckUtc = fixedNow.AddDays(-7).AddMinutes(-1));
            await UpdateCheckService.CheckForUpdatesOnStartupAsync();
            Assert.AreEqual(1, requestCount);
            Assert.AreEqual(fixedNow, store.GetCurrent().General.LastUpdateCheckUtc);
        }
        finally
        {
            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = originalFreq;
                c.General.LastUpdateCheckUtc = originalLastCheck;
            });
            store.Flush();
        }
    }

    [TestMethod]
    public async Task NeverFrequency_SkipsAutoChecks_ButManualCheckStillWorksWithoutAutoDownload()
    {
        var store = ConfigurationService.Instance;
        var originalFreq = store.GetCurrent().General.UpdateCheckFrequency;
        var originalLastCheck = store.GetCurrent().General.LastUpdateCheckUtc;
        int requestCount = 0;

        try
        {
            var fixedNow = new DateTimeOffset(2026, 12, 1, 12, 0, 0, TimeSpan.Zero);
            UpdateCheckService.TestUtcNowProvider = () => fixedNow;
            UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
            UpdateCheckService.TestIsGameSessionActiveProvider = () => false;
            UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((_, _) =>
            {
                Interlocked.Increment(ref requestCount);
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent(NewerReleaseJson, Encoding.UTF8, "application/json")
                });
            });

            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = UpdateCheckFrequency.Never;
                c.General.LastUpdateCheckUtc = null;
            });

            await UpdateCheckService.CheckForUpdatesOnStartupAsync();
            Assert.AreEqual(0, requestCount);
            Assert.AreEqual(UpdateState.Idle, UpdateCheckService.State);

            var manualState = await UpdateCheckService.CheckNowAsync(userInitiated: true);
            Assert.AreEqual(1, requestCount);
            Assert.AreEqual(UpdateState.UpdateAvailable, manualState);
            Assert.IsNull(UpdateCheckService.DownloadedFilePath);
            Assert.AreEqual(fixedNow, store.GetCurrent().General.LastUpdateCheckUtc);
        }
        finally
        {
            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = originalFreq;
                c.General.LastUpdateCheckUtc = originalLastCheck;
            });
            store.Flush();
        }
    }

    [TestMethod]
    public async Task SetUpdateCheckFrequency_AppliesImmediatelyWithoutRestart_AndStaysSilentOnNetworkError()
    {
        var store = ConfigurationService.Instance;
        var originalFreq = store.GetCurrent().General.UpdateCheckFrequency;
        var originalLastCheck = store.GetCurrent().General.LastUpdateCheckUtc;
        var checkStarted = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);

        try
        {
            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = UpdateCheckFrequency.Never;
                c.General.LastUpdateCheckUtc = null;
            });

            UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
            UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((_, _) =>
            {
                checkStarted.TrySetResult();
                throw new HttpRequestException("Simulated offline");
            });

            UpdateCheckService.SetUpdateCheckFrequency(UpdateCheckFrequency.Daily);
            Assert.AreEqual(UpdateCheckFrequency.Daily, store.GetCurrent().General.UpdateCheckFrequency);

            var completed = await Task.WhenAny(checkStarted.Task, Task.Delay(TimeSpan.FromSeconds(5)));
            Assert.AreSame(checkStarted.Task, completed, "Switching to Daily when due should trigger an immediate background check.");

            // Allow background check to finish silently.
            await Task.Delay(100);
            Assert.AreEqual(UpdateState.Failed, UpdateCheckService.State);
            Assert.IsNull(UpdateCheckService.DownloadedFilePath);
        }
        finally
        {
            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = originalFreq;
                c.General.LastUpdateCheckUtc = originalLastCheck;
            });
            store.Flush();
        }
    }

    [TestMethod]
    public async Task NewVersionFirstLaunch_ChecksImmediately_AndFailedCheckReschedulesRetry()
    {
        var now = new DateTimeOffset(2026, 12, 1, 12, 0, 0, TimeSpan.Zero);

        // First launch of a newly installed version must check immediately even if previous version checked recently.
        var upgraded = new GeneralConfig
        {
            UpdateCheckFrequency = UpdateCheckFrequency.Daily,
            LastUpdateCheckUtc = now.AddHours(-1),
            LastUpdateCheckVersion = "3.3.0"
        };
        Assert.AreEqual(TimeSpan.Zero, UpdateCheckService.GetDelayUntilNextAutoCheck(upgraded, now, hasCheckedOnStartup: false, currentVersion: "3.3.2"));

        // Future/skewed timestamp must not block automatic checks.
        var skewed = new GeneralConfig
        {
            UpdateCheckFrequency = UpdateCheckFrequency.Daily,
            LastUpdateCheckUtc = now.AddHours(2),
            LastUpdateCheckVersion = "3.3.2"
        };
        Assert.AreEqual(TimeSpan.Zero, UpdateCheckService.GetDelayUntilNextAutoCheck(skewed, now, hasCheckedOnStartup: false, currentVersion: "3.3.2"));

        // Failed scheduled check must reschedule retry and succeed when network recovers.
        var store = ConfigurationService.Instance;
        var originalFreq = store.GetCurrent().General.UpdateCheckFrequency;
        var originalLastCheck = store.GetCurrent().General.LastUpdateCheckUtc;
        var originalLastVersion = store.GetCurrent().General.LastUpdateCheckVersion;
        var originalRetryDelay = UpdateCheckService.FailedCheckRetryDelay;
        int attempts = 0;
        var recovered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var lifetime = new CancellationTokenSource(TimeSpan.FromSeconds(10));

        try
        {
            UpdateCheckService.FailedCheckRetryDelay = TimeSpan.FromMilliseconds(50);
            UpdateCheckService.TestUtcNowProvider = () => now;
            UpdateCheckService.TestCurrentVersionProvider = () => "3.3.0";
            UpdateCheckService.TestIsGameSessionActiveProvider = () => false;
            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = UpdateCheckFrequency.Daily;
                c.General.LastUpdateCheckUtc = null;
                c.General.LastUpdateCheckVersion = null;
            });
            store.Flush();

            UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((_, _) =>
            {
                int n = Interlocked.Increment(ref attempts);
                if (n == 1)
                    throw new HttpRequestException("Simulated transient offline");
                recovered.TrySetResult();
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent(UpToDateReleaseJson, Encoding.UTF8, "application/json")
                });
            });

            UpdateCheckService.StartAutoCheckScheduler(lifetime.Token, TimeSpan.FromMilliseconds(10));
            var completed = await Task.WhenAny(recovered.Task, Task.Delay(TimeSpan.FromSeconds(5)));
            Assert.AreSame(recovered.Task, completed, "Failed auto-check should reschedule retry and recover.");
            Assert.IsGreaterThanOrEqualTo(2, attempts);
        }
        finally
        {
            UpdateCheckService.FailedCheckRetryDelay = originalRetryDelay;
            store.Update(c =>
            {
                c.General.UpdateCheckFrequency = originalFreq;
                c.General.LastUpdateCheckUtc = originalLastCheck;
                c.General.LastUpdateCheckVersion = originalLastVersion;
            });
            store.Flush();
        }
    }
}
