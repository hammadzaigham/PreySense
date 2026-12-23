using System.Reflection;
using System.Runtime.CompilerServices;
using System.Collections.ObjectModel;
using System.Drawing;
using System.Windows.Threading;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Rgb;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class ExtendedLightingEditorTests
{
    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public async Task StartupRestoresAuxiliaryLightsAccordingToSavedSyncPreferences(bool sync)
    {
        const string hotkey = "acer-hid-test-65";
        const string logo = "acer-hid-test-83";
        var hardware = new FakeLightingHardware
        {
            Devices =
            [
                new("named-keyboard", "Per-key keyboard", "Keyboard",
                    Enumerable.Range('A', 26).Select(key => new LightingLedInfo(key, ((char)key).ToString())).ToArray(),
                    [new(0, "Static")], "Test"),
                new(hotkey, "Turbo Key", "Hotkey", [new(0, "LED")], [new(2, "Static")], "Test"),
                new(logo, "Cover Logo", "Logo", [new(0, "LED")], [new(2, "Static")], "Test")
            ]
        };
        hardware.Release.Set();
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        MainViewModel? vm = null;
        try
        {
            store.Update(config =>
            {
                config.Lighting.Keyboard = new()
                {
                    EffectTag = "HW:0", PresetTheme = "Custom", Brightness = 50,
                    Zone1ColorHex = "#224466", Zone2ColorHex = "#224466",
                    Zone3ColorHex = "#224466", Zone4ColorHex = "#224466"
                };
                config.Lighting.Cover = new() { SyncWithKeyboard = sync, ColorHex = "#112233", Brightness = 25 };
                config.Lighting.Devices[hotkey] = new() { Mode = 2, SyncWithKeyboard = sync, ColorHex = "#112233", Brightness = 25 };
                config.Lighting.Devices[logo] = new() { Mode = 2, ColorHex = "#556677", Brightness = 25 };
            });
            var json = System.Text.Json.JsonSerializer.Serialize(store.GetCurrent());
            var decoded = System.Text.Json.JsonSerializer.Deserialize<PreySenseConfig>(json)!;
            Assert.AreEqual(sync, decoded.Lighting.Devices[hotkey].SyncWithKeyboard);
            Assert.AreEqual(sync, decoded.Lighting.Cover.SyncWithKeyboard);
            Assert.IsTrue(store.Save(decoded).Succeeded);

            Task startup = Task.CompletedTask;
            WpfTestApplication.Invoke(() =>
            {
                vm = new MainViewModel(hardware);
                startup = vm.ApplyStartupLightingAsync();
            });
            await startup.WaitAsync(TimeSpan.FromSeconds(5));

            Assert.AreEqual(1, hardware.WriteIds.Count(id => id == hotkey));
            Assert.AreEqual(1, hardware.WriteIds.Count(id => id == "named-keyboard"));
            Assert.AreEqual(sync ? "#224466" : "#112233", hardware.DeviceWrites[hotkey].ColorHex);
            Assert.AreEqual(sync ? 50 : 25, hardware.DeviceWrites[hotkey].Brightness);
            if (sync)
            {
                Assert.AreEqual(ColorTranslator.FromHtml("#224466"), hardware.CoverColor);
                Assert.IsFalse(hardware.DeviceWrites.ContainsKey(logo), "An old logo profile targets the same synced light.");

                // Firmware may reset the logo during a mode transition or wake.
                ((IHardwareService)hardware).SetCoverLogoLighting(1, Color.Black, 0, 1);
                Task modeRestore = Task.CompletedTask;
                WpfTestApplication.Invoke(() => modeRestore = vm!.ApplySharedModePaletteAsync(restoreSyncedCover: true));
                await modeRestore.WaitAsync(TimeSpan.FromSeconds(5));
                Assert.AreEqual(ColorTranslator.FromHtml("#224466"), hardware.CoverColor);

                ((IHardwareService)hardware).SetCoverLogoLighting(1, Color.Black, 0, 1);
                Task wakeRestore = Task.CompletedTask;
                hardware.WriteIds.Clear();
                WpfTestApplication.Invoke(() => wakeRestore = vm!.ApplySavedLightingAsync());
                await wakeRestore.WaitAsync(TimeSpan.FromSeconds(5));
                Assert.AreEqual(1, hardware.WriteIds.Count(id => id == hotkey));
                Assert.AreEqual(1, hardware.WriteIds.Count(id => id == "named-keyboard"));
                Assert.AreEqual(ColorTranslator.FromHtml("#224466"), hardware.CoverColor);
                Assert.AreEqual("#224466", hardware.DeviceWrites[hotkey].ColorHex);
            }
            else
            {
                Assert.AreEqual("#556677", hardware.DeviceWrites[logo].ColorHex);
            }
            var restored = store.GetCurrent().Lighting;
            Assert.AreEqual(sync, restored.Cover.SyncWithKeyboard);
            Assert.AreEqual(sync, restored.Devices[hotkey].SyncWithKeyboard);
            Assert.AreEqual("#112233", restored.Devices[hotkey].ColorHex, "Startup must preserve the saved profile.");
        }
        finally
        {
            if (vm != null) WpfTestApplication.Invoke(vm.Dispose);
            store.Save(original);
        }
    }

    [TestMethod]
    [DataRow("Keyboard")]
    [DataRow("Hotkey")]
    [DataRow("Logo")]
    [DataRow("Light bar")]
    public void NewDeviceEditorDefaultsToModeWithoutCreatingSavedProfile(string kind)
    {
        var hardware = new FakeLightingHardware();
        var vm = Create(hardware);
        string id = "default-mode-" + Guid.NewGuid().ToString("N");
        vm.SelectedLightingDevice = new(id, "Test", kind, [new(0, "LED")], [new(-1, "Static")], "");
        Assert.AreEqual(ModeKeyLighting.FollowOperatingMode, vm.SelectedLightingDeviceMode!.Value);
        Assert.IsTrue(vm.IsModeKeyFollowMode);
        Assert.IsFalse(hardware.Entered.IsSet);
        Assert.IsFalse(ConfigurationService.Instance.GetCurrent().Lighting.Devices.ContainsKey(id));
        vm.StopExtendedLightingAsync().GetAwaiter().GetResult();
    }

    [TestMethod]
    public void GroupColorEditsApplyAutomaticallyAndKeepUnselectedKeysUnchanged()
    {
        string id = "fake-group-" + Guid.NewGuid().ToString("N");
        var hardware = new FakeLightingHardware();
        var vm = Create(hardware);
        try
        {
            typeof(MainViewModel).GetField("_autoDeviceLightingEnabled", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, true);
            vm.SelectedLightingDevice = new(id, "Test keyboard", "Keyboard", [new(20, "A"), new(43, "B"), new(31, "C")], [new(-1, "Direct")], "Test only");
            Assert.IsFalse(hardware.Entered.IsSet, "Loading defaults must never write lighting.");
            vm.SelectedLightingDeviceMode = vm.LightingDeviceModes.Single(m => m.Value == -1);
            vm.DeviceLightingIndividualColors = true;
            vm.SelectedLightingKeys.Add(vm.LightingLedEditors[0]);
            vm.SelectedLightingKeys.Add(vm.LightingLedEditors[2]);
            vm.SelectedLightingKey = vm.LightingLedEditors[0];
            string untouched = vm.LightingLedEditors[1].ColorHex;
            vm.LightingLedEditors[2].ColorHex = "#FF0000";
            vm.SetSelectedLightingKeysColor(vm.SelectedLightingKey.ColorHex);
            Assert.AreEqual(vm.SelectedLightingKey.ColorHex, vm.LightingLedEditors[2].ColorHex, "Picking the primary key's existing color still recolors the other selected keys.");
            vm.SelectedLightingKey.ColorHex = "#123456";
            vm.SelectedLightingKey.ColorHex = "#654321";
            Assert.AreEqual("#654321", vm.LightingLedEditors[2].ColorHex);
            Assert.AreEqual(untouched, vm.LightingLedEditors[1].ColorHex);
            hardware.Release.Set();
            vm.FlushExtendedLightingEditsAsync().WaitAsync(TimeSpan.FromSeconds(3)).GetAwaiter().GetResult();
            Assert.AreEqual("#654321", hardware.Applied!.LedColors[20]);
            Assert.AreEqual("#654321", hardware.Applied.LedColors[31]);
            Assert.AreEqual(untouched, hardware.Applied.LedColors[43]);
        }
        finally
        {
            hardware.Release.Set();
            vm.StopExtendedLightingAsync().GetAwaiter().GetResult();
            ConfigurationService.Instance.Update(config => config.Lighting.Devices.Remove(id));
        }
    }

    [TestMethod]
    public void ApplyingCapturesImmutableEditorStateAndSavesOnlyAfterHardwareSucceeds()
    {
        string id = "fake-lighting-" + Guid.NewGuid().ToString("N");
        var hardware = new FakeLightingHardware();
        var vm = Create(hardware);
        try
        {
            vm.SelectedLightingDevice = new(id, "Fake keyboard", "Keyboard", [new(4, "Key 4")], [new(-1, "Direct"), new(7, "Wave")], "Test only");
            vm.SelectedLightingDeviceMode = vm.LightingDeviceModes.Single(m => m.Value == -1);
            vm.DeviceLightingColorHex = "#123456";
            vm.DeviceLightingIndividualColors = true;
            vm.LightingLedEditors[0].ColorHex = "#654321";
            Task apply = vm.ApplySelectedLightingDeviceAsync();
            Assert.IsTrue(hardware.Entered.Wait(TimeSpan.FromSeconds(3)));
            Assert.IsFalse(ConfigurationService.Instance.GetCurrent().Lighting.Devices.ContainsKey(id));
            vm.DeviceLightingColorHex = "#FFFFFF";
            vm.LightingLedEditors[0].ColorHex = "#000000";
            hardware.Release.Set();
            Assert.IsTrue(apply.Wait(TimeSpan.FromSeconds(3)));
            Assert.AreEqual("#123456", hardware.Applied!.ColorHex);
            Assert.AreEqual("#654321", hardware.Applied.LedColors[4]);
            Assert.AreEqual("#123456", ConfigurationService.Instance.GetCurrent().Lighting.Devices[id].ColorHex);
            vm.SelectedLightingDeviceMode = vm.LightingDeviceModes[1];
            Assert.IsFalse(vm.IsDirectLightingDeviceMode);
            Assert.IsFalse(vm.ShowIndividualLightingEditors);
        }
        finally
        {
            hardware.Release.Set();
            vm.StopExtendedLightingAsync().GetAwaiter().GetResult();
            ConfigurationService.Instance.Update(config => config.Lighting.Devices.Remove(id));
        }
    }

    [TestMethod]
    public void RejectedHardwareUpdateDoesNotCreateSavedDeviceProfile()
    {
        string id = "fake-lighting-" + Guid.NewGuid().ToString("N");
        var hardware = new FakeLightingHardware { Fail = true };
        hardware.Release.Set();
        var vm = Create(hardware);
        try
        {
            vm.SelectedLightingDevice = new(id, "Fake bar", "Lightbar", [], [new(-1, "Direct")], "Test only");
            Assert.IsTrue(vm.ApplySelectedLightingDeviceAsync().Wait(TimeSpan.FromSeconds(3)));
            Assert.IsFalse(ConfigurationService.Instance.GetCurrent().Lighting.Devices.ContainsKey(id));
        }
        finally { vm.StopExtendedLightingAsync().GetAwaiter().GetResult(); }
    }

    [TestMethod]
    public void DirectModeKeyEdit_RearmsFourZoneTimeoutAndSavesWhenWmiIsUnavailable()
    {
        string id = $"acer-hid-{Guid.NewGuid():N}-65";
        var modeKey = new LightingDeviceInfo(id, "Mode Key", "Hotkey", [new(0, "LED")], [new(2, "Static")], "");
        var keyboard = new LightingDeviceInfo("acer-hid-test-21", "Keyboard", "Keyboard",
            [new(0, "Zone 1"), new(1, "Zone 2"), new(2, "Zone 3"), new(3, "Zone 4")], [new(2, "Static")], "");
        var hardware = new FakeLightingHardware { Devices = [keyboard, modeKey], FailTimeoutWrite = true };
        hardware.Release.Set();
        var vm = Create(hardware);
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            store.Update(config => config.Lighting.Keyboard.BacklightTimeoutSeconds = 20);
            vm.SelectedLightingDevice = modeKey;
            vm.SelectedLightingDeviceMode = vm.LightingDeviceModes.Single(mode => mode.Value == 2);
            vm.DeviceLightingColorHex = "#123456";
            vm.ApplySelectedLightingDeviceAsync().WaitAsync(TimeSpan.FromSeconds(3)).GetAwaiter().GetResult();
            Assert.AreEqual(20, hardware.TimeoutAfterDeviceWrite);
            Assert.AreEqual("#123456", store.GetCurrent().Lighting.Devices[id].ColorHex);
        }
        finally
        {
            vm.StopExtendedLightingAsync().GetAwaiter().GetResult();
            store.Save(original);
        }
    }

    [TestMethod]
    public void LightBarStatic_SelectsFirstLedWithoutWritingAndEditsOnlyTheSelectedLed()
    {
        var hardware = new FakeLightingHardware();
        var vm = Create(hardware);
        try
        {
            vm.SelectedLightingDevice = new("sample-bar-" + Guid.NewGuid().ToString("N"), "Dynamic bar", "Light bar",
                Enumerable.Range(0, 13).Select(i => new LightingLedInfo(i, $"LED {i + 1}")).ToArray(),
                [new(-1, "Custom colors"), new(0, "Static")], "Sample");
            Assert.AreEqual("Mode", vm.SelectedLightingDeviceMode!.Name);
            vm.SelectedLightingDeviceMode = vm.LightingDeviceModes.Single(m => m.Value == -1);
            Assert.AreEqual("Static", vm.SelectedLightingDeviceMode!.Name);
            Assert.AreEqual(-1, vm.SelectedLightingDeviceMode.Value);
            Assert.HasCount(2, vm.LightingDeviceModes);
            Assert.IsTrue(vm.LightingDeviceModes.Any(m => ModeKeyLighting.IsFollowMode(m.Value)));
            Assert.AreSame(vm.LightingLedEditors[0], vm.SelectedLightingKey);
            Assert.IsFalse(hardware.Entered.IsSet);
            string original = vm.LightingLedEditors[0].ColorHex;
            vm.SelectedLightingKey = vm.LightingLedEditors[7];
            vm.SetSelectedLightingKeysColor("#FFFFFF");
            Assert.AreEqual("#FFFFFF", vm.LightingLedEditors[7].ColorHex);
            Assert.AreEqual(original, vm.LightingLedEditors[0].ColorHex);
            Assert.AreEqual("#111111", vm.LightingLedEditors[7].ForegroundHex);
        }
        finally { vm.StopExtendedLightingAsync().GetAwaiter().GetResult(); }
    }

    [TestMethod]
    [DataRow(4)] [DataRow(5)]
    public void ModeKeyIndependentEffects_ExposeAndSaveAnimationSpeed(int mode)
    {
        string id = "sample-mode-key-" + Guid.NewGuid().ToString("N");
        var hardware = new FakeLightingHardware();
        hardware.Release.Set();
        var vm = Create(hardware);
        try
        {
            vm.SelectedLightingDevice = new(id, "Mode Key", "Hotkey", [new(0, "LED 1")],
                [new(2, "Static"), new(4, "Breathing", AcerHidLightingProtocol.SupportsAnimationSpeed(0x65, 1, 5, 4), SpeedMaximum: 5),
                    new(5, "Neon", AcerHidLightingProtocol.SupportsAnimationSpeed(0x65, 1, 5, 5), SpeedMaximum: 5)], "Sample");
            vm.SelectedLightingDeviceMode = vm.LightingDeviceModes.Single(item => item.Value == mode);
            Assert.IsFalse(vm.IsModeKeySyncWithKeyboard);
            Assert.IsTrue(vm.HasDeviceLightingSpeed);
            vm.DeviceLightingSpeedLevel = 10; // Out-of-range requests must stop at the advertised maximum.
            Assert.AreEqual(1, vm.DeviceLightingSpeedMinimum);
            Assert.AreEqual(5, vm.DeviceLightingSpeedMaximum);
            Assert.AreEqual(5, vm.DeviceLightingSpeedLevel);
            Assert.IsTrue(vm.ApplySelectedLightingDeviceAsync().Wait(TimeSpan.FromSeconds(3)));
            Assert.AreEqual(mode, hardware.Applied!.Mode);
            Assert.AreEqual(100, hardware.Applied.Speed);
            Assert.AreEqual(5, hardware.Applied.AnimationSpeedLevel);
            Assert.AreEqual(5, ConfigurationService.Instance.GetCurrent().Lighting.Devices[id].AnimationSpeedLevel);
            Assert.IsFalse(hardware.Applied.SyncWithKeyboard);
        }
        finally
        {
            vm.StopExtendedLightingAsync().GetAwaiter().GetResult();
            ConfigurationService.Instance.Update(config => config.Lighting.Devices.Remove(id));
        }
    }

    [TestMethod]
    [DataRow("Keyboard", 4, true, false)]
    [DataRow("Keyboard", 4, false, true)]
    [DataRow("Keyboard", 8, true, true)]
    [DataRow("Lightbar", 4, true, true)]
    [DataRow("Logo", 1, true, false)]
    public async Task Restore_UsesOneAuthoritativeProfilePerLightingDevice(string kind, int leds, bool legacyAvailable, bool expectedWrite)
    {
        string id = "restore-" + Guid.NewGuid().ToString("N");
        var device = new LightingDeviceInfo(id, "Test", kind,
            Enumerable.Range(0, leds).Select(i => new LightingLedInfo(i, $"LED {i + 1}")).ToArray(), [new(-1, "Static")], "Test");
        var hardware = new FakeLightingHardware { IsRgbAvailable = legacyAvailable, Devices = [device] };
        hardware.Release.Set();
        var vm = Create(hardware);
        var store = ConfigurationService.Instance;
        try
        {
            store.Update(config => config.Lighting.Devices[id] = new() { Mode = -1, ColorHex = "#123456" });
            var ready = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var restore = vm.RestoreExtendedLightingAfterAsync(ready.Task);
            Assert.IsFalse(hardware.Entered.IsSet, "Device restoration must wait for the primary keyboard operation.");
            ready.SetResult();
            await restore.WaitAsync(TimeSpan.FromSeconds(3));
            Assert.AreEqual(expectedWrite, hardware.Entered.IsSet);
            if (expectedWrite) Assert.AreEqual("#123456", hardware.Applied!.ColorHex);
            Assert.AreEqual("#123456", store.GetCurrent().Lighting.Devices[id].ColorHex, "Loading must not replace a stored profile.");
            hardware.Entered.Reset();
            store.Update(config => config.Lighting.Devices[id].Mode = ModeKeyLighting.FollowOperatingMode);
            vm.ReapplyExtendedModeLighting();
            Assert.AreEqual(expectedWrite, hardware.Entered.IsSet, "Mode-change restoration must use the same authoritative profile as startup.");
        }
        finally { store.Update(config => config.Lighting.Devices.Remove(id)); }
    }

    [TestMethod]
    public void PerKeyApplyUsesTheModeSavedByTheEditorDuringDiscovery()
    {
        string id = Guid.NewGuid().ToString("N");
        var store = ConfigurationService.Instance;
        var keys = Enumerable.Range('A', 26).Select((c, i) => new LightingLedInfo(i, ((char)c).ToString())).ToArray();
        var hardware = new FakeLightingHardware
        {
            Devices = [new(id, "Keyboard", "Keyboard", keys, [new(3, "Snake"), new(4, "Wave")], "Test")],
            OnDiscover = () => store.Update(config => config.Lighting.Devices[id].Mode = 4)
        };
        hardware.Release.Set();
        var vm = Create(hardware);
        try
        {
            store.Update(config => config.Lighting.Devices[id] = new() { Mode = 3 });
            vm.ApplyLightingRequest(new(new() { Enabled = true, EffectTag = "HW:4" }, new(), MainViewModel.LightingWork.Keyboard));
            Assert.AreEqual(4, hardware.Applied!.Mode);
        }
        finally { store.Update(config => config.Lighting.Devices.Remove(id)); }
    }

    [TestMethod]
    public void EditDuringRestoreDiscoveryWinsOnHardwareAndDisk()
    {
        string id = Guid.NewGuid().ToString("N");
        var device = new LightingDeviceInfo(id, "Bar", "Lightbar", [new(0, "LED")], [new(0, "Static")], "Test");
        using var discovering = new ManualResetEventSlim();
        using var finishDiscovery = new ManualResetEventSlim();
        var hardware = new FakeLightingHardware
        {
            Devices = [device],
            OnDiscover = () =>
            {
                discovering.Set();
                if (!finishDiscovery.Wait(TimeSpan.FromSeconds(5))) throw new TimeoutException();
            }
        };
        hardware.Release.Set();
        var vm = Create(hardware);
        var store = ConfigurationService.Instance;
        Task restore = Task.CompletedTask;
        try
        {
            store.Update(config => config.Lighting.Devices[id] = new() { Mode = 0, ColorHex = "#112233" });
            vm.SelectedLightingDevice = device;
            restore = vm.RestoreExtendedLightingAfterAsync(Task.CompletedTask);
            Assert.IsTrue(discovering.Wait(TimeSpan.FromSeconds(3)));
            vm.DeviceLightingColorHex = "#ABCDEF";
            Assert.IsTrue(vm.ApplySelectedLightingDeviceAsync().Wait(TimeSpan.FromSeconds(3)));
            finishDiscovery.Set();
            Assert.IsTrue(restore.Wait(TimeSpan.FromSeconds(3)));
            Assert.AreEqual("#ABCDEF", hardware.Applied!.ColorHex);
            Assert.AreEqual("#ABCDEF", store.GetCurrent().Lighting.Devices[id].ColorHex);
        }
        finally
        {
            finishDiscovery.Set();
            restore.GetAwaiter().GetResult();
            vm.StopExtendedLightingAsync().GetAwaiter().GetResult();
            store.Update(config => config.Lighting.Devices.Remove(id));
        }
    }

    [TestMethod]
    public void KeyboardWithModeFeature_DefaultsToModeLighting()
    {
        string id = "mode-keyboard-" + Guid.NewGuid().ToString("N");
        var hardware = new FakeLightingHardware();
        var vm = Create(hardware);
        try
        {
            var device = new LightingDeviceInfo(id, "Per-Key RGB", "Keyboard",
                [new(0, "A"), new(1, "B")],
                [new(ModeKeyLighting.FollowOperatingMode, "Mode"), new(-1, "Static"), new(1, "Breathing")], "Sample");
            vm.SelectedLightingDevice = device;
            Assert.IsNotNull(vm.SelectedLightingDeviceMode);
            Assert.AreEqual("Mode", vm.SelectedLightingDeviceMode.Name);
            Assert.AreEqual(ModeKeyLighting.FollowOperatingMode, vm.SelectedLightingDeviceMode.Value);
            Assert.IsTrue(vm.IsModeKeyFollowMode);
        }
        finally
        {
            vm.StopExtendedLightingAsync().GetAwaiter().GetResult();
            ConfigurationService.Instance.Update(config => config.Lighting.Devices.Remove(id));
        }
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public async Task RestoreFailure_DoesNotEscapeTheBackgroundTaskOrChangeSavedSettings(bool keyboardStartupFails)
    {
        string id = "restore-failure-" + Guid.NewGuid().ToString("N");
        var hardware = new FakeLightingHardware { DiscoveryFails = !keyboardStartupFails };
        var vm = Create(hardware);
        var store = ConfigurationService.Instance;
        try
        {
            store.Update(config => config.Lighting.Devices[id] = new() { Mode = -1, ColorHex = "#123456" });
            Task keyboard = keyboardStartupFails ? Task.FromException(new IOException("Simulated keyboard startup failure")) : Task.CompletedTask;
            var restore = vm.RestoreExtendedLightingAfterAsync(keyboard);
            await restore.WaitAsync(TimeSpan.FromSeconds(3));
            Assert.IsFalse(hardware.Entered.IsSet);
            Assert.AreEqual("#123456", store.GetCurrent().Lighting.Devices[id].ColorHex);
        }
        finally { store.Update(config => config.Lighting.Devices.Remove(id)); }
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void PreviousDeviceCompletion_DoesNotReplaceTheCurrentDevicesStatus(bool fail)
    {
        string id = "status-" + Guid.NewGuid().ToString("N");
        var hardware = new FakeLightingHardware { Fail = fail };
        var vm = Create(hardware);
        try
        {
            vm.SelectedLightingDevice = new(id, "First bar", "Lightbar", [new(0, "LED 1")], [new(-1, "Static")], "First device details");
            Task apply = vm.ApplySelectedLightingDeviceAsync();
            Assert.IsTrue(hardware.Entered.Wait(TimeSpan.FromSeconds(3)));
            vm.SelectedLightingDevice = new(id + "-second", "Second bar", "Lightbar", [new(0, "LED 1")], [new(-1, "Static")], "Second device details");
            hardware.Release.Set();
            Assert.IsTrue(apply.Wait(TimeSpan.FromSeconds(3)));
            var frame = new DispatcherFrame();
            Dispatcher.CurrentDispatcher.BeginInvoke(DispatcherPriority.ApplicationIdle, new Action(() => frame.Continue = false));
            Dispatcher.PushFrame(frame);
            Assert.AreEqual("Second device details", vm.LightingDeviceStatus);
        }
        finally
        {
            hardware.Release.Set();
            vm.StopExtendedLightingAsync().GetAwaiter().GetResult();
            ConfigurationService.Instance.Update(config => config.Lighting.Devices.Remove(id));
        }
    }

    [TestMethod]
    public void EffectDirectionLoadsAppliesAndIsOmittedForUnsupportedEffects()
    {
        string id = "direction-keyboard-" + Guid.NewGuid().ToString("N");
        var hardware = new FakeLightingHardware();
        hardware.Release.Set();
        var vm = Create(hardware);
        try
        {
            vm.SelectedLightingDevice = new(id, "Keyboard", "Keyboard", [new(0, "Zone 1")],
                [new(7, "Wave", DirectionFlags: 6), new(4, "Breathing")], "Sample");
            vm.SelectedLightingDeviceMode = vm.LightingDeviceModes.Single(m => m.Value == 7);
            Assert.IsTrue(vm.HasDeviceLightingDirection);
            Assert.HasCount(4, vm.DeviceLightingDirections);
            vm.DeviceLightingDirection = 3;
            vm.ApplySelectedLightingDeviceAsync().GetAwaiter().GetResult();
            Assert.AreEqual(3, hardware.Applied!.Direction);
            Assert.AreEqual(3, ConfigurationService.Instance.GetCurrent().Lighting.Devices[id].Direction);
            vm.SelectedLightingDeviceMode = vm.LightingDeviceModes[1];
            Assert.IsFalse(vm.HasDeviceLightingDirection);
            Assert.IsEmpty(vm.DeviceLightingDirections);
            vm.ApplySelectedLightingDeviceAsync().GetAwaiter().GetResult();
            Assert.IsNull(hardware.Applied.Direction);
        }
        finally
        {
            vm.StopExtendedLightingAsync().GetAwaiter().GetResult();
            ConfigurationService.Instance.Update(config => config.Lighting.Devices.Remove(id));
        }
    }

    [TestMethod]
    public void DynamicBarSyncColorsAllLedsPersistsAndCanReturnToIndependentEditing()
    {
        string id = "sync-bar-" + Guid.NewGuid().ToString("N");
        var hardware = new FakeLightingHardware();
        hardware.Release.Set();
        var vm = Create(hardware);
        var device = new LightingDeviceInfo(id, "Rear lightbar", "Light bar",
            [new(0, "LED 1"), new(1, "LED 2"), new(2, "LED 3")], [new(-1, "Static")], "Test");
        try
        {
            vm.SelectedLightingDevice = device;
            vm.SelectedLightingDeviceMode = vm.LightingDeviceModes.Single(m => m.Value == -1);
            Assert.IsTrue(vm.ShowSyncAllBarLeds);
            Assert.IsFalse(vm.SyncAllBarLeds);
            vm.SelectedLightingKey = vm.LightingLedEditors[1];
            vm.SelectedLightingKey.ColorHex = "#112233";
            vm.SyncAllBarLeds = true;
            Assert.IsTrue(vm.LightingLedEditors.All(led => led.ColorHex == "#112233"));
            vm.SelectedLightingKey.ColorHex = "#445566";
            Assert.IsTrue(vm.LightingLedEditors.All(led => led.ColorHex == "#445566"));
            vm.ApplySelectedLightingDeviceAsync().GetAwaiter().GetResult();
            Assert.IsTrue(hardware.Applied!.SyncLeds);
            Assert.IsTrue(hardware.Applied.LedColors.Values.All(color => color == "#445566"));
            vm.SelectedLightingDevice = device with { Details = "Reload" };
            Assert.IsTrue(vm.SyncAllBarLeds);
            vm.SyncAllBarLeds = false;
            vm.SelectedLightingKey!.ColorHex = "#778899";
            Assert.AreEqual("#445566", vm.LightingLedEditors[2].ColorHex);
            Assert.AreEqual("#778899", vm.SelectedLightingKey.ColorHex);
        }
        finally
        {
            vm.StopExtendedLightingAsync().GetAwaiter().GetResult();
            ConfigurationService.Instance.Update(config => config.Lighting.Devices.Remove(id));
        }
    }

    private static MainViewModel Create(FakeLightingHardware hardware)
    {
        // Bypass application startup, watchers and native hardware initialization entirely.
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        void Set(string field, object value) => typeof(MainViewModel).GetField(field, BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, value);
        Set("_hw", hardware);
        Set("_dispatcher", Dispatcher.CurrentDispatcher);
        Set("<LightingDevices>k__BackingField", new ObservableCollection<LightingDeviceInfo>());
        Set("<LightingDeviceModes>k__BackingField", new ObservableCollection<LightingModeInfo>());
        Set("<LightingLedEditors>k__BackingField", new ObservableCollection<LightingLedEditor>());
        Set("<SelectedLightingKeys>k__BackingField", new ObservableCollection<LightingLedEditor>());
        return vm;
    }

    private sealed class FakeLightingHardware : MockHardwareService, IHardwareService, IExtendedLightingHardware
    {
        public ManualResetEventSlim Entered { get; } = new();
        public ManualResetEventSlim Release { get; } = new();
        public bool Fail { get; init; }
        public bool DiscoveryFails { get; init; }
        public bool FailTimeoutWrite { get; init; }
        public int? TimeoutAfterDeviceWrite { get; private set; }
        public DeviceLightingConfig? Applied { get; private set; }
        public Dictionary<string, DeviceLightingConfig> DeviceWrites { get; } = new();
        public List<string> WriteIds { get; } = [];
        public Color CoverColor { get; private set; }
        public IReadOnlyList<LightingDeviceInfo> Devices { get; init; } = [];
        public Action? OnDiscover { get; init; }
        public IReadOnlyList<LightingDeviceInfo> DiscoverLightingDevices(bool refresh = false)
        {
            OnDiscover?.Invoke();
            return DiscoveryFails ? throw new IOException("Simulated lighting discovery failure") : Devices;
        }
        public void ApplyLightingDevice(string deviceId, DeviceLightingConfig settings)
        {
            Entered.Set();
            if (!Release.Wait(TimeSpan.FromSeconds(3))) throw new TimeoutException();
            if (Fail) throw new IOException("Simulated failure");
            Applied = settings;
            WriteIds.Add(deviceId);
            DeviceWrites[deviceId] = settings;
        }
        void IHardwareService.SetCoverLogoLighting(int mode, Color color, byte brightness, byte speed, bool enabled) =>
            CoverColor = color;
        void IHardwareService.SetKbdBacklightTimeoutSeconds(int seconds)
        {
            if (Applied != null) TimeoutAfterDeviceWrite = seconds;
            if (FailTimeoutWrite) throw new InvalidOperationException("Timeout unavailable.");
            SetKbdBacklightTimeoutSeconds(seconds);
        }
    }
}
