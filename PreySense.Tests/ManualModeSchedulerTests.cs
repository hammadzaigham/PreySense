using PreySense.Core.Hardware;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
public class ManualModeSchedulerTests
{
    private static readonly TimeSpan TestTimeout = TimeSpan.FromSeconds(3);

    [TestMethod]
    public async Task FixedWindowCoalescesBurstAndNextWindowStartsAfterConfirmation()
    {
        var events = new List<string>();
        var firstWindow = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var confirm = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var applying = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var released = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        int windows = 0;
        var scheduler = new ManualModeScheduler(
            _ => { events.Add("enter"); return Task.FromResult(true); },
            () =>
            {
                events.Add("exit");
                if (applying.Task.IsCompleted) released.SetResult();
            },
            (_, _) => Task.FromResult(true),
            mode =>
            {
                events.Add($"apply {mode}");
                if (mode == 0) return Task.FromResult(true);
                applying.SetResult();
                return confirm.Task;
            },
            (duration, token) =>
            {
                events.Add($"delay {duration.TotalMilliseconds}");
                if (++windows == 1) return firstWindow.Task.WaitAsync(token);
                return Task.Delay(Timeout.Infinite, token);
            });

        await scheduler.RequestAsync(0);
        Assert.IsTrue(scheduler.IsPending);
        Assert.IsNull(scheduler.PendingMode);
        await scheduler.RequestAsync(4);
        await scheduler.RequestAsync(1);
        await scheduler.RequestAsync(5);
        Assert.AreEqual((byte)5, scheduler.PendingMode);
        string delay = $"delay {AcerOperatingModeTiming.TransitionMilliseconds}";
        CollectionAssert.AreEqual(new[] { "enter", delay, "apply 0", "exit" }, events);

        firstWindow.SetResult();
        await applying.Task.WaitAsync(TestTimeout);
        Assert.AreEqual(1, windows);
        confirm.SetResult(true);
        await released.Task.WaitAsync(TestTimeout);
        scheduler.Stop();
        Assert.IsFalse(scheduler.IsPending);
        Assert.AreEqual(2, windows);
        CollectionAssert.AreEqual(new[] { "enter", delay, "apply 0", "exit", "enter", "apply 5", delay, "exit" },
            events);
    }

    [TestMethod]
    public async Task ReadsLatestSelectionUnderGateAndSkipsRedundantWriteWithoutCooldown()
    {
        var gate = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var events = new List<string>();
        var scheduler = new ManualModeScheduler(
            _ => gate.Task,
            () => events.Add("exit"),
            (mode, _) => { events.Add($"check {mode}"); return Task.FromResult(false); },
            _ => { events.Add("write"); return Task.FromResult(true); },
            (_, _) => { events.Add("delay"); return Task.CompletedTask; });

        Task first = scheduler.RequestAsync(1);
        await scheduler.RequestAsync(4);
        Assert.IsEmpty(events);
        gate.SetResult(true);
        await first.WaitAsync(TestTimeout);
        CollectionAssert.AreEqual(new[] { "check 4", "exit" }, events);
        Assert.IsFalse(scheduler.IsPending);
    }

    [TestMethod]
    public async Task SelectionChangedDuringReadSkipsStaleWriteAndProcessesReplacement()
    {
        var read = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var writes = new List<byte>();
        var scheduler = new ManualModeScheduler(
            _ => Task.FromResult(true), () => { },
            (mode, _) => mode == 0 ? read.Task : Task.FromResult(true),
            mode => { writes.Add(mode); return Task.FromResult(true); },
            (_, _) => Task.CompletedTask);

        Task first = scheduler.RequestAsync(0);
        await scheduler.RequestAsync(6);
        read.SetResult(true);
        await first.WaitAsync(TestTimeout);
        CollectionAssert.AreEqual(new byte[] { 6 }, writes);
        Assert.IsFalse(scheduler.IsPending);
    }

    [TestMethod]
    public async Task CanceledApplyCannotRetireReplacementAndShutdownRejectsFurtherSelections()
    {
        using var gate = new SemaphoreSlim(1, 1);
        var applying = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var writes = new List<byte>();
        var scheduler = new ManualModeScheduler(
            async token => { await gate.WaitAsync(token); return true; },
            () => gate.Release(),
            (_, _) => Task.FromResult(true),
            mode => { writes.Add(mode); return mode == 0 ? applying.Task : Task.FromResult(true); },
            (_, token) => Task.Delay(Timeout.Infinite, token));

        Task first = scheduler.RequestAsync(0);
        await scheduler.RequestAsync(4);
        scheduler.Cancel();
        Task replacement = scheduler.RequestAsync(5);
        Assert.IsFalse(replacement.IsCompleted);
        applying.SetResult(true);
        await Task.WhenAll(first, replacement).WaitAsync(TestTimeout);
        Assert.AreEqual(1, gate.CurrentCount);
        Assert.IsTrue(scheduler.IsPending);
        await scheduler.RequestAsync(6);
        scheduler.Stop();
        await scheduler.RequestAsync(1);
        Assert.IsFalse(scheduler.IsPending);
        Assert.IsNull(scheduler.PendingMode);
        CollectionAssert.AreEqual(new byte[] { 0, 5 }, writes);
    }

    [TestMethod]
    public async Task ShutdownCancelsGateWaitWithoutReleasingAnotherOwnersGate()
    {
        using var gate = new SemaphoreSlim(0, 1);
        var scheduler = new ManualModeScheduler(
            async token => { await gate.WaitAsync(token); return true; },
            () => gate.Release(),
            (_, _) => Task.FromResult(true),
            _ => Task.FromResult(true));

        Task selection = scheduler.RequestAsync(4);
        Assert.IsFalse(selection.IsCompleted);
        scheduler.Stop();
        await selection.WaitAsync(TestTimeout);
        Assert.AreEqual(0, gate.CurrentCount);
        Assert.IsFalse(scheduler.IsPending);
        Assert.IsNull(scheduler.PendingMode);
    }
}
