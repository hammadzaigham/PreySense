using System;
using System.Collections.Generic;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Core.Games;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Tests.Games;

[TestClass]
public class ExclusiveGameSessionTests
{
    private sealed class FakeTrackedProcess : ITrackedGameProcess
    {
        private readonly TaskCompletionSource _exitTcs = new(TaskCreationOptions.RunContinuationsAsynchronously);

        public FakeTrackedProcess(uint pid, DateTime? startTimeUtc)
        {
            ProcessId = pid;
            StartTimeUtc = startTimeUtc;
        }

        public uint ProcessId { get; }
        public DateTime? StartTimeUtc { get; }
        public bool HasExited { get; private set; }
        public bool Disposed { get; private set; }

        public Task WaitForExitAsync(CancellationToken cancellationToken)
            => _exitTcs.Task.WaitAsync(cancellationToken);

        public void TriggerExit()
        {
            HasExited = true;
            _exitTcs.TrySetResult();
        }

        public void ExitWithoutNotification() => HasExited = true;

        public void Dispose() => Disposed = true;
    }

    private sealed class FakeWatcherPlatform : IGameWatcherPlatform
    {
        private readonly Dictionary<uint, string> _exeByPid = new();
        private readonly Dictionary<uint, FakeTrackedProcess> _processesByPid = new();
        private Action? _callback;

        public int SetHookCount { get; private set; }
        public int UnhookCount { get; private set; }
        public IntPtr ActiveHook { get; private set; }
        public uint ForegroundPid { get; set; }

        public void RegisterProcess(uint pid, string exePath, FakeTrackedProcess process)
        {
            _exeByPid[pid] = exePath;
            _processesByPid[pid] = process;
        }

        public void RaiseForegroundChanged() => _callback?.Invoke();

        public IntPtr SetForegroundHook(Action callback)
        {
            _callback = callback;
            SetHookCount++;
            ActiveHook = new IntPtr(SetHookCount);
            return ActiveHook;
        }

        public void Unhook(IntPtr hook)
        {
            if (hook == IntPtr.Zero) return;
            UnhookCount++;
            if (ActiveHook == hook)
                ActiveHook = IntPtr.Zero;
        }

        public uint GetForegroundProcessId() => ForegroundPid;

        public string? GetProcessExecutablePath(uint pid)
            => _exeByPid.TryGetValue(pid, out var path) ? path : null;

        public IReadOnlyList<uint> GetRunningProcessIds()
        {
            var pids = new List<uint>();
            foreach (var kv in _processesByPid)
            {
                if (!kv.Value.HasExited)
                    pids.Add(kv.Key);
            }
            return pids;
        }

        public ITrackedGameProcess? TryOpenProcess(uint pid)
            => _processesByPid.TryGetValue(pid, out var proc) && !proc.HasExited ? proc : null;
    }

    [TestMethod]
    public async Task KnownLaunchWaitsForTheMatchingGameInsteadOfClaimingTheLauncher()
    {
        var platform = new FakeWatcherPlatform();
        var profile = new GameProfile { Enabled = true, PowerMode = 1, ExecutablePath = @"C:\Games\game.exe" };
        var launched = new TaskCompletionSource<uint>(TaskCreationOptions.RunContinuationsAsynchronously);
        using var watcher = new GameLaunchWatcher(() => [profile],
            (_, context) => { launched.TrySetResult(context.ProcessId); return Task.CompletedTask; },
            () => Task.CompletedTask, platform);

        platform.RegisterProcess(100, @"C:\Client\launcher.exe", new FakeTrackedProcess(100, DateTime.UtcNow));
        Assert.IsFalse(await watcher.TryActivateKnownProcessAsync(100));
        Assert.IsFalse(watcher.IsSessionActive);

        platform.RegisterProcess(200, profile.ExecutablePath, new FakeTrackedProcess(200, DateTime.UtcNow));
        platform.ForegroundPid = 200;
        platform.RaiseForegroundChanged();
        Assert.AreEqual(200u, await launched.Task.WaitAsync(TimeSpan.FromSeconds(3)));
    }

    [TestMethod]
    public async Task ExternalUntunedGameIsRecordedOncePerProcessWithoutActivatingTuning()
    {
        var platform = new FakeWatcherPlatform();
        var profile = new GameProfile { Enabled = false, ExecutablePath = @"C:\Games\untuned.exe" };
        var instances = new List<GameLaunchContext>();
        using var watcher = new GameLaunchWatcher(() => [profile],
            (_, _) => { Assert.Fail("Untuned profile must not activate tuning."); return Task.CompletedTask; },
            () => Task.CompletedTask, platform,
            onUntunedGameDetected: (_, context) => { instances.Add(context); return Task.CompletedTask; });

        var first = new FakeTrackedProcess(100, DateTime.UtcNow);
        platform.RegisterProcess(100, profile.ExecutablePath, first);
        platform.ForegroundPid = 100;
        await watcher.EvaluateForegroundNowAsync();
        await watcher.EvaluateForegroundNowAsync();
        Assert.HasCount(1, instances);
        Assert.IsFalse(watcher.IsSessionActive);

        platform.RegisterProcess(100, profile.ExecutablePath, new FakeTrackedProcess(100, first.StartTimeUtc!.Value.AddSeconds(1)));
        await watcher.EvaluateForegroundNowAsync();
        Assert.HasCount(2, instances);
    }

    [TestMethod]
    public void ExclusiveGameSession_EnforcesSingleActiveSessionAndPidReuseGuard()
    {
        var session = new GameSessionCoordinator();
        var game1 = new GameProfile { Id = "g1", DisplayName = "Game One", ExecutablePath = @"D:\Games\One\game1.exe" };
        var game2 = new GameProfile { Id = "g2", DisplayName = "Game Two", ExecutablePath = @"D:\Games\Two\game2.exe" };
        var startTime = new DateTime(2026, 1, 1, 12, 0, 0, DateTimeKind.Utc);
        var global = new GlobalTuningSnapshot { PowerMode = 0x01, CpuPl1Watts = 45, CpuPl2Watts = 80, CpuTauSeconds = 56 };

        Assert.IsTrue(session.TryBegin(game1, 1234, startTime, game1.ExecutablePath, global));
        Assert.IsTrue(session.IsActive);
        Assert.IsFalse(session.TryBegin(game2, 5678, startTime, game2.ExecutablePath, global));

        Assert.IsTrue(session.MatchesActiveProcess(1234, startTime));
        Assert.IsFalse(session.MatchesActiveProcess(1234, startTime.AddSeconds(5)));
        Assert.IsFalse(session.MatchesActiveProcess(9999, startTime));

        session.MarkTemporaryOverride();
        Assert.IsTrue(session.HasTemporaryOverrides);

        session.ClearTemporaryOverrides();
        Assert.IsFalse(session.HasTemporaryOverrides);

        var restored = session.End();
        Assert.AreEqual(global, restored);
        Assert.IsFalse(session.IsActive);
    }

    [TestMethod]
    public async Task QuickTuningCommand_QueuedBeforeExit_CannotWriteToEndingOrReplacementSession()
    {
        var session = new GameSessionCoordinator();
        var game = new GameProfile { Id = "game" };
        var original = new GlobalTuningSnapshot { PowerMode = 1 };
        Assert.IsTrue(session.TryBegin(game, 100, null, null, original));
        long generation = session.Generation;
        Assert.IsFalse(session.AcceptsCommands(generation));
        session.CompleteActivation();
        Assert.IsTrue(session.AcceptsCommands(generation));
        Assert.IsTrue(session.TryHandoff(100, 101, null, null));
        Assert.IsTrue(session.AcceptsCommands(generation));

        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var activeCommand = session.ExecuteAsync(async () =>
        {
            await release.Task;
            return true;
        });
        var queued = session.ExecuteAsync(() => Task.FromResult(session.AcceptsCommands(generation)));
        session.RequestEnd();
        release.SetResult();

        Assert.IsTrue(await activeCommand);
        Assert.IsFalse(await queued);
        Assert.AreEqual(original, session.End());
        Assert.IsTrue(session.TryBegin(game, 102, null, null, original));
        session.CompleteActivation();
        Assert.IsFalse(session.AcceptsCommands(generation));
        Assert.IsTrue(session.AcceptsCommands(session.Generation));
    }

    [TestMethod]
    public async Task RestoreAsync_WithPendingEnd_InvokesSessionActiveChangedOutsideLock()
    {
        var session = new GameSessionCoordinator();
        var game = new GameProfile { Id = "game" };
        var original = new GlobalTuningSnapshot { PowerMode = 1 };
        Assert.IsTrue(session.TryBegin(game, 100, null, null, original));
        long generation = session.Generation;
        session.CompleteActivation();

        bool? activeEvent = null;
        bool subscriberObservedOutsideLock = false;
        session.SessionActiveChanged += (_, isActive) =>
        {
            activeEvent = isActive;
            subscriberObservedOutsideLock = Task.Run(() => !session.IsActive && !session.AcceptsCommands(generation)).GetAwaiter().GetResult();
        };
        Assert.IsTrue(await session.RestoreAsync(() => Task.FromResult(true), endSession: true));
        Assert.IsFalse(activeEvent);
        Assert.IsTrue(subscriberObservedOutsideLock);
    }

    [TestMethod]
    public void GameProfileMatcher_MatchesFullPathFirstThenRuntimeExecutableName()
    {
        var gameA = new GameProfile
        {
            Id = "a",
            ExecutablePath = @"C:\Games\A\launcher.exe",
            RuntimeExecutables = [@"C:\Games\A\Binaries\Win64\game-shipping.exe"]
        };
        var gameB = new GameProfile
        {
            Id = "b",
            ExecutablePath = @"D:\Games\B\launcher.exe"
        };

        var matcher = new GameProfileMatcher([gameA, gameB]);

        Assert.AreSame(gameB, matcher.Match(@"D:\Games\B\launcher.exe"));
        Assert.AreSame(gameA, matcher.Match(@"E:\Other\Win64\game-shipping.exe"));
    }

    [TestMethod]
    public async Task GameLaunchWatcher_UnhooksWhileActive_IgnoresOtherApps_AndRehooksOnExit()
    {
        var platform = new FakeWatcherPlatform();
        var game1Proc = new FakeTrackedProcess(100, new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc));
        var game2Proc = new FakeTrackedProcess(200, new DateTime(2026, 1, 1, 0, 1, 0, DateTimeKind.Utc));
        var game1 = new GameProfile
        {
            Id = "g1",
            DisplayName = "Game 1",
            ExecutablePath = @"D:\Games\G1\launcher.exe",
            RuntimeExecutables = [@"D:\Games\G1\game1-shipping.exe"],
            PowerMode = 5
        };
        var game2 = new GameProfile
        {
            Id = "g2",
            DisplayName = "Game 2",
            ExecutablePath = @"D:\Games\G2\game2.exe",
            PowerMode = 4
        };

        platform.RegisterProcess(100, @"D:\Games\G1\game1-shipping.exe", game1Proc);
        platform.RegisterProcess(200, @"D:\Games\G2\game2.exe", game2Proc);
        platform.ForegroundPid = 100;

        var launched = new List<string>();
        var exitedTcs = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var launchedTcs = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        int exitCount = 0;

        using var watcher = new GameLaunchWatcher(
            () => [game1, game2],
            (profile, _) =>
            {
                launched.Add(profile.Id);
                launchedTcs.TrySetResult();
                return Task.CompletedTask;
            },
            () =>
            {
                Interlocked.Increment(ref exitCount);
                exitedTcs.TrySetResult();
                return Task.CompletedTask;
            },
            platform);

        await launchedTcs.Task.WaitAsync(TimeSpan.FromSeconds(3));
        Assert.AreEqual(1, platform.SetHookCount);
        Assert.AreEqual(1, platform.UnhookCount);
        Assert.IsFalse(watcher.IsHookRegistered);
        Assert.IsTrue(watcher.IsSessionActive);
        CollectionAssert.AreEqual(new[] { "g1" }, launched);

        // Alt+Tab to another game or desktop while active must be ignored.
        platform.ForegroundPid = 200;
        platform.RaiseForegroundChanged();
        await watcher.EvaluateForegroundNowAsync();
        CollectionAssert.AreEqual(new[] { "g1" }, launched);

        // Exit game1 -> restores, disposes handle, re-hooks, and evaluates foreground (which is now game2).
        platform.ForegroundPid = 0; // Keep desktop in foreground on exit so we can assert re-hook cleanly.
        game1Proc.TriggerExit();
        await exitedTcs.Task.WaitAsync(TimeSpan.FromSeconds(3));

        Assert.AreEqual(1, exitCount);
        Assert.IsTrue(game1Proc.Disposed);
        Assert.IsFalse(watcher.IsSessionActive);

        // Exit callback completes before re-hook; wait briefly so CI scheduling does not race the assertion.
        await WaitForForegroundHookAsync(watcher);
        Assert.AreEqual(2, platform.SetHookCount);
    }

    private static async Task WaitForForegroundHookAsync(GameLaunchWatcher watcher)
    {
        var hookDeadline = DateTime.UtcNow + TimeSpan.FromSeconds(3);
        while (!watcher.IsHookRegistered && DateTime.UtcNow < hookDeadline)
            await Task.Delay(10);

        Assert.IsTrue(watcher.IsHookRegistered);
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public async Task GameLaunchWatcher_EndsSessionWhenProfileIsDisabledOrRemoved(bool remove)
    {
        var platform = new FakeWatcherPlatform();
        var gameProc = new FakeTrackedProcess(300, new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc));
        var game = new GameProfile { Id = "g3", DisplayName = "Game 3", ExecutablePath = @"D:\Games\G3\g3.exe", PowerMode = 5 };
        platform.RegisterProcess(300, @"D:\Games\G3\g3.exe", gameProc);
        platform.ForegroundPid = 300;

        int launchCount = 0;
        int exitCount = 0;
        var launchedTcs = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);

        using var watcher = new GameLaunchWatcher(
            () => [game],
            (_, _) =>
            {
                Interlocked.Increment(ref launchCount);
                launchedTcs.TrySetResult();
                return Task.CompletedTask;
            },
            () =>
            {
                Interlocked.Increment(ref exitCount);
                return Task.CompletedTask;
            },
            platform);

        await launchedTcs.Task.WaitAsync(TimeSpan.FromSeconds(3));
        Assert.AreEqual(1, launchCount);

        // Resume while game is still running: must NOT re-apply profile.
        await watcher.RecheckForegroundAfterResumeAsync();
        Assert.AreEqual(1, launchCount);
        Assert.AreEqual(0, exitCount);
        Assert.IsTrue(watcher.IsSessionActive);

        var disabled = game.Copy();
        disabled.Enabled = false;
        await watcher.UpdateProfilesAsync(remove ? [] : [disabled], enabled: true);
        Assert.AreEqual(1, exitCount);
        Assert.IsFalse(watcher.IsSessionActive);
        Assert.IsTrue(gameProc.Disposed);
        await watcher.EvaluateForegroundNowAsync();
        Assert.IsFalse(await watcher.TryActivateKnownProcessAsync(300));
        Assert.AreEqual(1, launchCount);
    }

    [TestMethod]
    public async Task GameLaunchWatcher_HandlesRapidExitBeforeLaunch()
    {
        var platform = new FakeWatcherPlatform();
        var gameProc = new FakeTrackedProcess(400, DateTime.UtcNow);
        gameProc.TriggerExit(); // Already exited before watcher opens it.
        var game = new GameProfile { Id = "g4", DisplayName = "Game 4", ExecutablePath = @"D:\Games\G4\g4.exe", PowerMode = 5 };
        platform.RegisterProcess(400, @"D:\Games\G4\g4.exe", gameProc);
        platform.ForegroundPid = 400;

        int launchCount = 0;
        using var watcher = new GameLaunchWatcher(
            () => [game],
            (_, _) => { Interlocked.Increment(ref launchCount); return Task.CompletedTask; },
            () => Task.CompletedTask,
            platform);

        await watcher.EvaluateForegroundNowAsync();
        Assert.AreEqual(0, launchCount);
        Assert.IsFalse(watcher.IsSessionActive);
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public async Task GameLaunchWatcher_HandoffsToForegroundReplacementProcessWithoutBouncing(bool resume)
    {
        var platform = new FakeWatcherPlatform();
        var launcherProc = new FakeTrackedProcess(500, new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc));
        var gameProc = new FakeTrackedProcess(501, new DateTime(2026, 1, 1, 0, 0, 2, DateTimeKind.Utc));
        var game = new GameProfile
        {
            Id = "g5",
            DisplayName = "Game 5",
            ExecutablePath = @"D:\Games\G5\launcher.exe",
            RuntimeExecutables = [@"D:\Games\G5\Binaries\game5-shipping.exe"],
            PowerMode = 5
        };

        platform.RegisterProcess(500, @"D:\Games\G5\launcher.exe", launcherProc);
        platform.RegisterProcess(501, @"D:\Games\G5\Binaries\game5-shipping.exe", gameProc);
        platform.ForegroundPid = 500;

        int launchCount = 0;
        int exitCount = 0;
        var launchedTcs = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var exitedTcs = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);

        using var watcher = new GameLaunchWatcher(
            () => [game],
            (_, _) =>
            {
                Interlocked.Increment(ref launchCount);
                launchedTcs.TrySetResult();
                return Task.CompletedTask;
            },
            () =>
            {
                Interlocked.Increment(ref exitCount);
                exitedTcs.TrySetResult();
                return Task.CompletedTask;
            },
            platform);

        await launchedTcs.Task.WaitAsync(TimeSpan.FromSeconds(3));
        Assert.AreEqual(1, launchCount);
        Assert.IsTrue(watcher.IsSessionActive);

        // Launcher exits while the real game process is now foreground.
        platform.ForegroundPid = 501;
        if (resume)
        {
            launcherProc.ExitWithoutNotification();
            await watcher.RecheckForegroundAfterResumeAsync();
        }
        else
        {
            launcherProc.TriggerExit();
        }

        // Wait briefly for the async exit handler to transfer the session.
        for (int i = 0; i < 30 && !launcherProc.Disposed; i++)
            await Task.Delay(20);

        Assert.IsTrue(launcherProc.Disposed);
        Assert.AreEqual(1, launchCount);
        Assert.AreEqual(0, exitCount);
        Assert.IsTrue(watcher.IsSessionActive);
        Assert.IsFalse(watcher.IsHookRegistered);

        // Now the real game exits with no replacement -> session ends cleanly.
        platform.ForegroundPid = 0;
        gameProc.TriggerExit();
        await exitedTcs.Task.WaitAsync(TimeSpan.FromSeconds(3));

        Assert.AreEqual(1, exitCount);
        Assert.IsTrue(gameProc.Disposed);
        Assert.IsFalse(watcher.IsSessionActive);
        await WaitForForegroundHookAsync(watcher);
    }

    [TestMethod]
    public async Task GameLaunchWatcher_HandoffsToRunningProcessWhenForegroundIsNotGame_AndDoesNotHandoffToDifferentGame()
    {
        var platform = new FakeWatcherPlatform();
        var launcherProc = new FakeTrackedProcess(600, new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc));
        var game1Proc = new FakeTrackedProcess(601, new DateTime(2026, 1, 1, 0, 0, 2, DateTimeKind.Utc));
        var otherGameProc = new FakeTrackedProcess(700, new DateTime(2026, 1, 1, 0, 0, 3, DateTimeKind.Utc));
        var game1 = new GameProfile
        {
            Id = "g6",
            DisplayName = "Game 6",
            ExecutablePath = @"D:\Games\G6\splash.exe",
            RuntimeExecutables = [@"D:\Games\G6\g6.exe"],
            PowerMode = 5
        };
        var game2 = new GameProfile
        {
            Id = "g7",
            DisplayName = "Game 7",
            ExecutablePath = @"D:\Games\G7\g6.exe",
            PowerMode = 4
        };

        platform.RegisterProcess(600, @"D:\Games\G6\splash.exe", launcherProc);
        platform.RegisterProcess(601, @"D:\Games\G6\g6.exe", game1Proc);
        // Another game's exact path must beat this profile's filename match.
        platform.RegisterProcess(700, @"D:\Games\G7\g6.exe", otherGameProc);
        platform.ForegroundPid = 600;

        int launchCount = 0;
        int exitCount = 0;
        var launchedTcs = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var exitedTcs = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);

        using var watcher = new GameLaunchWatcher(
            () => [game1, game2],
            (_, _) =>
            {
                Interlocked.Increment(ref launchCount);
                launchedTcs.TrySetResult();
                return Task.CompletedTask;
            },
            () =>
            {
                Interlocked.Increment(ref exitCount);
                exitedTcs.TrySetResult();
                return Task.CompletedTask;
            },
            platform);

        await launchedTcs.Task.WaitAsync(TimeSpan.FromSeconds(3));

        // Splash exits while foreground is desktop (0), but g6.exe (601) is running -> should hand off via running process scan.
        platform.ForegroundPid = 0;
        launcherProc.TriggerExit();

        for (int i = 0; i < 30 && !launcherProc.Disposed; i++)
            await Task.Delay(20);

        Assert.IsTrue(launcherProc.Disposed);
        Assert.AreEqual(1, launchCount);
        Assert.AreEqual(0, exitCount);
        Assert.IsTrue(watcher.IsSessionActive);

        // Now g6.exe exits while only game2 (700) is running -> must NOT hand off to game2; must end session.
        game1Proc.TriggerExit();
        await exitedTcs.Task.WaitAsync(TimeSpan.FromSeconds(3));

        Assert.AreEqual(1, exitCount);
        Assert.IsTrue(game1Proc.Disposed);
        Assert.IsFalse(watcher.IsSessionActive);
    }
}
