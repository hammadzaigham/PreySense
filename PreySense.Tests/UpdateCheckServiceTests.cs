using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Runtime.ExceptionServices;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Documents;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;
using PreySense.Frontend.Views;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class UpdateCheckServiceTests
{
    private sealed class StubHttpHandler(Func<HttpRequestMessage, CancellationToken, Task<HttpResponseMessage>> handler) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken) =>
            handler(request, cancellationToken);
    }

    [TestCleanup]
    public void Cleanup()
    {
        UpdateCheckService.TestHandlerFactory = null;
        UpdateCheckService.TestCurrentVersionProvider = null;
        UpdateCheckService.TestIsGameSessionActiveProvider = null;
        UpdateCheckService.TestLauncher = null;
        UpdateCheckService.ResetForTests();
    }

    private readonly record struct AccessRuleSnapshot(
        string PrincipalSid,
        FileSystemRights Rights,
        AccessControlType ControlType,
        InheritanceFlags Inheritance,
        PropagationFlags Propagation,
        bool IsInherited);

    private readonly record struct AccessControlSnapshot(
        bool AreAccessRulesProtected,
        AccessRuleSnapshot[] Rules);

    /// <summary>
    /// Captures DACL protection and explicit/inherited ACEs by SID. Ignores SDDL control-flag
    /// serialization differences such as the auto-inherited (AI) marker on hosted runners.
    /// </summary>
    private static AccessControlSnapshot SnapshotAccessControl(FileSecurity security)
    {
        var rules = security.GetAccessRules(includeExplicit: true, includeInherited: true, typeof(SecurityIdentifier))
            .Cast<FileSystemAccessRule>()
            .Select(rule => new AccessRuleSnapshot(
                rule.IdentityReference.Value,
                rule.FileSystemRights,
                rule.AccessControlType,
                rule.InheritanceFlags,
                rule.PropagationFlags,
                rule.IsInherited))
            .OrderBy(rule => rule.PrincipalSid, StringComparer.Ordinal)
            .ThenBy(rule => (int)rule.Rights)
            .ThenBy(rule => (int)rule.ControlType)
            .ThenBy(rule => (int)rule.Inheritance)
            .ThenBy(rule => (int)rule.Propagation)
            .ThenBy(rule => rule.IsInherited)
            .ToArray();
        return new AccessControlSnapshot(security.AreAccessRulesProtected, rules);
    }

    private static void AssertAccessControlEquivalent(
        AccessControlSnapshot expected,
        AccessControlSnapshot actual,
        string context)
    {
        Assert.AreEqual(expected.AreAccessRulesProtected, actual.AreAccessRulesProtected,
            $"DACL protection mismatch. {context}");
        Assert.HasCount(expected.Rules.Length, actual.Rules,
            $"DACL ACE count mismatch. {context}");
        for (int i = 0; i < expected.Rules.Length; i++)
        {
            Assert.AreEqual(expected.Rules[i], actual.Rules[i],
                $"DACL ACE[{i}] mismatch (principal/rights/type/inheritance). {context}");
        }
    }

    [TestMethod]
    public void ParseRelease_ComparesSemanticVersionsAndFiltersDraftOrPrerelease()
    {
        string json = """
        {
          "tag_name": "v3.2.0",
          "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v3.2.0",
          "published_at": "2026-11-30T12:00:00Z",
          "body": "## Highlights\n- Faster updates",
          "draft": false,
          "prerelease": false,
          "assets": [
            { "name": "notes.txt", "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.2.0/notes.txt", "size": 100 },
            { "name": "PreySense.exe", "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.2.0/PreySense.exe", "size": 8192, "digest": "sha256:abcd" }
          ]
        }
        """;

        var info = UpdateCheckService.ParseRelease(json, "3.1.6", out bool upToDate, out string? error);
        Assert.IsNull(error);
        Assert.IsFalse(upToDate);
        Assert.IsNotNull(info);
        Assert.AreEqual(new Version(3, 2, 0, 0), info.Version);
        Assert.AreEqual("PreySense.exe", info.AssetName);
        Assert.AreEqual("abcd", info.ExpectedSha256);

        var same = UpdateCheckService.ParseRelease(json, "3.2.0", out bool sameUpToDate, out string? sameErr);
        Assert.IsNull(same);
        Assert.IsNull(sameErr);
        Assert.IsTrue(sameUpToDate);

        string preJson = json.Replace("\"prerelease\": false", "\"prerelease\": true", StringComparison.Ordinal);
        var pre = UpdateCheckService.ParseRelease(preJson, "3.1.6", out bool preUpToDate, out string? preErr);
        Assert.IsNull(pre);
        Assert.IsNull(preErr);
        Assert.IsTrue(preUpToDate);
    }

    [TestMethod]
    [DataRow("3.3.4", "v3.3.4.0", false)]
    [DataRow("3.3.4.0", "v3.3.4", false)]
    [DataRow("3.3.4", "v3.3.4.1", true)]
    [DataRow("3.3.4.1", "v3.3.4.1", false)]
    [DataRow("3.3.4.1", "v3.3.5", true)]
    public void ParseRelease_OrdersRegularVersionsAndHotfixes(string installed, string tag, bool updateExpected)
    {
        string json = $$"""
            {"tag_name":"{{tag}}","assets":[{"name":"PreySense.exe",
            "browser_download_url":"https://github.com/hammadzaigham/PreySense/releases/download/{{tag}}/PreySense.exe"}]}
            """;
        var release = UpdateCheckService.ParseRelease(json, installed, out bool upToDate, out string? error);
        Assert.IsNull(error);
        Assert.AreEqual(updateExpected, release is not null);
        Assert.AreEqual(!updateExpected, upToDate);
    }

    [TestMethod]
    public void InstalledVersion_DoesNotReofferItsOwnRelease()
    {
        var version = typeof(UpdateCheckService).Assembly.GetName().Version!;
        string tagVersion = version.Revision == 0 ? version.ToString(3) : version.ToString();
        var release = UpdateCheckService.ParseRelease(
            $$"""{"tag_name":"v{{tagVersion}}"}""", UpdateCheckService.CurrentVersion, out bool upToDate, out string? error);
        Assert.IsNull(release);
        Assert.IsNull(error);
        Assert.IsTrue(upToDate);
    }

    [TestMethod]
    public void ParseRelease_RejectsMissingOrUntrustedAsset()
    {
        string badHost = """
        {
          "tag_name": "v3.2.0",
          "assets": [
            { "name": "PreySense.exe", "browser_download_url": "https://evil.example.com/PreySense.exe", "size": 8192 }
          ]
        }
        """;
        var info = UpdateCheckService.ParseRelease(badHost, "3.1.6", out _, out string? err);
        Assert.IsNull(info);
        Assert.IsNotNull(err);
    }

    [TestMethod]
    public async Task CheckNowAsync_HandlesRateLimitAndDeduplicatesConcurrentCalls()
    {
        int calls = 0;
        UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
        UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler(async (_, ct) =>
        {
            Interlocked.Increment(ref calls);
            await Task.Delay(40, ct);
            return new HttpResponseMessage(HttpStatusCode.TooManyRequests);
        });

        var t1 = UpdateCheckService.CheckNowAsync(userInitiated: true);
        var t2 = UpdateCheckService.CheckNowAsync(userInitiated: true);
        var download = UpdateCheckService.DownloadUpdateAsync();
        Assert.AreNotSame(t1, download);
        var results = await Task.WhenAll(t1, t2);
        Assert.AreEqual(UpdateState.Failed, results[0]);
        Assert.AreEqual(UpdateState.Failed, results[1]);
        Assert.AreEqual(1, calls);
        Assert.AreEqual(UpdateState.Failed, await download);
    }

    [TestMethod]
    public void VerifyDownloadedPackageRejectsMissingDigest()
    {
        string path = Path.GetTempFileName();
        try
        {
            byte[] bytes = new byte[8192];
            bytes[0] = (byte)'M';
            bytes[1] = (byte)'Z';
            File.WriteAllBytes(path, bytes);
            Assert.IsNotNull(UpdateCheckService.VerifyDownloadedPackage(path, null));
        }
        finally { File.Delete(path); }
    }

    [TestMethod]
    public async Task DownloadUpdateAsync_VerifiesPeHeaderAndSha256_AndRejectsMismatch()
    {
        byte[] payload = new byte[8192];
        payload[0] = (byte)'M';
        payload[1] = (byte)'Z';
        string sha = Convert.ToHexString(SHA256.HashData(payload)).ToLowerInvariant();

        string releaseJson = $$"""
        {
          "tag_name": "v3.2.0",
          "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v3.2.0",
          "body": "# PreySense v3.2.0\n- Verified download",
          "assets": [
            {
              "name": "PreySense.exe",
              "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.2.0/PreySense.exe",
              "size": {{payload.Length}},
              "digest": "sha256:{{sha}}"
            }
          ]
        }
        """;

        UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
        UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((req, _) =>
        {
            if (req.RequestUri!.AbsoluteUri.Contains("/releases/latest", StringComparison.Ordinal))
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(releaseJson, Encoding.UTF8, "application/json") });
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(payload) });
        });

        Assert.AreEqual(UpdateState.UpdateAvailable, await UpdateCheckService.CheckNowAsync());
        Assert.AreEqual(UpdateState.ReadyToInstall, await UpdateCheckService.DownloadUpdateAsync());
        Assert.IsTrue(File.Exists(UpdateCheckService.DownloadedFilePath));

        // Corrupt sha256 -> VerifyDownloadedPackage must reject
        var tampered = UpdateCheckService.AvailableRelease! with { ExpectedSha256 = new string('0', 64) };
        Assert.IsNotNull(UpdateCheckService.VerifyDownloadedPackage(UpdateCheckService.DownloadedFilePath!, tampered));

        // Active game session blocks install
        UpdateCheckService.TestIsGameSessionActiveProvider = () => true;
        Assert.IsFalse(UpdateCheckService.TryInstallAndRestart(() => true, out string? gameErr));
        Assert.IsNotNull(gameErr);

        // Idle state allows install and invokes shutdown
        UpdateCheckService.TestIsGameSessionActiveProvider = () => false;
        bool shutdownCalled = false;
        UpdateCheckService.TestLauncher = (_, _) => true;
        Assert.IsFalse(UpdateCheckService.TryInstallAndRestart(() => false, out string? shutdownError));
        Assert.IsNotNull(shutdownError);
        Assert.AreEqual(UpdateState.ReadyToInstall, UpdateCheckService.State);
        Assert.IsTrue(UpdateCheckService.TryInstallAndRestart(() => { shutdownCalled = true; return true; }, out string? okErr));
        Assert.IsNull(okErr);
        Assert.IsTrue(shutdownCalled);
    }

    [TestMethod]
    public async Task CheckForUpdatesOnStartupAsync_RunsSilentlyWhenIntervalElapsed_AndSkipsWhenRecent()
    {
        var store = ConfigurationService.Instance;
        DateTimeOffset? originalLastCheck = store.GetCurrent().General.LastUpdateCheckUtc;
        string? originalSkipped = store.GetCurrent().General.SkippedUpdateVersion;
        int requestCount = 0;
        try
        {
            store.Update(c =>
            {
                c.General.LastUpdateCheckUtc = DateTimeOffset.UtcNow - TimeSpan.FromHours(25);
                c.General.SkippedUpdateVersion = null;
            });

            UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
            UpdateCheckService.TestIsGameSessionActiveProvider = () => false;
            UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((_, _) =>
            {
                Interlocked.Increment(ref requestCount);
                const string json = """
                {
                  "tag_name": "v3.2.0",
                  "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v3.2.0",
                  "assets": [
                    { "name": "PreySense.exe", "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.2.0/PreySense.exe", "size": 8192 }
                  ]
                }
                """;
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent(json, Encoding.UTF8, "application/json")
                });
            });

            await UpdateCheckService.CheckForUpdatesOnStartupAsync();
            Assert.AreEqual(1, requestCount);
            Assert.AreEqual(UpdateState.UpdateAvailable, UpdateCheckService.State);
            Assert.IsNull(UpdateCheckService.DownloadedFilePath);

            store.Flush();
            Assert.IsNotNull(store.GetCurrent().General.LastUpdateCheckUtc);

            // Subsequent startup check within 24h interval is skipped without network call
            UpdateCheckService.ResetForTests();
            await UpdateCheckService.CheckForUpdatesOnStartupAsync();
            Assert.AreEqual(1, requestCount);
            Assert.AreEqual(UpdateState.Idle, UpdateCheckService.State);
        }
        finally
        {
            store.Update(c =>
            {
                c.General.LastUpdateCheckUtc = originalLastCheck;
                c.General.SkippedUpdateVersion = originalSkipped;
            });
            store.Flush();
        }
    }

    [TestMethod]
    public void MarkdownNotesRenderer_RendersHeadingsListsAndSafeLinks()
    {
        var tcs = new TaskCompletionSource<FlowDocument>();
        var thread = new Thread(() =>
        {
            try
            {
                var doc = MarkdownNotesRenderer.Render("# PreySense v3.2.0\n\n## Highlights\n- **Borderless** `Dark` theme\n- [Notes](https://github.com/hammadzaigham/PreySense/releases)\n<script>alert(1)</script>");
                tcs.SetResult(doc);
            }
            catch (Exception ex) { tcs.SetException(ex); }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();
        var doc = tcs.Task.Result;
        Assert.IsGreaterThanOrEqualTo(3, doc.Blocks.Count);
    }

    [TestMethod]
    public async Task TryInstallAndRestart_ValidatesShutdownBeforeLaunchingAndProtectsInstallingState()
    {
        byte[] payload = new byte[8192];
        payload[0] = (byte)'M';
        payload[1] = (byte)'Z';
        string sha = Convert.ToHexString(SHA256.HashData(payload)).ToLowerInvariant();
        string releaseJson = $$"""
        {
          "tag_name": "v3.2.0",
          "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v3.2.0",
          "body": "# PreySense v3.2.0",
          "assets": [
            {
              "name": "PreySense.exe",
              "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.2.0/PreySense.exe",
              "size": {{payload.Length}},
              "digest": "sha256:{{sha}}"
            }
          ]
        }
        """;

        UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
        UpdateCheckService.TestIsGameSessionActiveProvider = () => false;
        UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((req, _) =>
        {
            if (req.RequestUri!.AbsoluteUri.Contains("/releases/latest", StringComparison.Ordinal))
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(releaseJson, Encoding.UTF8, "application/json") });
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(payload) });
        });

        Assert.AreEqual(UpdateState.UpdateAvailable, await UpdateCheckService.CheckNowAsync());
        Assert.AreEqual(UpdateState.ReadyToInstall, await UpdateCheckService.DownloadUpdateAsync());
        string downloadedPath = UpdateCheckService.DownloadedFilePath!;
        Assert.IsTrue(File.Exists(downloadedPath));

        int launchCount = 0;
        bool shutdownCalled = false;
        UpdateCheckService.TestLauncher = (_, _) => { launchCount++; return true; };

        // Failed validateShutdownReady must NOT launch the replacement process or call shutdown.
        Assert.IsFalse(UpdateCheckService.TryInstallAndRestart(
            () => { shutdownCalled = true; return true; },
            out string? shutdownErr,
            validateShutdownReady: () => false));
        Assert.IsNotNull(shutdownErr);
        Assert.AreEqual(0, launchCount);
        Assert.IsFalse(shutdownCalled);
        Assert.AreEqual(UpdateState.ReadyToInstall, UpdateCheckService.State);
        Assert.IsTrue(File.Exists(downloadedPath));

        UpdateCheckService.TestLauncher = (_, _) => throw new System.ComponentModel.Win32Exception(1223);
        Assert.IsFalse(UpdateCheckService.TryInstallAndRestart(
            () => { shutdownCalled = true; return true; },
            out string? elevationErr,
            validateShutdownReady: () => true));
        Assert.IsNotNull(elevationErr);
        Assert.IsFalse(shutdownCalled);
        Assert.AreEqual(UpdateState.ReadyToInstall, UpdateCheckService.State);
        Assert.IsTrue(File.Exists(downloadedPath));

        // Failed launcher must NOT call prepareShutdownAndExit (keeps PreySense open).
        UpdateCheckService.TestLauncher = (_, _) => false;
        Assert.IsFalse(UpdateCheckService.TryInstallAndRestart(
            () => { shutdownCalled = true; return true; },
            out string? launchErr,
            validateShutdownReady: () => true));
        Assert.IsNotNull(launchErr);
        Assert.IsFalse(shutdownCalled);
        Assert.AreEqual(UpdateState.Failed, UpdateCheckService.State);

        // Re-verify package and perform authorized install: launches replacement once, calls shutdown, protects Installing.
        Assert.AreEqual(UpdateState.ReadyToInstall, await UpdateCheckService.DownloadUpdateAsync());
        downloadedPath = UpdateCheckService.DownloadedFilePath!;
        UpdateCheckService.TestLauncher = (_, _) => { launchCount++; return true; };
        Assert.IsTrue(UpdateCheckService.TryInstallAndRestart(
            () => { shutdownCalled = true; return true; },
            out string? okErr,
            validateShutdownReady: () => true));
        Assert.IsNull(okErr);
        Assert.AreEqual(1, launchCount);
        Assert.IsTrue(shutdownCalled);
        Assert.AreEqual(UpdateState.Installing, UpdateCheckService.State);

        UpdateCheckService.CancelCurrentOperation();
        Assert.AreEqual(UpdateState.Installing, UpdateCheckService.State);
        Assert.IsTrue(File.Exists(downloadedPath));
    }

    [TestMethod]

    [DataRow(false, false, false, 1)] // Digest mismatch before replacement.
    [DataRow(false, true, false, 1)] // Verified payload fails to launch, requiring rollback.
    [DataRow(true, true, false, 0)]
    [DataRow(true, true, true, 0)]
    public async Task PortableReplaceScript_PreservesExecutablePermissionsAndConfiguration(
        bool launchable, bool correctDigest, bool protectTargetDacl, int expectedExitCode)
    {
        string staging = Directory.CreateTempSubdirectory("PreySense-updater-test-").FullName;
        try
        {
            string target = Path.Combine(staging, "PreySense.exe");
            string source = Path.Combine(staging, "download.exe");
            string script = Path.Combine(staging, "apply-update.ps1");
            string config = Path.Combine(staging, "preysense.json");
            byte[] original = File.ReadAllBytes(Path.Combine(Environment.SystemDirectory, "hostname.exe"));
            File.WriteAllBytes(target, original);
            var targetInfo = new FileInfo(target);
            if (protectTargetDacl)
            {
                var access = targetInfo.GetAccessControl(AccessControlSections.Access);
                access.SetAccessRuleProtection(isProtected: true, preserveInheritance: true);
                targetInfo.SetAccessControl(access);
            }
            // Snapshot semantic DACL state. Hosted runners may re-serialize the same ACL with an
            // extra SDDL AI (auto-inherited) control flag, so exact string equality is unreliable.
            var originalAccess = SnapshotAccessControl(targetInfo.GetAccessControl(AccessControlSections.Access));
            byte[] payload = launchable
                ? File.ReadAllBytes(Path.Combine(Environment.SystemDirectory, "whoami.exe"))
                : Encoding.UTF8.GetBytes("Intentionally invalid portable executable");
            File.WriteAllBytes(source, payload);
            File.WriteAllText(config, """{"SchemaVersion":3}""");
            string digest = Convert.ToHexString(SHA256.HashData(correctDigest ? payload : original));
            File.WriteAllText(script, UpdateCheckService.BuildPortableReplaceScript(int.MaxValue, source, target, digest), Encoding.UTF8);

            var startInfo = new ProcessStartInfo(
                Path.Combine(Environment.SystemDirectory, "WindowsPowerShell", "v1.0", "powershell.exe"))
            {
                CreateNoWindow = true,
                RedirectStandardError = true,
                UseShellExecute = false
            };
            startInfo.ArgumentList.Add("-NoProfile");
            startInfo.ArgumentList.Add("-ExecutionPolicy");
            startInfo.ArgumentList.Add("Bypass");
            startInfo.ArgumentList.Add("-File");
            startInfo.ArgumentList.Add(script);
            using var helper = Process.Start(startInfo)!;
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(20));
            Task<string> helperErrors = helper.StandardError.ReadToEndAsync();
            await helper.WaitForExitAsync(timeout.Token);

            string errors = await helperErrors;
            Assert.AreEqual(expectedExitCode, helper.ExitCode, errors);
            bool installed = expectedExitCode == 0;
            CollectionAssert.AreEqual(installed ? payload : original, File.ReadAllBytes(target), errors);
            targetInfo.Refresh();
            AssertAccessControlEquivalent(
                originalAccess,
                SnapshotAccessControl(targetInfo.GetAccessControl(AccessControlSections.Access)),
                errors);
            Assert.AreEqual("""{"SchemaVersion":3}""", File.ReadAllText(config));
            Assert.AreEqual(!installed, File.Exists(source));
            Assert.IsFalse(Directory.EnumerateFiles(staging, "*.update*").Any());
        }
        finally
        {
            for (int attempt = 0; ; attempt++)
            {
                try
                {
                    Directory.Delete(staging, recursive: true);
                    break;
                }
                catch (Exception ex) when (attempt < 60 && ex is IOException or UnauthorizedAccessException)
                {
                    // The restored fixture or Defender scan may still hold a handle briefly after the helper returns.
                    await Task.Delay(100);
                }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
                {
                    break;
                }
            }
        }
    }

    [TestMethod]
    public async Task EndToEnd_LocalHttpServer_DownloadVerifyCancelRetryAndInstallStateMachine()
    {
        byte[] payload = new byte[128 * 1024];
        payload[0] = (byte)'M';
        payload[1] = (byte)'Z';
        string sha = Convert.ToHexString(SHA256.HashData(payload)).ToLowerInvariant();

        using var listener = new HttpListener();
        int port;
        using (var probe = new System.Net.Sockets.TcpListener(IPAddress.Loopback, 0))
        {
            probe.Start();
            port = ((IPEndPoint)probe.LocalEndpoint).Port;
        }
        string baseUrl = $"http://127.0.0.1:{port}/";
        listener.Prefixes.Add(baseUrl);
        listener.Start();

        string releaseJson = $$"""
        {
          "tag_name": "v9.9.9",
          "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v9.9.9",
          "body": "## Local HTTP Staging\n- End-to-end state machine",
          "assets": [
            {
              "name": "PreySense.exe",
              "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v9.9.9/PreySense.exe",
              "size": {{payload.Length}},
              "digest": "sha256:{{sha}}"
            }
          ]
        }
        """;

        bool slowFirstDownload = true;
        var ctsServer = new CancellationTokenSource();
        var serverTask = Task.Run(async () =>
        {
            while (!ctsServer.IsCancellationRequested)
            {
                HttpListenerContext ctx;
                try { ctx = await listener.GetContextAsync(); }
                catch { break; }

                _ = Task.Run(async () =>
                {
                    try
                    {
                        if (ctx.Request.Url!.AbsolutePath == "/releases/latest")
                        {
                            byte[] jsonBytes = Encoding.UTF8.GetBytes(releaseJson);
                            ctx.Response.ContentType = "application/json";
                            ctx.Response.ContentLength64 = jsonBytes.Length;
                            await ctx.Response.OutputStream.WriteAsync(jsonBytes);
                        }
                        else if (ctx.Request.Url!.AbsolutePath == "/download/PreySense.exe")
                        {
                            ctx.Response.ContentType = "application/octet-stream";
                            ctx.Response.ContentLength64 = payload.Length;
                            if (slowFirstDownload)
                            {
                                slowFirstDownload = false;
                                await ctx.Response.OutputStream.WriteAsync(payload.AsMemory(0, 16384));
                                await ctx.Response.OutputStream.FlushAsync();
                                await Task.Delay(3000, ctsServer.Token);
                            }
                            else
                            {
                                await ctx.Response.OutputStream.WriteAsync(payload);
                            }
                        }
                        else
                        {
                            ctx.Response.StatusCode = 404;
                        }
                    }
                    catch { }
                    finally
                    {
                        try { ctx.Response.Close(); } catch { }
                    }
                });
            }
        });

        try
        {
            UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
            UpdateCheckService.TestIsGameSessionActiveProvider = () => false;
            UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler(async (req, ct) =>
            {
                using var forward = new HttpClient();
                string target = req.RequestUri!.AbsoluteUri.Contains("/releases/latest", StringComparison.Ordinal)
                    ? baseUrl + "releases/latest"
                    : baseUrl + "download/PreySense.exe";
                var resp = await forward.GetAsync(target, HttpCompletionOption.ResponseHeadersRead, ct);
                byte[] body = await resp.Content.ReadAsByteArrayAsync(ct);
                var result = new HttpResponseMessage(resp.StatusCode) { Content = new ByteArrayContent(body) };
                if (resp.Content.Headers.ContentLength is { } len)
                    result.Content.Headers.ContentLength = len;
                return result;
            });

            // 1. Check
            Assert.AreEqual(UpdateState.UpdateAvailable, await UpdateCheckService.CheckNowAsync(userInitiated: true));
            Assert.AreEqual("v9.9.9", UpdateCheckService.AvailableRelease?.TagName);

            // 2. Cancel mid-download
            var dlTask = UpdateCheckService.DownloadUpdateAsync();
            await Task.Delay(120);
            UpdateCheckService.CancelCurrentOperation();
            Assert.AreEqual(UpdateState.Cancelled, await dlTask);

            // 3. Retry -> Verify -> ReadyToInstall
            Assert.AreEqual(UpdateState.ReadyToInstall, await UpdateCheckService.DownloadUpdateAsync());
            Assert.IsTrue(File.Exists(UpdateCheckService.DownloadedFilePath));

            // 4. Install & Restart
            string? launchedSource = null;
            bool exited = false;
            UpdateCheckService.TestLauncher = (src, _) => { launchedSource = src; return true; };
            Assert.IsTrue(UpdateCheckService.TryInstallAndRestart(() => { exited = true; return true; }, out string? err));
            Assert.IsNull(err);
            Assert.IsTrue(exited);
            Assert.AreEqual(UpdateCheckService.DownloadedFilePath, launchedSource);
            Assert.AreEqual(UpdateState.Installing, UpdateCheckService.State);
        }
        finally
        {
            ctsServer.Cancel();
            listener.Stop();
            try { await serverTask; } catch { }
        }
    }

    [TestMethod]
    public void UpdateWindow_RepeatedProgressRefreshDoesNotReconstructReleaseNotes()
    {
        if (Environment.GetEnvironmentVariable("PREYSENSE_UPDATE_NOTES_CHILD") != "1")
        {
            var start = new ProcessStartInfo("dotnet")
            {
                UseShellExecute = false, RedirectStandardOutput = true, RedirectStandardError = true,
                CreateNoWindow = true
            };
            start.ArgumentList.Add("vstest");
            start.ArgumentList.Add(typeof(UpdateCheckServiceTests).Assembly.Location);
            start.ArgumentList.Add("/TestCaseFilter:FullyQualifiedName=" +
                typeof(UpdateCheckServiceTests).FullName + "." + nameof(UpdateWindow_RepeatedProgressRefreshDoesNotReconstructReleaseNotes));
            start.Environment["PREYSENSE_UPDATE_NOTES_CHILD"] = "1";
            using var process = Process.Start(start)!;
            var output = process.StandardOutput.ReadToEndAsync();
            var error = process.StandardError.ReadToEndAsync();
            if (!process.WaitForExit(30000))
            {
                process.Kill(entireProcessTree: true);
                Assert.Fail("Isolated UpdateWindow release notes test timed out.");
            }
            Assert.AreEqual(0, process.ExitCode, output.GetAwaiter().GetResult() + error.GetAwaiter().GetResult());
            return;
        }

        Exception? failure = null;
        var thread = new Thread(() =>
        {
            var app = new PreySense.Frontend.App();
            try
            {
                app.InitializeComponent();
                PreySense.Frontend.Services.LocalizationService.SetLanguage("en-US", persist: false);

                string json = """
                {
                  "tag_name": "v3.2.0",
                  "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v3.2.0",
                  "body": "## Highlights\n- Retained FlowDocument during download progress",
                  "assets": [
                    { "name": "PreySense.exe", "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.2.0/PreySense.exe", "size": 8192 }
                  ]
                }
                """;
                UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
                UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((_, _) =>
                    Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(json, Encoding.UTF8, "application/json") }));
                Assert.AreEqual(UpdateState.UpdateAvailable, UpdateCheckService.CheckNowAsync().GetAwaiter().GetResult());

                var window = new UpdateWindow();
                try
                {
                    Assert.AreEqual(1, window.NotesRenderCount);
                    var docBefore = window.CurrentNotesDocument;
                    Assert.IsNotNull(docBefore);

                    for (int i = 0; i < 10; i++)
                    {
                        window.RefreshUiForTests();
                    }

                    Assert.AreEqual(1, window.NotesRenderCount);
                    Assert.AreSame(docBefore, window.CurrentNotesDocument);
                }
                finally
                {
                    window.Close();
                }

                Assert.IsNull(window.CurrentNotesDocument);
            }
            catch (Exception ex) { failure = ex; }
            finally { app.Shutdown(); }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();
        // The fixture has no dispatcher loop to process App.OnExit and drain pending writes.
        ConfigurationService.Instance.Shutdown();
        if (failure is not null) ExceptionDispatchInfo.Capture(failure).Throw();
    }

    [TestMethod]
    public async Task CheckNowAsync_SilentStartupSuppressesSkippedVersion_ExplicitCheckSurfacesIt()
    {
        string json = """
        {
          "tag_name": "v3.2.0",
          "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v3.2.0",
          "published_at": "2026-11-30T12:00:00Z",
          "body": "## Highlights\n- Polish",
          "draft": false,
          "prerelease": false,
          "assets": [
            { "name": "PreySense.exe", "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.2.0/PreySense.exe", "size": 8192 }
          ]
        }
        """;
        var store = ConfigurationService.Instance;
        string? originalSkipped = store.GetCurrent().General.SkippedUpdateVersion;
        UpdateCheckService.TestCurrentVersionProvider = () => "3.1.6";
        UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((_, _) =>
            Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new StringContent(json, Encoding.UTF8, "application/json")
            }));

        try
        {
            store.Update(cfg => cfg.General.SkippedUpdateVersion = "3.2.0");

            var silentState = await UpdateCheckService.CheckNowAsync(userInitiated: false);
            Assert.AreEqual(UpdateState.UpToDate, silentState);
            Assert.IsNull(UpdateCheckService.AvailableRelease);

            var explicitState = await UpdateCheckService.CheckNowAsync(userInitiated: true);
            Assert.AreEqual(UpdateState.UpdateAvailable, explicitState);
            Assert.IsNotNull(UpdateCheckService.AvailableRelease);
            Assert.AreEqual(new Version(3, 2, 0, 0), UpdateCheckService.AvailableRelease.Version);
        }
        finally
        {
            store.Update(cfg => cfg.General.SkippedUpdateVersion = originalSkipped);
        }
    }

    [TestMethod]
    public async Task ConcurrentManualAndAutomaticChecks_ShareSingleRequest()
    {
        int requestCount = 0;
        var gate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        UpdateCheckService.TestCurrentVersionProvider = () => "3.3.0";
        UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler(async (_, ct) =>
        {
            Interlocked.Increment(ref requestCount);
            await gate.Task.WaitAsync(ct);
            return new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new StringContent("""
                {
                  "tag_name": "v3.3.2",
                  "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v3.3.2",
                  "body": "Hotfix",
                  "assets": [
                    { "name": "PreySense.exe", "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v3.3.2/PreySense.exe", "size": 8192 }
                  ]
                }
                """, Encoding.UTF8, "application/json")
            };
        });

        var autoTask = UpdateCheckService.CheckNowAsync(userInitiated: false);
        var manualTask = UpdateCheckService.CheckNowAsync(userInitiated: true);
        gate.SetResult();
        var results = await Task.WhenAll(autoTask, manualTask);

        Assert.AreEqual(1, requestCount);
        Assert.AreEqual(UpdateState.UpdateAvailable, results[0]);
        Assert.AreEqual(UpdateState.UpdateAvailable, results[1]);
    }

    [TestMethod]
    public void MarkdownNotesRenderer_SanitizesHtmlImagesAndRendersTablesAndV331Notes()
    {
        string notesPath = Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", "docs", "releases", "v3.3.1.md");
        string v331Notes = File.Exists(notesPath)
            ? File.ReadAllText(notesPath)
            : "# PreySense v3.3.1\n\n<p align=\"center\">\n  <img src=\"https://example.com/test.png\" width=\"480\">\n</p>\n\n- **Fan Control** `Firmware`\n";

        string combined = v331Notes + "\n\n| Mode | Behavior |\n| --- | --- |\n| Software | Linear |\n| Firmware | Stepped |\n\n![inline](https://example.com/shot.png)\n";

        var tcs = new TaskCompletionSource<(string Plain, bool HasTable)>();
        var thread = new Thread(() =>
        {
            try
            {
                var doc = MarkdownNotesRenderer.Render(combined);
                string text = new TextRange(doc.ContentStart, doc.ContentEnd).Text;
                bool hasTable = doc.Blocks.OfType<Table>().Any();
                tcs.SetResult((text, hasTable));
            }
            catch (Exception ex) { tcs.SetException(ex); }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();

        var (plain, hasTable) = tcs.Task.Result;

        Assert.IsFalse(plain.Contains("<img", StringComparison.OrdinalIgnoreCase), "Raw <img> tags must be omitted.");
        Assert.IsFalse(plain.Contains("</p>", StringComparison.OrdinalIgnoreCase), "Raw </p> tags must be omitted.");
        Assert.IsFalse(plain.Contains("<p ", StringComparison.OrdinalIgnoreCase), "Raw <p> tags must be omitted.");
        Assert.IsFalse(plain.Contains("<script", StringComparison.OrdinalIgnoreCase), "Raw <script> tags must be omitted.");
        Assert.IsFalse(plain.Contains("![", StringComparison.OrdinalIgnoreCase), "Markdown images must be omitted.");
        Assert.IsTrue(hasTable, "Markdown table should render as a native FlowDocument Table.");
        Assert.Contains("USB-C Power Delivery", plain);
        Assert.Contains("Software", plain);
        Assert.Contains("Firmware", plain);
    }

    [TestMethod]
    public async Task CheckNowAsync_HttpTimeoutReportsFailedInsteadOfCancelled()
    {
        UpdateCheckService.TestCurrentVersionProvider = () => "3.4.0.2";
        UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((_, _) =>
            Task.FromException<HttpResponseMessage>(new TaskCanceledException("Simulated HttpClient timeout.")));

        var state = await UpdateCheckService.CheckNowAsync(userInitiated: true);

        Assert.AreEqual(UpdateState.Failed, state);
        Assert.IsFalse(string.IsNullOrWhiteSpace(UpdateCheckService.ErrorMessage));
    }

    [TestMethod]
    public async Task DownloadUpdateAsync_HttpTimeoutReportsFailedInsteadOfCancelled()
    {
        byte[] bytes = Encoding.UTF8.GetBytes("dummy");
        string sha256 = Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(bytes));
        string json = $$"""
        {
          "tag_name": "v9.9.9",
          "html_url": "https://github.com/hammadzaigham/PreySense/releases/tag/v9.9.9",
          "assets": [
            {
              "name": "PreySense.exe",
              "browser_download_url": "https://github.com/hammadzaigham/PreySense/releases/download/v9.9.9/PreySense.exe",
              "digest": "sha256:{{sha256}}",
              "size": {{bytes.Length}}
            }
          ]
        }
        """;

        UpdateCheckService.TestCurrentVersionProvider = () => "3.4.0.2";
        UpdateCheckService.TestHandlerFactory = () => new StubHttpHandler((req, _) =>
        {
            if (req.RequestUri!.AbsoluteUri.EndsWith(".exe", StringComparison.Ordinal))
                return Task.FromException<HttpResponseMessage>(new TaskCanceledException("Simulated download timeout."));
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new StringContent(json, Encoding.UTF8, "application/json")
            });
        });

        Assert.AreEqual(UpdateState.UpdateAvailable, await UpdateCheckService.CheckNowAsync(userInitiated: true));
        var state = await UpdateCheckService.DownloadUpdateAsync();
        Assert.AreEqual(UpdateState.Failed, state);
    }
}
