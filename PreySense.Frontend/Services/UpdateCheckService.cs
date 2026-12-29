using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Interop;
using PreySense.Core.Configuration;
using PreySense.Helpers;

namespace PreySense.Frontend.Services;

public enum UpdateState
{
    Idle,
    Checking,
    UpToDate,
    UpdateAvailable,
    Downloading,
    Verifying,
    ReadyToInstall,
    Installing,
    Failed,
    Cancelled
}

public sealed record UpdateReleaseInfo(
    Version Version,
    string TagName,
    DateTimeOffset? PublishedAt,
    string HtmlUrl,
    string ReleaseNotes,
    string AssetName,
    string DownloadUrl,
    long? AssetSizeBytes,
    string? ExpectedSha256);

public static class UpdateCheckService
{
    public static string CurrentVersion => typeof(UpdateCheckService).Assembly.GetName().Version is { } version
        ? PreySense.Core.ReleaseVersion.Format(version) : "0.0.0";
    public static string DisplayVersion => "v" + CurrentVersion + (ExperimentalBuild.IsEnabled ? " (Experimental)" : "");

    internal const string LatestReleaseApi = "https://api.github.com/repos/hammadzaigham/PreySense/releases/latest";
    internal const string ReleasesUrl = "https://github.com/hammadzaigham/PreySense/releases";
    private static readonly string[] TrustedHosts =
    [
        "github.com",
        "api.github.com",
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
        "github-releases.githubusercontent.com"
    ];

    private static readonly HttpClient SharedClient = CreateClient(null, TimeSpan.FromSeconds(15));
    private static readonly HttpClient SharedDownloadClient = CreateClient(null, Timeout.InfiniteTimeSpan);
    private static readonly SemaphoreSlim OperationLock = new(1, 1);
    private static readonly object OperationStartGate = new();
    private static readonly object ActiveCtsGate = new();
    private static readonly object ScheduleGate = new();
    private static Task<UpdateState>? _inFlightCheck;
    private static Task<UpdateState>? _inFlightDownload;
    private static Views.UpdateWindow? _window;
    private static CancellationTokenSource? _activeCts;
    private static CancellationTokenSource? _scheduleCts;
    private static CancellationToken _appLifetimeToken;
    private static bool _schedulerActive;
    private static volatile bool _hasCheckedOnStartup;

    internal static Func<HttpMessageHandler>? TestHandlerFactory { get; set; }
    internal static Func<string>? TestCurrentVersionProvider { get; set; }
    internal static Func<bool>? TestIsGameSessionActiveProvider { get; set; }
    internal static Func<string, string, bool>? TestLauncher { get; set; }
    internal static Func<DateTimeOffset>? TestUtcNowProvider { get; set; }

    public static UpdateState State { get; private set; } = UpdateState.Idle;
    public static UpdateReleaseInfo? AvailableRelease { get; private set; }
    public static string? DownloadedFilePath { get; private set; }
    public static long BytesReceived { get; private set; }
    public static long? TotalBytes { get; private set; }
    public static double BytesPerSecond { get; private set; }
    public static TimeSpan? EstimatedRemaining { get; private set; }
    public static string? ErrorMessage { get; private set; }
    public static bool IsUpdateAvailable => AvailableRelease is not null &&
        State is UpdateState.UpdateAvailable or UpdateState.Downloading or UpdateState.Verifying or UpdateState.ReadyToInstall;

    public static event EventHandler? StateChanged;

    private static HttpClient CreateClient(HttpMessageHandler? handler, TimeSpan? timeout = null)
    {
        var client = handler is null ? new HttpClient() : new HttpClient(handler, disposeHandler: true);
        client.Timeout = timeout ?? TimeSpan.FromSeconds(15);
        client.DefaultRequestHeaders.UserAgent.ParseAdd("PreySense");
        client.DefaultRequestHeaders.Accept.ParseAdd("application/vnd.github+json");
        return client;
    }

    private static HttpClient GetClient(TimeSpan? timeout = null) =>
        TestHandlerFactory is { } factory ? CreateClient(factory(), timeout) : SharedClient;

    private static string EffectiveCurrentVersion => TestCurrentVersionProvider?.Invoke() ?? CurrentVersion;

    private static DateTimeOffset UtcNow() => TestUtcNowProvider?.Invoke() ?? DateTimeOffset.UtcNow;

    internal static TimeSpan FailedCheckRetryDelay { get; set; } = TimeSpan.FromMinutes(15);

    internal static TimeSpan? GetAutoCheckInterval(UpdateCheckFrequency frequency) => frequency switch
    {
        UpdateCheckFrequency.Daily => TimeSpan.FromHours(24),
        UpdateCheckFrequency.Weekly => TimeSpan.FromDays(7),
        _ => null
    };

    internal static TimeSpan? GetDelayUntilNextAutoCheck(
        GeneralConfig general,
        DateTimeOffset utcNow,
        bool hasCheckedOnStartup,
        string? currentVersion = null)
    {
        switch (general.UpdateCheckFrequency)
        {
            case UpdateCheckFrequency.Never:
                return null;
            case UpdateCheckFrequency.OnStartup:
                return hasCheckedOnStartup ? null : TimeSpan.Zero;
            case UpdateCheckFrequency.Daily:
            case UpdateCheckFrequency.Weekly:
                var interval = GetAutoCheckInterval(general.UpdateCheckFrequency)!.Value;
                if (general.LastUpdateCheckUtc is not { } lastCheck)
                    return TimeSpan.Zero;
                if (!string.IsNullOrWhiteSpace(currentVersion) &&
                    (!TryParseSemanticVersion(general.LastUpdateCheckVersion, out var previous) ||
                     !TryParseSemanticVersion(currentVersion, out var current) || previous != current))
                    return TimeSpan.Zero;
                if (lastCheck > utcNow)
                    return TimeSpan.Zero;
                var elapsed = utcNow - lastCheck;
                return elapsed >= interval ? TimeSpan.Zero : interval - elapsed;
            default:
                return null;
        }
    }

    public static UpdateCheckFrequency GetUpdateCheckFrequency() =>
        ConfigurationService.Instance.GetGeneralSettings().UpdateCheckFrequency;

    public static void SetUpdateCheckFrequency(UpdateCheckFrequency frequency)
    {
        ConfigurationService.Instance.ScheduleUpdate(cfg => cfg.General.UpdateCheckFrequency = frequency);
        RescheduleAutoCheck(initialDelay: null);
    }

    public static void StartAutoCheckScheduler(CancellationToken appLifetimeToken, TimeSpan? initialDelay = null)
    {
        if (ExperimentalBuild.IsEnabled) return;
        lock (ScheduleGate)
        {
            _appLifetimeToken = appLifetimeToken;
            _schedulerActive = true;
        }
        RescheduleAutoCheck(initialDelay);
    }

    private static void RescheduleAutoCheck(TimeSpan? initialDelay)
    {
        CancellationTokenSource? ctsToStart = null;
        TimeSpan wait = TimeSpan.Zero;

        lock (ScheduleGate)
        {
            CancelScheduledCheckLocked();

            var general = ConfigurationService.Instance.GetGeneralSettings();
            var delay = GetDelayUntilNextAutoCheck(general, UtcNow(), _hasCheckedOnStartup, EffectiveCurrentVersion);
            if (delay is null)
                return;

            wait = initialDelay is { } init && init > delay.Value ? init : delay.Value;
            if (wait < TimeSpan.Zero)
                wait = TimeSpan.Zero;

            ctsToStart = _appLifetimeToken.CanBeCanceled
                ? CancellationTokenSource.CreateLinkedTokenSource(_appLifetimeToken)
                : new CancellationTokenSource();
            _scheduleCts = ctsToStart;
        }

        _ = Task.Run(() => RunScheduledAutoCheckAsync(wait, ctsToStart), CancellationToken.None);
    }

    private static void CancelScheduledCheckLocked()
    {
        if (_scheduleCts is null)
            return;
        var previous = _scheduleCts;
        _scheduleCts = null;
        // The worker owns disposal. A replacement can be requested before
        // its predecessor has even started running on the thread pool.
        try { previous.Cancel(); } catch { }
    }

    private static async Task RunScheduledAutoCheckAsync(TimeSpan delay, CancellationTokenSource cts)
    {
        var token = cts.Token;
        bool finished = false;
        try
        {
            if (delay > TimeSpan.Zero)
                await Task.Delay(delay, token).ConfigureAwait(false);

            if (token.IsCancellationRequested)
                return;

            await CheckForUpdatesOnStartupAsync().ConfigureAwait(false);
            finished = true;
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            AppLogger.Log($"Scheduled update check skipped: {ex.Message}");
        }
        finally
        {
            lock (ScheduleGate)
            {
                bool isCurrent = ReferenceEquals(_scheduleCts, cts);
                bool shouldReschedule = isCurrent && finished &&
                    !token.IsCancellationRequested && _schedulerActive;
                if (isCurrent)
                    _scheduleCts = null;
                cts.Dispose();

                // Check ownership and replace the schedule under the same lock
                // so a completed stale worker cannot replace a newer schedule.
                if (shouldReschedule)
                {
                    var nextDelay = GetDelayUntilNextAutoCheck(
                        ConfigurationService.Instance.GetGeneralSettings(), UtcNow(), _hasCheckedOnStartup, EffectiveCurrentVersion);
                    if (nextDelay is { } nd)
                        RescheduleAutoCheck(initialDelay: nd > TimeSpan.Zero ? null : FailedCheckRetryDelay);
                }
            }
        }
    }

    public static async Task CheckForUpdatesAsync() =>
        await CheckForUpdatesOnStartupAsync();

    public static async Task CheckForUpdatesOnStartupAsync()
    {
        var general = ConfigurationService.Instance.GetGeneralSettings();
        var delay = GetDelayUntilNextAutoCheck(general, UtcNow(), _hasCheckedOnStartup, EffectiveCurrentVersion);
        if (delay is null || delay.Value > TimeSpan.Zero)
            return;

        var state = await CheckNowAsync(userInitiated: false).ConfigureAwait(false);
        if (general.UpdateCheckFrequency == UpdateCheckFrequency.OnStartup &&
            state is UpdateState.UpToDate or UpdateState.UpdateAvailable)
            _hasCheckedOnStartup = true;
        if (state != UpdateState.UpdateAvailable || AvailableRelease is null)
            return;

        if (TryParseSemanticVersion(general.SkippedUpdateVersion, out var skipped) && AvailableRelease.Version <= skipped)
            return;

        // Automatic checks never open or activate windows — only the Settings indicator
        // (and an explicit Check for Updates action) surfaces the update UI.
        if (IsGameSessionActive())
            AppLogger.Log($"Update {AvailableRelease.TagName} detected during active game session; indicator only.");
        else
            AppLogger.Log($"Update {AvailableRelease.TagName} available; waiting for explicit user action.");
    }

    public static Task<UpdateState> CheckNowAsync(bool userInitiated = true, CancellationToken cancellationToken = default) =>
        ExperimentalBuild.IsEnabled
            ? Task.FromResult(Fail("Updates are disabled in this experimental build."))
            : JoinOrStart(ref _inFlightCheck, () => RunCheckCoreAsync(userInitiated, cancellationToken));

    private static Task<UpdateState> JoinOrStart(ref Task<UpdateState>? pending, Func<Task<UpdateState>> operation)
    {
        TaskCompletionSource<UpdateState> result;
        lock (OperationStartGate)
        {
            if (pending is { IsCompleted: false } existing)
                return existing;

            result = new(TaskCreationOptions.RunContinuationsAsynchronously);
            pending = result.Task;
        }
        _ = CompleteOperationAsync();
        return result.Task;

        async Task CompleteOperationAsync()
        {
            try { result.TrySetResult(await operation()); }
            catch (OperationCanceledException ex) { result.TrySetCanceled(ex.CancellationToken); }
            catch (Exception ex) { result.TrySetException(ex); }
        }
    }

    private static async Task<UpdateState> RunCheckCoreAsync(bool userInitiated, CancellationToken externalToken)
    {
        await OperationLock.WaitAsync(externalToken);
        CancellationTokenSource? opCts = null;
        CancellationTokenSource? linkedCts = null;
        var ct = externalToken;
        try
        {
            if (State == UpdateState.Installing)
                return State;

            opCts = new CancellationTokenSource();
            lock (ActiveCtsGate)
            {
                _activeCts?.Dispose();
                _activeCts = opCts;
            }
            linkedCts = CancellationTokenSource.CreateLinkedTokenSource(opCts.Token, externalToken);
            ct = linkedCts.Token;

            ErrorMessage = null;
            SetState(UpdateState.Checking);

            using var client = TestHandlerFactory is not null ? GetClient(TimeSpan.FromSeconds(15)) : null;
            var http = client ?? SharedClient;
            using var response = await http.GetAsync(LatestReleaseApi, HttpCompletionOption.ResponseHeadersRead, ct);

            if (response.StatusCode is HttpStatusCode.Forbidden or HttpStatusCode.TooManyRequests)
                return Fail(Loc("Update_Error_RateLimit", "GitHub rate limit reached. Please try again later."));

            if (!response.IsSuccessStatusCode)
                return Fail(LocalizationService.Format("Update_Error_Server_0", (int)response.StatusCode));

            string json = await response.Content.ReadAsStringAsync(ct);
            var parsed = ParseRelease(json, EffectiveCurrentVersion, out bool isUpToDate, out string? parseError);
            if (parseError is not null)
                return Fail(parseError);

            try
            {
                ConfigurationService.Instance.ScheduleUpdate(cfg =>
                {
                    cfg.General.LastUpdateCheckUtc = UtcNow();
                    cfg.General.LastUpdateCheckVersion = EffectiveCurrentVersion;
                });
                bool reschedule;
                lock (ScheduleGate) { reschedule = _schedulerActive; }
                // A scheduled check reschedules after it commits its startup state.
                // Rescheduling here as well can queue a second On Startup check.
                if (reschedule && userInitiated)
                    RescheduleAutoCheck(initialDelay: null);
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Failed to record update check timestamp: {ex.Message}");
            }

            if (!userInitiated &&
                ConfigurationService.Instance.GetGeneralSettings().UpdateCheckFrequency == UpdateCheckFrequency.OnStartup)
            {
                _hasCheckedOnStartup = true;
            }

            if (isUpToDate || parsed is null)
            {
                AvailableRelease = null;
                return SetState(UpdateState.UpToDate);
            }

            if (!userInitiated)
            {
                string? skippedText = ConfigurationService.Instance.GetGeneralSettings().SkippedUpdateVersion;
                if (TryParseSemanticVersion(skippedText, out var skipped) && parsed.Version <= skipped)
                {
                    AvailableRelease = null;
                    return SetState(UpdateState.UpToDate);
                }
            }

            AvailableRelease = parsed;
            return SetState(UpdateState.UpdateAvailable);
        }
        catch (OperationCanceledException) when (!ct.IsCancellationRequested)
        {
            AppLogger.Warn("Update check timed out.");
            return Fail(Loc("Update_Error_Offline", "Could not connect to GitHub. Check your internet connection and try again."));
        }
        catch (OperationCanceledException)
        {
            return SetState(UpdateState.Cancelled);
        }
        catch (HttpRequestException ex)
        {
            AppLogger.Warn($"Update check network error: {ex.Message}");
            return Fail(Loc("Update_Error_Offline", "Could not connect to GitHub. Check your internet connection and try again."));
        }
        catch (Exception ex)
        {
            AppLogger.Error("Update check failed", ex);
            return Fail(Loc("Update_Error_Generic", "Unable to check for updates right now."));
        }
        finally
        {
            linkedCts?.Dispose();
            if (opCts is not null)
            {
                lock (ActiveCtsGate)
                {
                    if (ReferenceEquals(_activeCts, opCts))
                        _activeCts = null;
                    opCts.Dispose();
                }
            }
            OperationLock.Release();
        }
    }

    public static Task<UpdateState> DownloadUpdateAsync(CancellationToken cancellationToken = default) =>
        JoinOrStart(ref _inFlightDownload, () => DownloadUpdateCoreAsync(cancellationToken));

    private static async Task<UpdateState> DownloadUpdateCoreAsync(CancellationToken cancellationToken)
    {
        await OperationLock.WaitAsync(cancellationToken);
        CancellationTokenSource? opCts = null;
        CancellationTokenSource? linkedCts = null;
        var ct = cancellationToken;
        string? partPath = null;
        try
        {
            if (State == UpdateState.Installing)
                return State;

            var release = AvailableRelease;
            if (release is null)
                return Fail(Loc("Update_Error_NoAsset", "No compatible release package was found."));
            if (!IsTrustedGitHubUrl(release.DownloadUrl))
                return Fail(Loc("Update_Error_UntrustedUrl", "Release download URL is not from a trusted GitHub HTTPS host."));
            if (release.ExpectedSha256 is not { Length: 64 } digest || !digest.All(Uri.IsHexDigit))
                return Fail(Loc("Update_Error_VerifyFailed", "The GitHub release did not provide a valid SHA-256 digest."));

            opCts = new CancellationTokenSource();
            lock (ActiveCtsGate)
            {
                _activeCts?.Dispose();
                _activeCts = opCts;
            }
            linkedCts = CancellationTokenSource.CreateLinkedTokenSource(opCts.Token, cancellationToken);
            ct = linkedCts.Token;

            string updateDir = Path.Combine(Path.GetTempPath(), "PreySense-Update");
            Directory.CreateDirectory(updateDir);

            long requiredBytes = Math.Max(release.AssetSizeBytes ?? 64L * 1024 * 1024, 16L * 1024 * 1024) + 32L * 1024 * 1024;
            var drive = new DriveInfo(Path.GetPathRoot(updateDir)!);
            if (drive.AvailableFreeSpace < requiredBytes)
                return Fail(Loc("Update_Error_DiskSpace", "Insufficient free disk space to download the update."));

            string safeFile = $"PreySense-{PreySense.Core.ReleaseVersion.Format(release.Version)}.exe";
            string finalPath = Path.Combine(updateDir, safeFile);
            partPath = finalPath + ".part";
            TryDeleteFile(partPath);
            TryDeleteFile(finalPath);

            BytesReceived = 0;
            TotalBytes = release.AssetSizeBytes;
            BytesPerSecond = 0;
            EstimatedRemaining = null;
            ErrorMessage = null;
            SetState(UpdateState.Downloading);

            using var client = TestHandlerFactory is not null ? GetClient(Timeout.InfiniteTimeSpan) : null;
            var http = client ?? SharedDownloadClient;
            using var response = await http.GetAsync(release.DownloadUrl, HttpCompletionOption.ResponseHeadersRead, ct);
            if (!response.IsSuccessStatusCode)
                return Fail(LocalizationService.Format("Update_Error_DownloadFailed_0", (int)response.StatusCode));

            if (response.Content.Headers.ContentLength is { } contentLength && contentLength > 0)
                TotalBytes = contentLength;

            await using (var remoteStream = await response.Content.ReadAsStreamAsync(ct))
            await using (var localStream = new FileStream(partPath, FileMode.Create, FileAccess.Write, FileShare.None, 65536, useAsync: true))
            {
                byte[] buffer = new byte[65536];
                var sw = Stopwatch.StartNew();
                long lastReportMs = 0;
                int read;
                while ((read = await remoteStream.ReadAsync(buffer, ct)) > 0)
                {
                    await localStream.WriteAsync(buffer.AsMemory(0, read), ct);
                    BytesReceived += read;

                    long elapsedMs = sw.ElapsedMilliseconds;
                    if (elapsedMs - lastReportMs >= 100)
                    {
                        lastReportMs = elapsedMs;
                        double seconds = Math.Max(0.1, elapsedMs / 1000.0);
                        BytesPerSecond = BytesReceived / seconds;
                        if (TotalBytes is > 0 && BytesPerSecond > 1024)
                        {
                            long remaining = Math.Max(0, TotalBytes.Value - BytesReceived);
                            EstimatedRemaining = TimeSpan.FromSeconds(remaining / BytesPerSecond);
                        }
                        NotifyStateChanged();
                    }
                }
                await localStream.FlushAsync(ct);
            }

            SetState(UpdateState.Verifying);
            string? verifyError = VerifyDownloadedPackage(partPath, release);
            if (verifyError is not null)
            {
                TryDeleteFile(partPath);
                return Fail(verifyError);
            }

            File.Move(partPath, finalPath, overwrite: true);
            DownloadedFilePath = finalPath;
            BytesReceived = new FileInfo(finalPath).Length;
            TotalBytes = BytesReceived;
            EstimatedRemaining = TimeSpan.Zero;
            return SetState(UpdateState.ReadyToInstall);
        }
        catch (OperationCanceledException) when (!ct.IsCancellationRequested)
        {
            TryDeleteFile(partPath);
            AppLogger.Warn("Update download timed out.");
            return Fail(Loc("Update_Error_Interrupted", "The update download was interrupted. Please try again."));
        }
        catch (OperationCanceledException)
        {
            TryDeleteFile(partPath);
            return SetState(UpdateState.Cancelled);
        }
        catch (HttpRequestException ex)
        {
            TryDeleteFile(partPath);
            AppLogger.Warn($"Update download network error: {ex.Message}");
            return Fail(Loc("Update_Error_Interrupted", "The update download was interrupted. Please try again."));
        }
        catch (Exception ex)
        {
            TryDeleteFile(partPath);
            AppLogger.Error("Update download failed", ex);
            return Fail(Loc("Update_Error_DownloadGeneric", "Failed to download the update package."));
        }
        finally
        {
            linkedCts?.Dispose();
            if (opCts is not null)
            {
                lock (ActiveCtsGate)
                {
                    if (ReferenceEquals(_activeCts, opCts))
                        _activeCts = null;
                    opCts.Dispose();
                }
            }
            OperationLock.Release();
        }
    }

    public static void CancelCurrentOperation()
    {
        if (State == UpdateState.Installing)
            return;

        lock (ActiveCtsGate)
        {
            try { _activeCts?.Cancel(); }
            catch (ObjectDisposedException) { }
        }
    }

    public static void DismissAvailableUpdate()
    {
        if (AvailableRelease is { } release)
        {
            try
            {
                ConfigurationService.Instance.Update(cfg => cfg.General.SkippedUpdateVersion = PreySense.Core.ReleaseVersion.Format(release.Version));
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Failed to persist skipped update version: {ex.Message}");
            }
        }
    }

    public static bool TryInstallAndRestart(
        Func<bool> prepareShutdownAndExit,
        out string? error,
        Func<bool>? validateShutdownReady = null)
    {
        error = null;
        if (State != UpdateState.ReadyToInstall || string.IsNullOrWhiteSpace(DownloadedFilePath) || !File.Exists(DownloadedFilePath))
        {
            error = Loc("Update_Error_NotReady", "The downloaded update package is missing or not verified.");
            return false;
        }

        if (IsGameSessionActive())
        {
            error = Loc("Update_Error_GameActive", "A game session is currently active. Close the game before installing the update.");
            return false;
        }

        string? currentExe = Environment.ProcessPath;
        if (string.IsNullOrWhiteSpace(currentExe) || !File.Exists(currentExe))
        {
            error = Loc("Update_Error_TargetExe", "Could not determine the current PreySense executable path.");
            return false;
        }

        string verifyError = VerifyDownloadedPackage(DownloadedFilePath, AvailableRelease) ?? "";
        if (!string.IsNullOrEmpty(verifyError))
        {
            error = verifyError;
            return false;
        }

        try
        {
            if (!ConfigurationService.Instance.Flush().Succeeded)
            {
                error = Loc("Update_Error_ConfigFlush", "Could not save configuration before updating. Installation was cancelled.");
                return false;
            }
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Configuration flush before update failed: {ex.Message}");
            error = Loc("Update_Error_ConfigFlush", "Could not save configuration before updating. Installation was cancelled.");
            return false;
        }

        if (validateShutdownReady is not null && !validateShutdownReady())
        {
            error = Loc("Update_Error_Shutdown", "Unable to prepare PreySense for shutdown.");
            return false;
        }

        Process? installer = null;
        try
        {
            if (TestLauncher is { } testLaunch)
            {
                if (!testLaunch(DownloadedFilePath, currentExe))
                    throw new InvalidOperationException("Installer did not start.");
            }
            else
            {
                string? digest = AvailableRelease?.ExpectedSha256;
                if (digest is not { Length: 64 } || !digest.All(Uri.IsHexDigit))
                    throw new InvalidOperationException("The GitHub release did not provide a valid SHA-256 digest.");

                // The app already runs elevated. Inherit its token and send trusted code
                // inline, without an executable script or authorization file in temp.
                string command = BuildPortableReplaceScript(Environment.ProcessId, DownloadedFilePath, currentExe, digest, inline: true);
                var psi = new ProcessStartInfo
                {
                    FileName = Path.Combine(Environment.SystemDirectory, "WindowsPowerShell", "v1.0", "powershell.exe"),
                    WorkingDirectory = Environment.SystemDirectory,
                    UseShellExecute = false,
                    RedirectStandardInput = true,
                    CreateNoWindow = true
                };
                psi.Environment["PSModulePath"] = Path.Combine(
                    Environment.SystemDirectory, "WindowsPowerShell", "v1.0", "Modules");
                psi.ArgumentList.Add("-NoProfile");
                psi.ArgumentList.Add("-EncodedCommand");
                psi.ArgumentList.Add(Convert.ToBase64String(Encoding.Unicode.GetBytes(command)));
                installer = Process.Start(psi) ?? throw new InvalidOperationException("Installer did not start.");
                installer.StandardInput.WriteLine("install");
                installer.StandardInput.Flush();
            }

            if (!prepareShutdownAndExit())
            {
                if (installer is { HasExited: false }) installer.Kill();
                SetState(UpdateState.ReadyToInstall);
                error = Loc("Update_Error_Shutdown", "Unable to prepare PreySense for shutdown.");
                return false;
            }

            SetState(UpdateState.Installing);
            return true;
        }
        catch (System.ComponentModel.Win32Exception ex) when (ex.NativeErrorCode == 1223)
        {
            SetState(UpdateState.ReadyToInstall);
            error = Loc("Update_Error_ElevationCancelled", "Administrator permission was cancelled. Your current installation was not changed.");
            return false;
        }
        catch (Exception ex)
        {
            try { if (installer is { HasExited: false }) installer.Kill(); }
            catch (InvalidOperationException) { }
            AppLogger.Error($"Update installation launch failed: {ex.Message}");
            SetState(UpdateState.Failed);
            error = Loc("Update_Error_InstallLaunch", "Failed to launch the update installer.");
            return false;
        }
        finally
        {
            installer?.StandardInput.Dispose();
            installer?.Dispose();
        }
    }

    public static bool ShowUpdateWindow(Window? owner)
    {
        var dispatcher = owner?.Dispatcher ?? Application.Current?.Dispatcher;
        if (dispatcher is not null && !dispatcher.CheckAccess())
            return dispatcher.Invoke(() => ShowUpdateWindow(owner));

        if (_window is { } existing)
        {
            if (existing.WindowState == WindowState.Minimized) existing.WindowState = WindowState.Normal;
            if (!existing.IsVisible) existing.Show();
            existing.Activate();
            return false;
        }
        // Never own the Dashboard flyout — a Hidden owner would hide the updater with it.
        if (owner is PreySense.Frontend.MainWindow) owner = null;
        var win = new Views.UpdateWindow
        {
            Owner = owner,
            ShowInTaskbar = true,
            WindowStartupLocation = owner is not null
                ? WindowStartupLocation.CenterOwner
                : WindowStartupLocation.CenterScreen
        };
        _window = win;
        win.Closed += (_, _) =>
        {
            if (ReferenceEquals(_window, win)) _window = null;
        };
        try
        {
            _ = new WindowInteropHelper(win).EnsureHandle();
            WindowSystemShadow.RefreshAfterRestore(win);
            win.Show();
            WindowSystemShadow.RefreshAfterRestore(win);
            win.Activate();
            WindowSurfaceDiagnostics.Record(win, "update-shown");
            AppLogger.Log($"Opened UpdateWindow visible={win.IsVisible} width={win.Width} owner={(owner?.GetType().Name ?? "none")}.");
            return true;
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Failed to open UpdateWindow: {ex}");
            if (ReferenceEquals(_window, win)) _window = null;
            try { win.Close(); } catch { /* already failing */ }
            throw;
        }
    }

    internal static UpdateReleaseInfo? ParseRelease(string json, string currentVersionText, out bool isUpToDate, out string? error)
    {
        isUpToDate = false;
        error = null;
        try
        {
            using var doc = JsonDocument.Parse(json);
            var root = doc.RootElement;

            if (root.TryGetProperty("draft", out var draftProp) && draftProp.ValueKind == JsonValueKind.True)
            {
                isUpToDate = true;
                return null;
            }
            if (root.TryGetProperty("prerelease", out var preProp) && preProp.ValueKind == JsonValueKind.True)
            {
                isUpToDate = true;
                return null;
            }

            if (!root.TryGetProperty("tag_name", out var tagProp) || tagProp.GetString() is not { Length: > 0 } tagName)
            {
                error = Loc("Update_Error_Malformed", "Release metadata is missing a version tag.");
                return null;
            }

            if (!TryParseSemanticVersion(tagName, out var latest) || !TryParseSemanticVersion(currentVersionText, out var current))
            {
                error = Loc("Update_Error_Malformed", "Could not parse the release version.");
                return null;
            }

            if (latest <= current)
            {
                isUpToDate = true;
                return null;
            }

            string htmlUrl = ReleasesUrl;
            if (root.TryGetProperty("html_url", out var htmlProp) && IsTrustedGitHubUrl(htmlProp.GetString()))
                htmlUrl = htmlProp.GetString()!;

            DateTimeOffset? publishedAt = null;
            if (root.TryGetProperty("published_at", out var pubProp) && DateTimeOffset.TryParse(pubProp.GetString(), out var parsedDate))
                publishedAt = parsedDate;

            string notes = root.TryGetProperty("body", out var bodyProp) ? bodyProp.GetString() ?? "" : "";

            if (!root.TryGetProperty("assets", out var assets) || assets.ValueKind != JsonValueKind.Array ||
                !TrySelectCompatibleAsset(assets, out string assetName, out string downloadUrl, out long? sizeBytes, out string? sha256))
            {
                error = Loc("Update_Error_NoAsset", "No compatible PreySense.exe release package was found.");
                return null;
            }

            return new UpdateReleaseInfo(latest, tagName, publishedAt, htmlUrl, notes, assetName, downloadUrl, sizeBytes, sha256);
        }
        catch (JsonException)
        {
            error = Loc("Update_Error_Malformed", "Received invalid release metadata from GitHub.");
            return null;
        }
    }

    internal static bool TryParseSemanticVersion(string? raw, out Version version)
    {
        version = new Version(0, 0, 0);
        if (string.IsNullOrWhiteSpace(raw)) return false;
        string cleaned = raw.Trim().TrimStart('v', 'V');
        int suffixIndex = cleaned.IndexOfAny(['-', '+']);
        if (suffixIndex >= 0) cleaned = cleaned[..suffixIndex];
        if (!Version.TryParse(cleaned, out var parsed) || parsed.Build < 0) return false;
        version = PreySense.Core.ReleaseVersion.Normalize(parsed);
        return true;
    }

    internal static bool TrySelectCompatibleAsset(
        JsonElement assets,
        out string assetName,
        out string downloadUrl,
        out long? sizeBytes,
        out string? expectedSha256)
    {
        assetName = "";
        downloadUrl = "";
        sizeBytes = null;
        expectedSha256 = null;

        foreach (var asset in assets.EnumerateArray())
        {
            string? name = asset.TryGetProperty("name", out var n) ? n.GetString() : null;
            string? url = asset.TryGetProperty("browser_download_url", out var u) ? u.GetString() : null;
            if (!string.Equals(name, "PreySense.exe", StringComparison.OrdinalIgnoreCase))
                continue;
            if (!IsTrustedGitHubUrl(url))
                continue;

            assetName = name!;
            downloadUrl = url!;
            if (asset.TryGetProperty("size", out var s) && s.TryGetInt64(out long bytes) && bytes > 0)
                sizeBytes = bytes;
            if (asset.TryGetProperty("digest", out var d) && d.GetString() is { } digest &&
                digest.StartsWith("sha256:", StringComparison.OrdinalIgnoreCase))
            {
                expectedSha256 = digest[7..].Trim().ToLowerInvariant();
            }
            return true;
        }

        return false;
    }

    internal static bool IsTrustedGitHubUrl(string? url)
    {
        if (string.IsNullOrWhiteSpace(url) || !Uri.TryCreate(url, UriKind.Absolute, out var uri))
            return false;
        if (uri.Scheme != Uri.UriSchemeHttps)
            return false;
        return TrustedHosts.Any(host =>
            uri.Host.Equals(host, StringComparison.OrdinalIgnoreCase) ||
            uri.Host.EndsWith("." + host, StringComparison.OrdinalIgnoreCase));
    }

    internal static string? VerifyDownloadedPackage(string filePath, UpdateReleaseInfo? release)
    {
        if (!File.Exists(filePath))
            return Loc("Update_Error_VerifyFailed", "Downloaded package could not be found.");

        var info = new FileInfo(filePath);
        if (info.Length < 4096)
            return Loc("Update_Error_VerifyFailed", "Downloaded package is incomplete or corrupted.");

        if (release?.AssetSizeBytes is { } expectedSize && info.Length != expectedSize)
            return Loc("Update_Error_VerifyFailed", "Downloaded package size does not match the release.");

        using var fs = new FileStream(filePath, FileMode.Open, FileAccess.Read, FileShare.Read);
        Span<byte> header = stackalloc byte[2];
        if (fs.Read(header) != 2 || header[0] != (byte)'M' || header[1] != (byte)'Z')
            return Loc("Update_Error_VerifyFailed", "Downloaded file is not a valid Windows executable.");

        if (release?.ExpectedSha256 is not { Length: 64 } digest || !digest.All(Uri.IsHexDigit))
            return Loc("Update_Error_VerifyFailed", "The GitHub release did not provide a valid SHA-256 digest.");

        {
            fs.Position = 0;
            byte[] hash = SHA256.HashData(fs);
            string actual = Convert.ToHexString(hash).ToLowerInvariant();
            if (!string.Equals(actual, digest, StringComparison.OrdinalIgnoreCase))
                return Loc("Update_Error_VerifyFailed", "Package checksum verification failed.");
        }

        return null;
    }

    internal static void ResetForTests()
    {
        lock (ScheduleGate)
        {
            CancelScheduledCheckLocked();
            _schedulerActive = false;
            _appLifetimeToken = CancellationToken.None;
            _hasCheckedOnStartup = false;
        }
        TestUtcNowProvider = null;
        AvailableRelease = null;
        DownloadedFilePath = null;
        BytesReceived = 0;
        TotalBytes = null;
        BytesPerSecond = 0;
        EstimatedRemaining = null;
        ErrorMessage = null;
        State = UpdateState.Idle;
        _inFlightCheck = null;
        _inFlightDownload = null;
    }

    private static bool IsGameSessionActive()
    {
        if (TestIsGameSessionActiveProvider is { } provider)
            return provider();
        var app = Application.Current;
        if (app is null)
            return false;
        var dispatcher = app.Dispatcher;
        if (dispatcher.CheckAccess())
        {
            return app.MainWindow is MainWindow main &&
                   main.DataContext is ViewModels.MainViewModel vm &&
                   vm.IsExclusiveGameSessionActive;
        }
        if (dispatcher.HasShutdownStarted)
            return false;
        return dispatcher.Invoke(() =>
            app.MainWindow is MainWindow main &&
            main.DataContext is ViewModels.MainViewModel vm &&
            vm.IsExclusiveGameSessionActive);
    }

    internal static string BuildPortableReplaceScript(int pid, string sourceExe, string targetExe, string digest, bool inline = false)
    {
        string Esc(string s) => s.Replace("'", "''", StringComparison.Ordinal);
        string authorize = inline ? "if ([Console]::ReadLine() -ne 'install') { exit 2 }" : "";
        string reportError = inline ? """
            Add-Type -AssemblyName System.Windows.Forms
            [void][Windows.Forms.MessageBox]::Show($failure, 'PreySense update failed')
            """ : "[Console]::Error.WriteLine($failure)";
        return $@"
$ErrorActionPreference = 'Stop'
$parent = Get-Process -Id {pid} -ErrorAction SilentlyContinue
{authorize}
$source = '{Esc(sourceExe)}'
$target = '{Esc(targetExe)}'
$expected = '{Esc(digest)}'
if ($null -ne $parent) {{ $parent.WaitForExit() }}
$directory = Join-Path ([IO.Path]::GetDirectoryName($target)) ('.preysense-update-' + [Guid]::NewGuid().ToString('N'))
$staged = Join-Path $directory 'candidate.exe'
$rollback = $staged + '.rollback'
$verified = $null
$originalAccess = $null
$accessSection = [Security.AccessControl.AccessControlSections]::Access
try {{
    # ReplaceFile can carry the private staging ACL onto the installed executable.
    $originalAccess = [IO.File]::GetAccessControl($target, $accessSection).GetSecurityDescriptorSddlForm($accessSection)
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $acl = New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true, $false)
    $owner = if ({(inline ? "$true" : "$false")}) {{ [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544') }} else {{ $identity.User }}
    $acl.SetOwner($owner)
    $rule = [Security.AccessControl.FileSystemAccessRule]::new($owner, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')
    $acl.AddAccessRule($rule)
    [void][IO.Directory]::CreateDirectory($directory, $acl)
    [IO.File]::Copy($source, $staged)
    $share = [IO.FileShare]::Read -bor [IO.FileShare]::Delete
    $verified = [IO.File]::Open($staged, [IO.FileMode]::Open, [IO.FileAccess]::Read, $share)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {{ $actual = [BitConverter]::ToString($sha.ComputeHash($verified)).Replace('-', '') }}
    finally {{ $sha.Dispose() }}
    if ($actual -ne $expected) {{ throw 'Staged update checksum verification failed.' }}
    $verified.Dispose()
    $verified = $null
    [IO.File]::Replace($staged, $target, $rollback)
    $installed = [IO.File]::Open($target, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    try {{
        $sha = [Security.Cryptography.SHA256]::Create()
        try {{ $actual = [BitConverter]::ToString($sha.ComputeHash($installed)).Replace('-', '') }}
        finally {{ $sha.Dispose() }}
        if ($actual -ne $expected) {{ throw 'Installed update checksum verification failed.' }}
        $installedAccess = New-Object Security.AccessControl.FileSecurity
        $installedAccess.SetSecurityDescriptorSddlForm($originalAccess, $accessSection)
        [IO.File]::SetAccessControl($target, $installedAccess)
        Start-Process -FilePath $target -WorkingDirectory ([IO.Path]::GetDirectoryName($target))
    }} finally {{ $installed.Dispose() }}
    Remove-Item -LiteralPath $rollback -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $source -Force -ErrorAction SilentlyContinue
}} catch {{
    $failure = $_.Exception.Message
    try {{
        if ([IO.File]::Exists($rollback)) {{
            [IO.File]::Replace($rollback, $target, [NullString]::Value)
            $restoredAccess = New-Object Security.AccessControl.FileSecurity
            $restoredAccess.SetSecurityDescriptorSddlForm($originalAccess, $accessSection)
            [IO.File]::SetAccessControl($target, $restoredAccess)
        }}
        Start-Process -FilePath $target -WorkingDirectory ([IO.Path]::GetDirectoryName($target))
    }} catch {{ $failure += [Environment]::NewLine + $_.Exception.Message }}
    {reportError}
    exit 1
}} finally {{
    if ($null -ne $verified) {{ $verified.Dispose() }}
    Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
    if ([IO.Directory]::Exists($directory) -and -not [IO.File]::Exists($rollback)) {{ [IO.Directory]::Delete($directory, $false) }}
}}
";
    }

    private static void TryDeleteFile(string? path)
    {
        if (string.IsNullOrWhiteSpace(path)) return;
        try { if (File.Exists(path)) File.Delete(path); }
        catch { }
    }

    private static string Loc(string key, string fallback)
    {
        string value = LocalizationService.Get(key);
        return string.Equals(value, key, StringComparison.Ordinal) ? fallback : value;
    }

    private static UpdateState Fail(string message)
    {
        ErrorMessage = message;
        return SetState(UpdateState.Failed);
    }

    private static UpdateState SetState(UpdateState state)
    {
        State = state;
        NotifyStateChanged();
        return state;
    }

    private static void NotifyStateChanged()
    {
        var app = Application.Current;
        if (app?.Dispatcher is { HasShutdownStarted: false } dispatcher && !dispatcher.CheckAccess())
            _ = dispatcher.InvokeAsync(() => StateChanged?.Invoke(null, EventArgs.Empty));
        else
            StateChanged?.Invoke(null, EventArgs.Empty);
    }
}
