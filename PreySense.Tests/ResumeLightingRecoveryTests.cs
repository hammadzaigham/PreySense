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
    [TestMethod]
    public void DisplayWake_WithoutResume_OnlyRestoresAffectedKeyboardsOncePerCycle() => RunWithSavedCustomColor(() =>
    {
        var hw = new FakeResumeLightingHardware { RequiresDisplayWakeLightingRecovery = true };
        using var vm = new MainViewModel(hw)
        {
            ResumeLightingRecoveryDelays = [TimeSpan.FromMilliseconds(10)]
        };
        vm.OnSessionDisplayChanged(1);
        vm.OnSessionDisplayChanged(2);
        vm.OnSessionDisplayChanged(1);
        Assert.IsNull(vm.LastResumeLightingRecoveryTask);
        vm.OnSessionDisplayChanged(0);
        vm.OnSessionDisplayChanged(2);
        Assert.IsNull(vm.LastResumeLightingRecoveryTask);
        vm.OnSessionDisplayChanged(1);
        var recovery = vm.LastResumeLightingRecoveryTask;
        Assert.IsNotNull(recovery);
        vm.OnSessionDisplayChanged(1);
        Assert.AreSame(recovery, vm.LastResumeLightingRecoveryTask);
        WaitWithDispatcherPump(recovery);
        Assert.HasCount(1, hw.ZoneWrites);
        Assert.AreEqual(Color.FromArgb(0xAB, 0xCD, 0xEF), hw.ZoneWrites[0].Z1);
        Assert.AreEqual(40, hw.ZoneWrites[0].Brightness);
        Assert.Contains(60, hw.TimeoutWrites);

        hw.RequiresDisplayWakeLightingRecovery = false;
        vm.OnSessionDisplayChanged(0);
        vm.OnSessionDisplayChanged(1);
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

        public override PowerSourceKind GetPowerSource() =>
            ThrowOnGetPowerSource ? throw new InvalidOperationException("Simulated power source probe fault") : PowerSource;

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
