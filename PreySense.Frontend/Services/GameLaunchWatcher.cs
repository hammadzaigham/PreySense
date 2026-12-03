using System;
using System.Buffers;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Core.Games;
using PreySense.Mode;

namespace PreySense.Frontend.Services;

public readonly record struct GameLaunchContext(uint ProcessId, DateTime? StartTimeUtc, string? ExecutablePath);

internal interface ITrackedGameProcess : IDisposable
{
    uint ProcessId { get; }
    DateTime? StartTimeUtc { get; }
    bool HasExited { get; }
    Task WaitForExitAsync(CancellationToken cancellationToken);
}

internal interface IGameWatcherPlatform
{
    IntPtr SetForegroundHook(Action callback);
    void Unhook(IntPtr hook);
    uint GetForegroundProcessId();
    (uint ProcessId, string? ExecutablePath) GetForegroundProcess()
    {
        uint pid = GetForegroundProcessId();
        return (pid, pid == 0 || pid == 4 ? null : GetProcessExecutablePath(pid));
    }
    string? GetProcessExecutablePath(uint pid);
    IReadOnlyList<uint> GetRunningProcessIds();
    ITrackedGameProcess? TryOpenProcess(uint pid);
}

/// <summary>
/// Event-driven game profile watcher using WinEvent foreground hooks and Process.WaitForExitAsync.
/// Strictly enforces a single exclusive gaming session: unhooks foreground events while a game is active
/// and re-hooks on exit.
/// </summary>
public sealed class GameLaunchWatcher : IDisposable
{
    private readonly Func<IReadOnlyList<GameProfile>> _getProfiles;
    private readonly Func<GameProfile, GameLaunchContext, Task> _onLaunch;
    private readonly Func<Task> _onExit;
    private readonly Func<uint, GameLaunchContext, Task>? _onHandoff;
    private readonly IGameWatcherPlatform _platform;
    private readonly Func<GameProfile, GameLaunchContext, Task>? _onUntunedGameDetected;
    private readonly Dictionary<string, (uint Pid, DateTime? Start)> _seenUntuned = new();
    private GameProfileMatcher? _historyMatcher;
    private readonly SemaphoreSlim _transitionGate = new(1, 1);

    private GameProfileMatcher _matcher;
    private IReadOnlyList<GameProfile> _profilesSnapshot;
    private bool _enabled;
    private bool _hasEnabledProfiles;

    private IntPtr _foregroundEventHook;
    private ITrackedGameProcess? _activeProcess;
    private GameProfile? _activeProfile;
    private uint _activeProcessId;
    private DateTime? _activeStartTimeUtc;
    private CancellationTokenSource? _sessionCts;

    private int _disposed;
    private int _foregroundQueued;
    private int _foregroundRunning;

    public GameLaunchWatcher(
        Func<IReadOnlyList<GameProfile>> getProfiles,
        Func<GameProfile, Task> onLaunch,
        Func<Task> onExit,
        Action<Action>? invokeOnHookThread = null,
        bool startEnabled = true)
        : this(
            getProfiles,
            (profile, _) => onLaunch(profile),
            onExit,
            new Win32GameWatcherPlatform(invokeOnHookThread),
            startEnabled)
    {
    }

    public GameLaunchWatcher(
        Func<IReadOnlyList<GameProfile>> getProfiles,
        Func<GameProfile, GameLaunchContext, Task> onLaunch,
        Func<Task> onExit,
        Action<Action>? invokeOnHookThread = null,
        bool startEnabled = true,
        Func<uint, GameLaunchContext, Task>? onHandoff = null,
        Func<GameProfile, GameLaunchContext, Task>? onUntunedGameDetected = null)
        : this(
            getProfiles,
            onLaunch,
            onExit,
            new Win32GameWatcherPlatform(invokeOnHookThread),
            startEnabled,
            onHandoff,
            onUntunedGameDetected)
    {
    }

    internal GameLaunchWatcher(
        Func<IReadOnlyList<GameProfile>> getProfiles,
        Func<GameProfile, GameLaunchContext, Task> onLaunch,
        Func<Task> onExit,
        IGameWatcherPlatform platform,
        bool startEnabled = true,
        Func<uint, GameLaunchContext, Task>? onHandoff = null,
        Func<GameProfile, GameLaunchContext, Task>? onUntunedGameDetected = null)
    {
        _getProfiles = getProfiles ?? throw new ArgumentNullException(nameof(getProfiles));
        _onLaunch = onLaunch ?? throw new ArgumentNullException(nameof(onLaunch));
        _onExit = onExit ?? throw new ArgumentNullException(nameof(onExit));
        _onHandoff = onHandoff;
        _onUntunedGameDetected = onUntunedGameDetected;
        _platform = platform ?? throw new ArgumentNullException(nameof(platform));

        _profilesSnapshot = _getProfiles() ?? Array.Empty<GameProfile>();
        _matcher = new GameProfileMatcher(_profilesSnapshot);
        UpdateHistoryMatcher();
        _hasEnabledProfiles = _profilesSnapshot.Any(p => p != null &&
            (_historyMatcher is not null || (p.Enabled && ProfileManager.IsSupportedMode(p.PowerMode))));
        _enabled = startEnabled;

        if (_enabled && _hasEnabledProfiles)
        {
            EnsureHookRegistered();
            QueueForegroundEvaluation();
        }
    }

    public bool IsSessionActive => Volatile.Read(ref _activeProcessId) != 0;
    public bool IsHookRegistered => _foregroundEventHook != IntPtr.Zero;

    public static GameProfile? FindMatchingProfile(string? executablePath, IReadOnlyList<GameProfile> profiles)
        => GameProfileMatcher.Match(executablePath, profiles);

    public async Task UpdateProfilesAsync(IReadOnlyList<GameProfile> profiles, bool enabled)
    {
        if (Volatile.Read(ref _disposed) != 0)
            return;

        await _transitionGate.WaitAsync().ConfigureAwait(false);
        try
        {
            if (Volatile.Read(ref _disposed) != 0)
                return;

            _profilesSnapshot = profiles ?? Array.Empty<GameProfile>();
            _matcher = new GameProfileMatcher(_profilesSnapshot);
            UpdateHistoryMatcher();
            _hasEnabledProfiles = _profilesSnapshot.Any(p => p != null &&
                (_historyMatcher is not null || (p.Enabled && ProfileManager.IsSupportedMode(p.PowerMode))));
            _enabled = enabled;

            if (!enabled)
            {
                UnhookForeground();
                if (_activeProcess != null)
                {
                    await EndActiveSessionCoreAsync(rehookIfEnabled: false).ConfigureAwait(false);
                }
                return;
            }

            if (_activeProcess != null)
            {
                // Check if the active game's profile was removed or disabled mid-session.
                if (!IsActiveProfileStillEnabled(_profilesSnapshot))
                {
                    await EndActiveSessionCoreAsync(rehookIfEnabled: true).ConfigureAwait(false);
                }
                return;
            }

            if (_hasEnabledProfiles)
            {
                EnsureHookRegistered();
                QueueForegroundEvaluation();
            }
            else
            {
                UnhookForeground();
            }
        }
        finally
        {
            _transitionGate.Release();
        }
    }

    public Task RecheckForegroundAfterResumeAsync()
        => EvaluateForegroundAsync(fromResume: true);

    internal Task EvaluateForegroundNowAsync()
        => EvaluateForegroundAsync(fromResume: false);

    /// <summary>
    /// Activates a known launched process without requiring it to already own the foreground.
    /// Used by Quick Launch so Game Tuning can open immediately after PreySense starts the game.
    /// </summary>
    internal async Task<bool> TryActivateKnownProcessAsync(uint processId, string? executablePathHint = null)
    {
        if (processId == 0 || processId == 4 || Volatile.Read(ref _disposed) != 0 || !_enabled)
            return false;

        await _transitionGate.WaitAsync().ConfigureAwait(false);
        try
        {
            if (Volatile.Read(ref _disposed) != 0 || !_enabled || _activeProcess != null)
                return IsSessionActive;

            string? executablePath = _platform.GetProcessExecutablePath(processId) ?? executablePathHint;
            GameProfile? profile = _matcher.Match(executablePath);
            if (profile == null && !string.IsNullOrWhiteSpace(executablePathHint))
                profile = _matcher.Match(executablePathHint);
            if (profile == null)
                return false;

            ITrackedGameProcess? process = _platform.TryOpenProcess(processId);
            if (process == null || process.HasExited || process.ProcessId != processId)
            {
                process?.Dispose();
                return false;
            }

            UnhookForeground();

            var profileCopy = profile.Copy();
            var sessionCts = new CancellationTokenSource();
            _activeProcess = process;
            _activeProfile = profileCopy;
            Volatile.Write(ref _activeProcessId, processId);
            _activeStartTimeUtc = process.StartTimeUtc;
            _sessionCts = sessionCts;

            _ = MonitorProcessExitAsync(process, sessionCts.Token);
            if (process.HasExited)
            {
                ClearActiveSessionState();
                RehookIfEnabledAndQueueCheck();
                return false;
            }

            var context = new GameLaunchContext(processId, _activeStartTimeUtc, executablePath ?? executablePathHint);
            await RunCallbackAsync(() => _onLaunch(profileCopy, context), $"known launch ({profileCopy.ExeName})").ConfigureAwait(false);

            if (ReferenceEquals(_activeProcess, process) && process.HasExited)
                await TryHandoffOrEndSessionAsync(process.ProcessId).ConfigureAwait(false);

            return IsSessionActive;
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Game launch watcher known-process activation failed: {ex}");
            return false;
        }
        finally
        {
            if (Volatile.Read(ref _disposed) != 0)
            {
                UnhookForeground();
                ClearActiveSessionState();
            }
            _transitionGate.Release();
        }
    }

    private void UpdateHistoryMatcher()
    {
        if (_onUntunedGameDetected is null) return;
        _historyMatcher = new GameProfileMatcher(_profilesSnapshot, includeUntuned: true);
        var currentIds = _profilesSnapshot.Where(profile => profile is not null).Select(profile => profile.Id).ToHashSet();
        foreach (string id in _seenUntuned.Keys.Where(id => !currentIds.Contains(id)).ToArray())
            _seenUntuned.Remove(id);
    }

    private bool IsActiveProfileStillEnabled(IReadOnlyList<GameProfile> profiles)
    {
        if (_activeProfile == null)
            return false;

        foreach (var profile in profiles)
        {
            if (profile == null || !profile.Enabled || !ProfileManager.IsSupportedMode(profile.PowerMode))
                continue;

            if (IsSameProfile(_activeProfile, profile))
                return true;
        }

        return false;
    }

    private static bool IsSameProfile(GameProfile active, GameProfile candidate)
    {
        if (!string.IsNullOrWhiteSpace(active.Id) && !string.IsNullOrWhiteSpace(candidate.Id))
            return string.Equals(active.Id, candidate.Id, StringComparison.OrdinalIgnoreCase);

        return !string.IsNullOrWhiteSpace(active.ExecutablePath) &&
            string.Equals(
                GameProfileStore.NormalizeExecutablePath(active.ExecutablePath),
                GameProfileStore.NormalizeExecutablePath(candidate.ExecutablePath),
                StringComparison.OrdinalIgnoreCase);
    }

    private void OnForegroundWindowChanged()
    {
        if (Volatile.Read(ref _disposed) != 0 || !_enabled || IsSessionActive)
            return;

        QueueForegroundEvaluation();
    }

    private void QueueForegroundEvaluation()
    {
        if (Volatile.Read(ref _disposed) != 0 || !_enabled || IsSessionActive)
            return;

        Interlocked.Exchange(ref _foregroundQueued, 1);
        if (Interlocked.CompareExchange(ref _foregroundRunning, 1, 0) != 0)
            return;

        _ = Task.Run(async () =>
        {
            try
            {
                do
                {
                    Interlocked.Exchange(ref _foregroundQueued, 0);
                    await EvaluateForegroundAsync(fromResume: false).ConfigureAwait(false);
                } while (Volatile.Read(ref _disposed) == 0 &&
                         Volatile.Read(ref _foregroundQueued) != 0 &&
                         !IsSessionActive);
            }
            finally
            {
                Volatile.Write(ref _foregroundRunning, 0);
                if (Volatile.Read(ref _disposed) == 0 &&
                    Volatile.Read(ref _foregroundQueued) != 0 &&
                    !IsSessionActive)
                {
                    QueueForegroundEvaluation();
                }
            }
        });
    }

    private async Task EvaluateForegroundAsync(bool fromResume)
    {
        if (Volatile.Read(ref _disposed) != 0)
            return;

        await _transitionGate.WaitAsync().ConfigureAwait(false);
        try
        {
            if (Volatile.Read(ref _disposed) != 0 || !_enabled)
                return;

            // If an exclusive session is already active, ignore Alt+Tab, minimize, and other games.
            if (_activeProcess != null)
            {
                if (fromResume && _activeProcess.HasExited)
                {
                    await TryHandoffOrEndSessionAsync(_activeProcess.ProcessId).ConfigureAwait(false);
                }
                return;
            }

            if (!_hasEnabledProfiles)
            {
                UnhookForeground();
                return;
            }

            EnsureHookRegistered();

            (uint pid, string? executablePath) = _platform.GetForegroundProcess();
            if (pid == 0 || pid == 4)
                return;

            GameProfile? profile = _matcher.Match(executablePath);
            if (profile is null)
            {
                if (_onUntunedGameDetected is not null && _historyMatcher?.Match(executablePath) is { } untuned)
                {
                    using var historyProcess = _platform.TryOpenProcess(pid);
                    if (historyProcess is not null && !historyProcess.HasExited && historyProcess.ProcessId == pid)
                    {
                        var identity = (pid, historyProcess.StartTimeUtc);
                        if (!_seenUntuned.TryGetValue(untuned.Id, out var previous) || previous != identity)
                        {
                            _seenUntuned[untuned.Id] = identity;
                            await RunCallbackAsync(() => _onUntunedGameDetected(untuned,
                                new GameLaunchContext(pid, identity.StartTimeUtc, executablePath)),
                                $"game history ({untuned.ExeName})").ConfigureAwait(false);
                        }
                    }
                }
                return;
            }

            ITrackedGameProcess? process = _platform.TryOpenProcess(pid);
            if (process == null || process.HasExited || process.ProcessId != pid)
            {
                process?.Dispose();
                return;
            }

            if (Volatile.Read(ref _disposed) != 0 || !_enabled)
            {
                process.Dispose();
                return;
            }

            // Atomically claim the exclusive session and completely unhook foreground events during gameplay.
            UnhookForeground();

            var profileCopy = profile.Copy();
            var sessionCts = new CancellationTokenSource();
            _activeProcess = process;
            _activeProfile = profileCopy;
            Volatile.Write(ref _activeProcessId, pid);
            _activeStartTimeUtc = process.StartTimeUtc;
            _sessionCts = sessionCts;

            // Start async exit monitoring before checking HasExited to avoid missing a rapid exit.
            _ = MonitorProcessExitAsync(process, sessionCts.Token);

            if (process.HasExited)
            {
                // Rapid exit before launch callback ran: release without applying profile.
                ClearActiveSessionState();
                RehookIfEnabledAndQueueCheck();
                return;
            }

            var context = new GameLaunchContext(pid, _activeStartTimeUtc, executablePath);
            await RunCallbackAsync(() => _onLaunch(profileCopy, context), $"game launch ({profileCopy.ExeName})").ConfigureAwait(false);

            // If the process exited rapidly during _onLaunch, attempt one-shot handoff or clean up immediately.
            if (ReferenceEquals(_activeProcess, process) && process.HasExited)
            {
                await TryHandoffOrEndSessionAsync(process.ProcessId).ConfigureAwait(false);
            }
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Game launch watcher foreground evaluation failed: {ex}");
        }
        finally
        {
            if (Volatile.Read(ref _disposed) != 0)
            {
                UnhookForeground();
                ClearActiveSessionState();
            }
            _transitionGate.Release();
        }
    }

    private async Task MonitorProcessExitAsync(ITrackedGameProcess process, CancellationToken ct)
    {
        try
        {
            await process.WaitForExitAsync(ct).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            return;
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Game launch watcher WaitForExitAsync failed: {ex}");
        }

        await HandleProcessExitAsync(process).ConfigureAwait(false);
    }

    private async Task HandleProcessExitAsync(ITrackedGameProcess process)
    {
        if (Volatile.Read(ref _disposed) != 0)
            return;

        await _transitionGate.WaitAsync().ConfigureAwait(false);
        try
        {
            // Reference equality + PID/StartTime guard protects against late events and PID reuse.
            if (Volatile.Read(ref _disposed) != 0 || !ReferenceEquals(_activeProcess, process))
                return;

            if (_activeStartTimeUtc.HasValue && process.StartTimeUtc.HasValue &&
                _activeStartTimeUtc.Value != process.StartTimeUtc.Value)
            {
                return;
            }

            await TryHandoffOrEndSessionAsync(process.ProcessId).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Game launch watcher process exit handling failed: {ex}");
        }
        finally
        {
            _transitionGate.Release();
        }
    }

    private async Task TryHandoffOrEndSessionAsync(uint exitedPid)
    {
        if (_activeProfile != null && _enabled && IsActiveProfileStillEnabled(_profilesSnapshot) &&
            TryHandoffActiveProcess(exitedPid, _activeProfile))
        {
            if (_onHandoff is not null && _activeProcess is { } replacement)
            {
                var context = new GameLaunchContext(replacement.ProcessId, replacement.StartTimeUtc,
                    _platform.GetProcessExecutablePath(replacement.ProcessId));
                await RunCallbackAsync(() => _onHandoff(exitedPid, context), "game process handoff").ConfigureAwait(false);
            }
            return;
        }

        await EndActiveSessionCoreAsync(rehookIfEnabled: true).ConfigureAwait(false);
    }

    private bool TryHandoffActiveProcess(uint exitedPid, GameProfile activeProfile)
    {
        uint fgPid = _platform.GetForegroundProcessId();
        ITrackedGameProcess? replacement = TryClaimReplacementProcess(fgPid, exitedPid, activeProfile);

        if (replacement == null)
        {
            foreach (uint candidatePid in _platform.GetRunningProcessIds())
            {
                if (candidatePid == fgPid)
                    continue;

                replacement = TryClaimReplacementProcess(candidatePid, exitedPid, activeProfile);
                if (replacement != null)
                    break;
            }
        }

        if (replacement == null)
            return false;

        var oldCts = _sessionCts;
        _sessionCts = null;
        if (oldCts != null)
        {
            try { oldCts.Cancel(); } catch { }
            try { oldCts.Dispose(); } catch { }
        }

        var oldProcess = _activeProcess;
        _activeProcess = null;
        if (oldProcess != null)
        {
            try { oldProcess.Dispose(); } catch { }
        }

        var sessionCts = new CancellationTokenSource();
        _activeProcess = replacement;
        Volatile.Write(ref _activeProcessId, replacement.ProcessId);
        _activeStartTimeUtc = replacement.StartTimeUtc;
        _sessionCts = sessionCts;

        _ = MonitorProcessExitAsync(replacement, sessionCts.Token);
        return true;
    }

    private ITrackedGameProcess? TryClaimReplacementProcess(uint candidatePid, uint exitedPid, GameProfile activeProfile)
    {
        if (candidatePid == 0 || candidatePid == 4 || candidatePid == exitedPid)
            return null;

        string? exePath = _platform.GetProcessExecutablePath(candidatePid);
        if (_matcher.Match(exePath) is not { } matched || !IsSameProfile(activeProfile, matched))
            return null;

        ITrackedGameProcess? candidate = _platform.TryOpenProcess(candidatePid);
        if (candidate == null || candidate.HasExited || candidate.ProcessId != candidatePid)
        {
            candidate?.Dispose();
            return null;
        }

        return candidate;
    }

    private async Task EndActiveSessionCoreAsync(bool rehookIfEnabled)
    {
        ClearActiveSessionState();
        await RunCallbackAsync(_onExit, "game exit").ConfigureAwait(false);
        if (rehookIfEnabled)
        {
            RehookIfEnabledAndQueueCheck();
        }
    }

    private void RehookIfEnabledAndQueueCheck()
    {
        if (Volatile.Read(ref _disposed) != 0 || !_enabled || !_hasEnabledProfiles)
            return;

        EnsureHookRegistered();
        QueueForegroundEvaluation();
    }

    private void ClearActiveSessionState()
    {
        var cts = _sessionCts;
        _sessionCts = null;
        if (cts != null)
        {
            try { cts.Cancel(); } catch { }
            try { cts.Dispose(); } catch { }
        }

        var proc = _activeProcess;
        _activeProcess = null;
        if (proc != null)
        {
            try { proc.Dispose(); } catch { }
        }

        _activeProfile = null;
        Volatile.Write(ref _activeProcessId, 0);
        _activeStartTimeUtc = null;
    }

    private void EnsureHookRegistered()
    {
        if (_foregroundEventHook != IntPtr.Zero || Volatile.Read(ref _disposed) != 0)
            return;

        _foregroundEventHook = _platform.SetForegroundHook(OnForegroundWindowChanged);
    }

    private void UnhookForeground()
    {
        IntPtr hook = _foregroundEventHook;
        if (hook == IntPtr.Zero)
            return;

        _foregroundEventHook = IntPtr.Zero;
        _platform.Unhook(hook);
    }

    private static async Task RunCallbackAsync(Func<Task> callback, string operation)
    {
        try
        {
            await callback().ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Game launch watcher {operation} callback failed: {ex}");
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
            return;

        UnhookForeground();
        ClearActiveSessionState();
    }

    private sealed class Win32GameWatcherPlatform : IGameWatcherPlatform
    {
        private const uint EventSystemForeground = 0x0003;
        private const uint WinEventOutOfContext = 0x0000;
        private const uint WinEventSkipOwnProcess = 0x0002;
        private const uint ProcessQueryLimitedInformation = 0x1000;

        private delegate void WinEventDelegate(IntPtr hook, uint eventType, IntPtr window,
            int objectId, int childId, uint eventThreadId, uint eventTime);

        private delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

        [DllImport("user32.dll")]
        private static extern IntPtr GetForegroundWindow();

        [DllImport("user32.dll")]
        private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint processId);

        [DllImport("user32.dll")]
        private static extern bool EnumChildWindows(IntPtr hWndParent, EnumWindowsProc lpEnumFunc, IntPtr lParam);

        [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern int GetClassName(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);

        [DllImport("user32.dll", SetLastError = true)]
        private static extern IntPtr SetWinEventHook(uint eventMin, uint eventMax, IntPtr module,
            WinEventDelegate callback, uint processId, uint threadId, uint flags);

        [DllImport("user32.dll", SetLastError = true)]
        private static extern bool UnhookWinEvent(IntPtr hook);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern IntPtr OpenProcess(uint access, bool inheritHandle, uint processId);

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        private static extern bool QueryFullProcessImageName(IntPtr process, uint flags,
            [Out] char[] imageName, ref uint size);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool K32EnumProcesses([Out] uint[] lpidProcess, uint cb, out uint lpcbNeeded);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool CloseHandle(IntPtr handle);

        private readonly Action<Action>? _invokeOnHookThread;
        private WinEventDelegate? _winEventDelegate;

        public Win32GameWatcherPlatform(Action<Action>? invokeOnHookThread)
        {
            _invokeOnHookThread = invokeOnHookThread;
        }

        public IntPtr SetForegroundHook(Action callback)
        {
            IntPtr hook = IntPtr.Zero;
            RunOnHookThread(() =>
            {
                _winEventDelegate ??= (_, _, _, _, _, _, _) => callback();
                hook = SetWinEventHook(
                    EventSystemForeground,
                    EventSystemForeground,
                    IntPtr.Zero,
                    _winEventDelegate,
                    0,
                    0,
                    WinEventOutOfContext | WinEventSkipOwnProcess);
            });
            return hook;
        }

        public void Unhook(IntPtr hook)
        {
            if (hook == IntPtr.Zero)
                return;

            RunOnHookThread(() => UnhookWinEvent(hook));
        }

        public uint GetForegroundProcessId()
            => GetForegroundProcess().ProcessId;

        public (uint ProcessId, string? ExecutablePath) GetForegroundProcess()
        {
            IntPtr window = GetForegroundWindow();
            if (window == IntPtr.Zero)
                return (0, null);

            GetWindowThreadProcessId(window, out uint pid);
            if (pid == 0 || pid == 4)
                return (pid, null);

            string? exePath = GetProcessExecutablePath(pid);
            if (!string.IsNullOrWhiteSpace(exePath) &&
                string.Equals(Path.GetFileName(exePath), "ApplicationFrameHost.exe", StringComparison.OrdinalIgnoreCase))
            {
                uint uwpPid = FindUwpCoreWindowProcessId(window, pid);
                if (uwpPid != 0)
                    return (uwpPid, GetProcessExecutablePath(uwpPid));
            }

            return (pid, exePath);
        }

        private static uint FindUwpCoreWindowProcessId(IntPtr frameWindow, uint hostPid)
        {
            uint resolvedPid = 0;
            var classNameBuffer = new StringBuilder(64);
            EnumWindowsProc callback = (childHwnd, _) =>
            {
                classNameBuffer.Clear();
                int len = GetClassName(childHwnd, classNameBuffer, classNameBuffer.Capacity);
                if (len > 0 && string.Equals(classNameBuffer.ToString(), "Windows.UI.Core.CoreWindow", StringComparison.Ordinal))
                {
                    GetWindowThreadProcessId(childHwnd, out uint childPid);
                    if (childPid != 0 && childPid != hostPid)
                    {
                        resolvedPid = childPid;
                        return false;
                    }
                }
                return true;
            };

            EnumChildWindows(frameWindow, callback, IntPtr.Zero);
            GC.KeepAlive(callback);
            return resolvedPid;
        }

        public IReadOnlyList<uint> GetRunningProcessIds()
        {
            int capacity = 1024;
            while (capacity <= 65536)
            {
                uint[] buffer = ArrayPool<uint>.Shared.Rent(capacity);
                try
                {
                    uint bytesAllocated = (uint)(buffer.Length * sizeof(uint));
                    if (!K32EnumProcesses(buffer, bytesAllocated, out uint bytesReturned))
                        break;

                    int count = (int)(bytesReturned / sizeof(uint));
                    if (count < buffer.Length)
                    {
                        var pids = new uint[count];
                        Array.Copy(buffer, pids, count);
                        return pids;
                    }
                    capacity *= 2;
                }
                finally
                {
                    ArrayPool<uint>.Shared.Return(buffer);
                }
            }

            var fallbackPids = new List<uint>();
            foreach (Process process in Process.GetProcesses())
            {
                try
                {
                    fallbackPids.Add((uint)process.Id);
                }
                catch
                {
                }
                finally
                {
                    process.Dispose();
                }
            }
            return fallbackPids;
        }

        public string? GetProcessExecutablePath(uint pid)
        {
            IntPtr handle = OpenProcess(ProcessQueryLimitedInformation, false, pid);
            if (handle == IntPtr.Zero)
                return null;

            char[] buffer = ArrayPool<char>.Shared.Rent(1024);
            try
            {
                uint size = (uint)buffer.Length;
                return QueryFullProcessImageName(handle, 0, buffer, ref size)
                    ? GameProfileStore.NormalizeExecutablePath(new string(buffer, 0, (int)size))
                    : null;
            }
            finally
            {
                ArrayPool<char>.Shared.Return(buffer);
                CloseHandle(handle);
            }
        }

        public ITrackedGameProcess? TryOpenProcess(uint pid)
        {
            try
            {
                Process process = Process.GetProcessById((int)pid);
                if (process.HasExited)
                {
                    process.Dispose();
                    return null;
                }

                DateTime? startTimeUtc = null;
                try { startTimeUtc = process.StartTime.ToUniversalTime(); }
                catch { }

                return new Win32TrackedGameProcess(process, pid, startTimeUtc);
            }
            catch
            {
                return null;
            }
        }

        private void RunOnHookThread(Action action)
        {
            if (_invokeOnHookThread != null)
            {
                _invokeOnHookThread(action);
                return;
            }

            action();
        }
    }

    private sealed class Win32TrackedGameProcess : ITrackedGameProcess
    {
        private readonly Process _process;

        public Win32TrackedGameProcess(Process process, uint processId, DateTime? startTimeUtc)
        {
            _process = process;
            ProcessId = processId;
            StartTimeUtc = startTimeUtc;
        }

        public uint ProcessId { get; }
        public DateTime? StartTimeUtc { get; }
        public bool HasExited
        {
            get
            {
                try { return _process.HasExited; }
                catch { return true; }
            }
        }

        public Task WaitForExitAsync(CancellationToken cancellationToken)
            => _process.WaitForExitAsync(cancellationToken);

        public void Dispose()
            => _process.Dispose();
    }
}
