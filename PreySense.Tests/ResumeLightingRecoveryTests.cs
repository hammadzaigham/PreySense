using System;
using System.Collections.Generic;
using System.Drawing;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Threading;
using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public sealed class ResumeLightingRecoveryTests
{
    [System.Runtime.InteropServices.DllImport("user32.dll", SetLastError = true)]
    private static extern bool PostMessage(nint window, int message, nint wParam, nint lParam);

    [TestMethod]
    [TestCategory("UI")]
    public void HiddenWindowRoutesNativePowerMessagesUntilDisposal() => WpfTestApplication.Invoke(() =>
    {
        using var source = new System.Windows.Interop.HwndSource(
            new System.Windows.Interop.HwndSourceParameters("Power notification test") { WindowStyle = 0 });
        var received = new List<SessionPowerEvent>();
        using var watcher = new SessionPowerWatcher(source, _ => { }, received.Add);
        var registration = typeof(SessionPowerWatcher).GetField("_powerRegistration",
            System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic);
        Assert.AreNotEqual(IntPtr.Zero, (IntPtr)registration!.GetValue(watcher)!);
        // Synthetic messages go only to the test HWND, with no session or hardware attached.
        foreach (int code in new[] { 4, 18, 7, 10 })
            Assert.IsTrue(PostMessage(source.Handle, 0x0218, code, 0));
        PumpDispatcher();
        watcher.Dispose();
        Assert.IsTrue(PostMessage(source.Handle, 0x0218, 4, 0));
        PumpDispatcher();
        CollectionAssert.AreEqual(new[] { SessionPowerEvent.Suspend, SessionPowerEvent.ResumeAutomatic,
            SessionPowerEvent.ResumeInteractive }, received);
    });

    [TestMethod]
    public void NativeWake_WithoutDisplayNotifications_RecoversOnceAndRearmsOnSuspend() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { PowerSource = PowerSourceKind.Unknown };
        using var vm = new MainViewModel(hw) { ResumeLightingRecoveryDelays = [TimeSpan.Zero] };
        Assert.IsTrue(vm.OnSessionPowerChanged(SessionPowerEvent.ResumeAutomatic));
        WaitWithDispatcherPump(vm.SessionResumeTask);
        WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);
        Assert.IsFalse(vm.OnSessionPowerChanged(SessionPowerEvent.ResumeInteractive));
        Assert.IsFalse(vm.OnSessionPowerChanged(SessionPowerEvent.ResumeAutomatic));
        Assert.IsFalse(vm.OnSessionDisplayChanged(1));
        Assert.HasCount(2, hw.ZoneWrites);

        vm.OnSessionPowerChanged(SessionPowerEvent.Suspend);
        Assert.IsTrue(vm.OnSessionPowerChanged(SessionPowerEvent.ResumeInteractive));
        Assert.IsFalse(vm.OnSessionPowerChanged(SessionPowerEvent.ResumeAutomatic));
        WaitWithDispatcherPump(vm.SessionResumeTask);
        WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);
        Assert.HasCount(4, hw.ZoneWrites);
    });

    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public void BackgroundWake_DefersWritesAndCombinesInteractiveAndDisplayReturn(bool displayFirst) => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { RequiresDisplayWakeLightingRecovery = true, PowerSource = PowerSourceKind.Unknown };
        using var vm = new MainViewModel(hw) { ResumeLightingRecoveryDelays = [TimeSpan.Zero] };
        vm.OnSessionDisplayChanged(0);
        vm.OnSessionPowerChanged(SessionPowerEvent.Suspend);
        Assert.IsTrue(vm.OnSessionPowerChanged(SessionPowerEvent.ResumeAutomatic));
        Assert.IsFalse(vm.OnSessionPowerChanged(SessionPowerEvent.ResumeAutomatic));
        PumpDispatcher();
        Assert.IsTrue(vm.SessionResumeTask.IsCompleted);
        Assert.IsNull(vm.LastResumeLightingRecoveryTask);
        Assert.IsEmpty(hw.ZoneWrites);

        if (displayFirst) Assert.IsFalse(vm.OnSessionDisplayChanged(1));
        Assert.IsFalse(vm.OnSessionPowerChanged(SessionPowerEvent.ResumeInteractive));
        if (!displayFirst) Assert.IsFalse(vm.OnSessionDisplayChanged(1));
        WaitWithDispatcherPump(vm.SessionResumeTask);
        WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);
        Assert.HasCount(2, hw.ZoneWrites);
    });

    [TestMethod]
    public void DisplayReturnsBeforeNativeResume_RecoversInputOnceAndSupersedesFallback() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { RequiresDisplayWakeLightingRecovery = true, PowerSource = PowerSourceKind.Unknown };
        using var vm = new MainViewModel(hw) { ResumeLightingRecoveryDelays = [TimeSpan.FromMilliseconds(50)] };
        vm.OnSessionPowerChanged(SessionPowerEvent.Suspend);
        vm.OnSessionDisplayChanged(0);
        Assert.IsTrue(vm.OnSessionDisplayChanged(1));
        var displayRecovery = vm.LastResumeLightingRecoveryTask;
        Assert.IsNotNull(displayRecovery);
        Assert.IsFalse(vm.OnSessionPowerChanged(SessionPowerEvent.ResumeAutomatic));
        WaitWithDispatcherPump(vm.SessionResumeTask);
        WaitWithDispatcherPump(displayRecovery);
        WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);
        Assert.HasCount(2, hw.ZoneWrites);
    });

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void SuspendDuringResume_DropsStaleWorkAndPreservesANewWake(bool wakeAgain) => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { PowerSource = PowerSourceKind.Unknown };
        using var vm = new MainViewModel(hw) { ResumeLightingRecoveryDelays = [TimeSpan.Zero] };
        var dispatcher = Dispatcher.CurrentDispatcher;
        bool interrupted = false;
        hw.OnPowerRead = () => dispatcher.BeginInvoke(DispatcherPriority.Send, new Action(() =>
        {
            interrupted = true;
            vm.OnSessionPowerChanged(SessionPowerEvent.Suspend);
            if (wakeAgain) vm.OnSessionPowerChanged(SessionPowerEvent.ResumeAutomatic);
        }));
        vm.OnSessionPowerChanged(SessionPowerEvent.ResumeInteractive);
        WaitWithDispatcherPump(vm.SessionResumeTask);
        Assert.IsTrue(interrupted);
        if (wakeAgain)
        {
            WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);
            Assert.HasCount(2, hw.ZoneWrites);
        }
        else
        {
            Assert.IsNull(vm.LastResumeLightingRecoveryTask);
            Assert.IsEmpty(hw.ZoneWrites);
        }
    });

    [TestMethod]
    public void SecondSuspendOrDisposal_CancelsQueuedRecovery() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware();
        using var vm = new MainViewModel(hw);
        vm.OnSessionPowerChanged(SessionPowerEvent.ResumeInteractive);
        vm.OnSessionPowerChanged(SessionPowerEvent.Suspend);
        WaitWithDispatcherPump(vm.SessionResumeTask);
        Assert.IsEmpty(hw.ZoneWrites);
        vm.OnSessionPowerChanged(SessionPowerEvent.ResumeCritical);
        vm.Dispose();
        WaitWithDispatcherPump(vm.SessionResumeTask);
        Assert.IsFalse(vm.OnSessionPowerChanged(SessionPowerEvent.ResumeInteractive));
        Assert.IsEmpty(hw.ZoneWrites);
    });

    [TestMethod]
    public void DisplayWake_WithoutResume_OnlyRestoresAffectedKeyboardsOncePerCycle() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { RequiresDisplayWakeLightingRecovery = true };
        using var vm = new MainViewModel(hw)
        {
            ResumeLightingRecoveryDelays = [TimeSpan.FromMilliseconds(10)]
        };
        Assert.IsFalse(vm.OnSessionDisplayChanged(1));
        Assert.IsFalse(vm.OnSessionDisplayChanged(2));
        Assert.IsFalse(vm.OnSessionDisplayChanged(1));
        Assert.IsNull(vm.LastResumeLightingRecoveryTask);
        Assert.IsFalse(vm.OnSessionDisplayChanged(0));
        Assert.IsFalse(vm.OnSessionDisplayChanged(2));
        Assert.IsNull(vm.LastResumeLightingRecoveryTask);
        Assert.IsTrue(vm.OnSessionDisplayChanged(1));
        var recovery = vm.LastResumeLightingRecoveryTask;
        Assert.IsNotNull(recovery);
        Assert.IsFalse(vm.OnSessionDisplayChanged(1));
        Assert.AreSame(recovery, vm.LastResumeLightingRecoveryTask);
        WaitWithDispatcherPump(recovery);
        Assert.HasCount(1, hw.ZoneWrites);
        Assert.AreEqual(Color.FromArgb(0xAB, 0xCD, 0xEF), hw.ZoneWrites[0].Z1);
        Assert.AreEqual(40, hw.ZoneWrites[0].Brightness);
        CollectionAssert.AreEqual(new[] { 60 }, hw.TimeoutWrites, "Rearm the timer once after restoring the keyboard.");

        hw.RequiresDisplayWakeLightingRecovery = false;
        vm.OnSessionDisplayChanged(0);
        Assert.IsTrue(vm.OnSessionDisplayChanged(1));
        Assert.AreSame(recovery, vm.LastResumeLightingRecoveryTask);
    });

    [TestMethod]
    public void Resume_RestoresLightingAndTimeout_WhenPowerSourceIsUnknown() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { PowerSource = PowerSourceKind.Unknown };
        using var vm = new MainViewModel(hw)
        {
            ResumeLightingRecoveryDelays = [TimeSpan.FromMilliseconds(20)]
        };

        WaitWithDispatcherPump(vm.RestoreSessionSettingsAsync("resume"));
        Assert.IsNotNull(vm.LastResumeLightingRecoveryTask);
        WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);

        Assert.IsGreaterThanOrEqualTo(2, hw.ZoneWrites.Count,
            "Resume with Unknown power source must still perform immediate restore and delayed recovery.");
        Assert.AreEqual(Color.FromArgb(0xAB, 0xCD, 0xEF), hw.ZoneWrites[^1].Z1);
        Assert.AreEqual(40, hw.ZoneWrites[^1].Brightness);
        Assert.Contains(60, hw.TimeoutWrites, "Backlight timeout must still be restored when power source is Unknown.");
    });

    [TestMethod]
    public void Resume_RestoresLightingAndTimeout_WhenExclusiveGameSessionIsActive() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { PowerSource = PowerSourceKind.Ac };
        using var vm = new MainViewModel(hw)
        {
            ResumeLightingRecoveryDelays = [TimeSpan.FromMilliseconds(20)],
            DriverTuningExecutor = _ => new(true, "ok")
        };

        var game = new GameProfile
        {
            Id = "resume-game",
            DisplayName = "Resume Test Game",
            ExecutablePath = @"C:\Games\ResumeTest\game.exe",
            PowerMode = 0x04,
            FanMode = FanControlMode.Auto
        };
        vm.GameProfiles.Add(game);
        Assert.IsTrue(WaitWithDispatcherPump(vm.StartExclusiveGameSessionAsync(
            game, new GameLaunchContext((uint)Environment.ProcessId, null, game.ExecutablePath))));
        try
        {
            int writesBeforeResume = hw.ZoneWrites.Count;
            int timeoutsBeforeResume = hw.TimeoutWrites.Count;

            WaitWithDispatcherPump(vm.RestoreSessionSettingsAsync("resume"));
            Assert.IsNotNull(vm.LastResumeLightingRecoveryTask);
            WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);

            Assert.IsGreaterThanOrEqualTo(writesBeforeResume + 2, hw.ZoneWrites.Count,
                "Active game session early return must still restore keyboard lighting on resume.");
            Assert.AreEqual(Color.FromArgb(0xAB, 0xCD, 0xEF), hw.ZoneWrites[^1].Z1);
            Assert.IsGreaterThan(timeoutsBeforeResume, hw.TimeoutWrites.Count);
        }
        finally
        {
            WaitWithDispatcherPump(vm.EndExclusiveGameSessionAsync());
        }
    });

    [TestMethod]
    public void Resume_RestoresLighting_WhenSessionRestorationStepThrows() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware
        {
            PowerSource = PowerSourceKind.Ac,
            ThrowOnGetPowerSource = true
        };
        using var vm = new MainViewModel(hw)
        {
            ResumeLightingRecoveryDelays = [TimeSpan.FromMilliseconds(20)]
        };

        WaitWithDispatcherPump(vm.RestoreSessionSettingsAsync("resume"));
        Assert.IsNotNull(vm.LastResumeLightingRecoveryTask);
        WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);

        Assert.IsGreaterThanOrEqualTo(2, hw.ZoneWrites.Count,
            "Resume lighting restoration must still run even if an unrelated session step throws.");
        Assert.AreEqual(Color.FromArgb(0xAB, 0xCD, 0xEF), hw.ZoneWrites[^1].Z1);
        Assert.Contains(60, hw.TimeoutWrites);
    });

    [TestMethod]
    public void Resume_RetriesBoundedRecoveryUntilPseeVerified_AndReappliesOverFirmwareReset() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { PowerSource = PowerSourceKind.Ac };
        int verifyCalls = 0;
        using var vm = new MainViewModel(hw)
        {
            ResumeLightingRecoveryDelays =
            [
                TimeSpan.FromMilliseconds(15),
                TimeSpan.FromMilliseconds(15),
                TimeSpan.FromMilliseconds(15)
            ],
            ResumeLightingVerificationProvider = () =>
            {
                verifyCalls++;
                // Immediate restore (1) and recovery attempt 1 (2) see unverified PSEE; attempt 2 (3) succeeds.
                bool verified = verifyCalls >= 3;
                return (true, verified, "EC WMI (Keyboard (3 zones))", verified ? "verified (0x34)" : "bit 4 clear (0x24)");
            }
        };

        // Simulate firmware resetting lighting after the immediate restore write.
        hw.SimulateFirmwareResetAfterWriteCount = 1;

        WaitWithDispatcherPump(vm.RestoreSessionSettingsAsync("resume"));
        Assert.IsNotNull(vm.LastResumeLightingRecoveryTask);
        WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);

        Assert.AreEqual(3, verifyCalls, "Recovery must stop once PSEE verification succeeds on attempt 2.");
        Assert.HasCount(3, hw.ZoneWrites, "Expected immediate + 2 bounded recovery writes.");
        Assert.AreEqual(Color.FromArgb(0xAB, 0xCD, 0xEF), hw.ZoneWrites[^1].Z1);
        Assert.IsFalse(hw.FirmwareResetActive, "Recovery must overwrite the post-wake firmware lighting reset.");
    });

    [TestMethod]
    public void Resume_BoundedRecoveryCapsAttemptsOnPersistentFailure() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { PowerSource = PowerSourceKind.Ac };
        int verifyCalls = 0;
        using var vm = new MainViewModel(hw)
        {
            ResumeLightingRecoveryDelays =
            [
                TimeSpan.FromMilliseconds(10),
                TimeSpan.FromMilliseconds(10),
                TimeSpan.FromMilliseconds(10)
            ],
            ResumeLightingVerificationProvider = () =>
            {
                verifyCalls++;
                return (true, false, "EC WMI (Keyboard (3 zones))", "bit 4 clear (0x24)");
            }
        };

        WaitWithDispatcherPump(vm.RestoreSessionSettingsAsync("resume"));
        Assert.IsNotNull(vm.LastResumeLightingRecoveryTask);
        WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);

        // 1 immediate + 3 bounded delayed attempts = 4 total checks/writes, then stops.
        Assert.AreEqual(4, verifyCalls);
        Assert.HasCount(4, hw.ZoneWrites);
    });

    [TestMethod]
    public void Resume_InitialPseeVerificationSuccess_StillRunsSecondDelayedConfirmationForLateFirmwareReset() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { PowerSource = PowerSourceKind.Ac };
        int verifyCalls = 0;
        using var vm = new MainViewModel(hw)
        {
            ResumeLightingRecoveryDelays =
            [
                TimeSpan.FromMilliseconds(15),
                TimeSpan.FromMilliseconds(15),
                TimeSpan.FromMilliseconds(15)
            ],
            ResumeLightingVerificationProvider = () =>
            {
                verifyCalls++;
                return (true, true, "EC WMI (Keyboard (3 zones))", "verified (0x34)");
            }
        };

        // Simulate firmware resetting lighting after attempt 1 (write 2), before attempt 2 (write 3).
        hw.SimulateFirmwareResetAfterWriteCount = 2;

        WaitWithDispatcherPump(vm.RestoreSessionSettingsAsync("resume"));
        Assert.IsNotNull(vm.LastResumeLightingRecoveryTask);
        WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);

        Assert.AreEqual(3, verifyCalls, "Immediate + 2 confirmation attempts must run before stopping early on verified PSEE.");
        Assert.HasCount(3, hw.ZoneWrites);
        Assert.IsFalse(hw.FirmwareResetActive, "Second delayed confirmation must overwrite a late post-wake firmware reset.");
    });

    [TestMethod]
    public void Resume_NewUserLightingSelectionCancelsPendingRecoveryRetry() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { PowerSource = PowerSourceKind.Ac };
        using var vm = new MainViewModel(hw)
        {
            ResumeLightingRecoveryDelays =
            [
                TimeSpan.FromMilliseconds(120),
                TimeSpan.FromMilliseconds(120)
            ],
            ResumeLightingVerificationProvider = () => (true, false, "EC WMI (Keyboard (3 zones))", "bit 4 clear (0x24)")
        };

        WaitWithDispatcherPump(vm.RestoreSessionSettingsAsync("resume"));
        int writesAfterImmediate = hw.ZoneWrites.Count;
        Assert.AreEqual(1, writesAfterImmediate);

        // User selects a new custom color while the delayed recovery retry is pending.
        vm.SetZoneColor("#FF1122");
        PumpDispatcherFor(TimeSpan.FromMilliseconds(130));
        WaitWithDispatcherPump(vm.LastResumeLightingRecoveryTask!);
        PumpDispatcherFor(TimeSpan.FromMilliseconds(50));

        // The user's #FF1122 commit must remain the latest write; the stale resume retry must not override it.
        Assert.IsGreaterThanOrEqualTo(writesAfterImmediate + 1, hw.ZoneWrites.Count);
        Assert.AreEqual(Color.FromArgb(0xFF, 0x11, 0x22), hw.ZoneWrites[^1].Z1);
    });

    private static void RunWithSavedCustomColor(Action body)
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            store.Update(cfg =>
            {
                cfg.Lighting.Keyboard = new KeyboardLightingConfig
                {
                    Enabled = true,
                    Brightness = 40,
                    BacklightTimeoutSeconds = 60,
                    EffectTag = "HW:0",
                    PresetTheme = "Custom",
                    SelectedColorHex = "#ABCDEF",
                    SyncZones = true,
                    Zone1ColorHex = "#ABCDEF",
                    Zone2ColorHex = "#ABCDEF",
                    Zone3ColorHex = "#ABCDEF",
                    Zone4ColorHex = "#ABCDEF"
                };
            });
            WpfTestApplication.Invoke(body);
        }
        finally
        {
            store.Save(original);
        }
    }

    private static void WaitWithDispatcherPump(Task task)
    {
        var deadline = DateTime.UtcNow + TimeSpan.FromSeconds(10);
        while (!task.IsCompleted)
        {
            if (DateTime.UtcNow > deadline)
                throw new TimeoutException("Timed out waiting for async task on WPF dispatcher.");
            PumpDispatcher();
            Thread.Sleep(5);
        }
        PumpDispatcher();
        task.GetAwaiter().GetResult();
    }

    private static bool WaitWithDispatcherPump(Task<bool> task)
    {
        WaitWithDispatcherPump((Task)task);
        return task.GetAwaiter().GetResult();
    }

    private static void PumpDispatcherFor(TimeSpan duration)
    {
        var end = DateTime.UtcNow + duration;
        while (DateTime.UtcNow < end)
        {
            PumpDispatcher();
            Thread.Sleep(10);
        }
    }

    private static void PumpDispatcher()
    {
        var frame = new DispatcherFrame();
        Dispatcher.CurrentDispatcher.BeginInvoke(
            DispatcherPriority.Background,
            new DispatcherOperationCallback(_ => { frame.Continue = false; return null; }),
            null);
        Dispatcher.PushFrame(frame);
    }

    private sealed class FakeResumeLightingHardware : MockHardwareService, IHardwareService
    {
        public bool RequiresDisplayWakeLightingRecovery { get; set; }
        public PowerSourceKind PowerSource { get; set; } = PowerSourceKind.Ac;
        public bool ThrowOnGetPowerSource { get; set; }
        public int SimulateFirmwareResetAfterWriteCount { get; set; }
        public bool FirmwareResetActive { get; private set; }
        public List<(Color Z1, Color Z2, Color Z3, Color Z4, byte Brightness)> ZoneWrites { get; } = [];
        public List<int> TimeoutWrites { get; } = [];

        public Action? OnPowerRead;
        public override PowerSourceKind GetPowerSource()
        {
            Interlocked.Exchange(ref OnPowerRead, null)?.Invoke();
            return ThrowOnGetPowerSource ? throw new InvalidOperationException("Simulated power source probe fault") : PowerSource;
        }

        bool IHardwareService.TryGetPowerMode(out byte mode)
        {
            mode = CurrentPowerMode;
            return true;
        }

        void IHardwareService.SetRgbAllZones(Color z1, Color z2, Color z3, Color z4, byte brightness)
        {
            FirmwareResetActive = false;
            ZoneWrites.Add((z1, z2, z3, z4, brightness));
            if (SimulateFirmwareResetAfterWriteCount > 0 && ZoneWrites.Count == SimulateFirmwareResetAfterWriteCount)
                FirmwareResetActive = true;
        }

        void IHardwareService.SetKbdBacklightTimeoutSeconds(int seconds) => TimeoutWrites.Add(seconds);
    }
}
