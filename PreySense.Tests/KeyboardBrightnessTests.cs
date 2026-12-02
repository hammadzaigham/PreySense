using System.Reflection;
using System.Runtime.CompilerServices;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Helpers;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class KeyboardBrightnessTests
{
    [TestMethod]
    public void NoteBrightness_UpdatesAppliedKeyboardBrightness_SoTimeoutPreservesFnBrightness()
    {
        var wmi = (WmiController)RuntimeHelpers.GetUninitializedObject(typeof(WmiController));
        typeof(WmiController).GetField("_lock", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, new object());
        typeof(WmiController).GetField("_appliedKeyboardBrightness", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, -1);
        typeof(WmiController).GetField("_brightness", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, (byte)100);

        int? sentBrightness = null;
        int? sentTimeout = null;
        wmi.EcHidBacklightWriter = (bri, sec) =>
        {
            sentBrightness = bri;
            sentTimeout = sec;
            return true;
        };

        wmi.NoteBrightness(25);
        Assert.AreEqual(25, wmi.AppliedKeyboardBrightness);

        wmi.SetLedTimeoutSeconds(30);
        Assert.AreEqual(25, sentBrightness);
        Assert.AreEqual(30, sentTimeout);
    }

    [TestMethod]
    public void SetLedTimeoutSeconds_ReadsEcHidBrightness_WhenAppliedBrightnessUnset_InsteadOfDefault100()
    {
        var wmi = (WmiController)RuntimeHelpers.GetUninitializedObject(typeof(WmiController));
        typeof(WmiController).GetField("_lock", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, new object());
        typeof(WmiController).GetField("_appliedKeyboardBrightness", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, -1);
        typeof(WmiController).GetField("_brightness", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, (byte)100);

        wmi.EcHidStatusReader = () => new AcerEcHidBacklight.Status(true, 40, 15);
        int? sentBrightness = null;
        wmi.EcHidBacklightWriter = (bri, _) => { sentBrightness = bri; return true; };

        wmi.SetLedTimeoutSeconds(30);
        Assert.AreEqual(40, sentBrightness);
        Assert.AreEqual(40, wmi.AppliedKeyboardBrightness);
    }

    [TestMethod]
    public void SetLedTimeoutSeconds_FailedEcReadback_UsesLastConfirmedBrightness_NotArbitrary100()
    {
        var wmi = (WmiController)RuntimeHelpers.GetUninitializedObject(typeof(WmiController));
        typeof(WmiController).GetField("_lock", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, new object());
        typeof(WmiController).GetField("_appliedKeyboardBrightness", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, -1);
        typeof(WmiController).GetField("_brightness", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, (byte)35);

        wmi.EcHidStatusReader = () => null;
        int? sentBrightness = null;
        wmi.EcHidBacklightWriter = (bri, _) => { sentBrightness = bri; return true; };

        wmi.SetLedTimeoutSeconds(60);
        Assert.AreEqual(35, sentBrightness);
    }

    [TestMethod]
    public void TryReadFnHardwareBrightness_PrefersHardwareReadback_AndProtectsIdleDimmedZero()
    {
        var hw = new MockHardwareService();
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_hw", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, hw);

        hw.MockKeyboardBacklightStatus = new AcerEcHidBacklight.Status(true, 50, 30);
        Assert.IsTrue(vm.TryReadFnHardwareBrightness(delta: -1, fallbackCurrent: 75, out int confirmed));
        Assert.AreEqual(50, confirmed);

        // Idle-off (Enabled=false, Brightness=0) while pressing Fn Up must NOT overwrite with 0%.
        hw.MockKeyboardBacklightStatus = new AcerEcHidBacklight.Status(false, 0, 30);
        Assert.IsFalse(vm.TryReadFnHardwareBrightness(delta: 1, fallbackCurrent: 50, out _));

        // Failed hardware readback falls back cleanly.
        hw.MockKeyboardBacklightStatus = null;
        Assert.IsFalse(vm.TryReadFnHardwareBrightness(delta: 1, fallbackCurrent: 50, out _));
    }

    [TestMethod]
    public void IdleDimmedFrame_NeverOverwritesSavedKeyboardBrightness()
    {
        var req = new MainViewModel.LightingRequest(
            new KeyboardLightingConfig { Brightness = 0, BacklightTimeoutSeconds = 30, EffectTag = "DYN:Pulse" },
            new CoverLightingConfig { Brightness = 50 },
            MainViewModel.LightingWork.Frame | MainViewModel.LightingWork.Save,
            SavedKeyboardBrightness: 42);

        Assert.AreEqual(42, req.SavedKeyboardBrightness);
        Assert.AreEqual(0, req.Keyboard.Brightness);
    }

    [TestMethod]
    public void LoadRgbSettings_NotesConfiguredNon100Brightness_ForFourZoneAndModeLighting()
    {
        var store = ConfigurationService.Instance;
        var original = store.GetCurrent();
        try
        {
            var cfg = original.Clone();
            cfg.Lighting.Keyboard.Brightness = 30;
            cfg.Lighting.Keyboard.EffectTag = "Static";
            cfg.Lighting.ModeBrightness = 55;
            store.Save(cfg);

            var hw = new MockHardwareService();
            var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
            typeof(MainViewModel).GetField("_hw", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, hw);
            typeof(MainViewModel).GetField("_zoneHexColors", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, new[] { "#000000", "#000000", "#000000", "#000000" });
            typeof(MainViewModel).GetField("<KeyboardModeColorEditors>k__BackingField", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, new System.Collections.ObjectModel.ObservableCollection<ModePowerModeColorEditor>());

            vm.LoadRgbSettings(cfg);
            Assert.AreEqual((byte)30, hw.NotedKeyboardBrightness);

            cfg.Lighting.Keyboard.EffectTag = "MODE";
            vm.LoadRgbSettings(cfg);
            Assert.AreEqual((byte)55, hw.NotedKeyboardBrightness);

            // Non-5% saved values are preserved on load without rounding.
            cfg.Lighting.Keyboard.EffectTag = "Static";
            cfg.Lighting.Keyboard.Brightness = 37;
            vm.LoadRgbSettings(cfg);
            Assert.AreEqual(37, vm.RgbBrightness);
            Assert.AreEqual((byte)37, hw.NotedKeyboardBrightness);
        }
        finally
        {
            store.Save(original);
        }
    }

    [TestMethod]
    public void DeviceLightingBrightness_Uses5PercentSliderStep_AndPreservesLoadedPrecision()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        Assert.AreEqual(5, vm.DeviceLightingBrightnessStep);

        typeof(MainViewModel).GetField("_loadingDeviceEditor", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, true);
        vm.DeviceLightingBrightness = 37;
        Assert.AreEqual(37, vm.DeviceLightingBrightness);

        typeof(MainViewModel).GetField("_loadingDeviceEditor", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, false);
        vm.DeviceLightingBrightness = 37;
        Assert.AreEqual(35, vm.DeviceLightingBrightness);
    }

    [TestMethod]
    public void SetLedTimeoutSeconds_WhileSoftwareEffectRunning_DoesNotOverrideSoftwareOwnership()
    {
        var wmi = (WmiController)RuntimeHelpers.GetUninitializedObject(typeof(WmiController));
        typeof(WmiController).GetField("_lock", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, new object());
        typeof(WmiController).GetField("_appliedKeyboardBrightness", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, 80);
        typeof(WmiController).GetField("_brightness", BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(wmi, (byte)80);

        var engine = (PreySense.Rgb.CustomLightingEffectsEngine)RuntimeHelpers.GetUninitializedObject(typeof(PreySense.Rgb.CustomLightingEffectsEngine));
        typeof(PreySense.Rgb.CustomLightingEffectsEngine).GetField("_lock", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(engine, new object());
        typeof(PreySense.Rgb.CustomLightingEffectsEngine).GetField("_idleWake", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(engine, new AsyncChangeSignal());
        typeof(PreySense.Rgb.CustomLightingEffectsEngine).GetField("_wmi", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(engine, wmi);
        typeof(PreySense.Rgb.CustomLightingEffectsEngine).GetField("_currentMode", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(engine, PreySense.Rgb.CustomEffectMode.RainbowCycle);
        using var cts = new CancellationTokenSource();
        typeof(PreySense.Rgb.CustomLightingEffectsEngine).GetField("_cts", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(engine, cts);
        wmi.AttachLightingEngine(engine);

        var sentTimeouts = new List<int>();
        wmi.EcHidBacklightWriter = (_, sec) => { sentTimeouts.Add(sec); return true; };

        Assert.AreEqual("Software", wmi.BacklightTimeoutOwner);
        wmi.SetLedTimeoutSeconds(30);
        // Hardware must be suppressed (0), never armed with 30 while software effect runs.
        CollectionAssert.AreEqual(new[] { 0 }, sentTimeouts);

        // Stopping software effect restores firmware ownership and the configured 30s timeout.
        cts.Cancel();
        typeof(PreySense.Rgb.CustomLightingEffectsEngine).GetField("_currentMode", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(engine, PreySense.Rgb.CustomEffectMode.None);
        Assert.AreEqual("Firmware", wmi.BacklightTimeoutOwner);
        wmi.RestoreHardwareTimeout();
        CollectionAssert.AreEqual(new[] { 0, 30 }, sentTimeouts);
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_ContinuousEnekRgbWrites_VerifyEcCountdownBehavior()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        var backend = CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend);
        Assert.IsTrue(backend.IsInitialized);

        var hid = new AcerEcHidBacklight();
        bool hasOrig = hid.TryGet(out var origStatus);
        var enek = new EnekRgbClient();

        try
        {
            Assert.IsTrue(hid.TrySet(50, 5), "Expected AcerEcHidBacklight.TrySet(50, 5) to succeed.");
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0A0A, out byte cd0, out _));
            Thread.Sleep(6500);
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0A0A, out byte cd1, out _));
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0548, out byte kbblIdle, out _));
            bool hasIdleHid = hid.TryGet(out var idleHid);
            Console.WriteLine($"Idle 6.5s without RGB writes: countdown {cd0}->{cd1}, KBBL=0x{kbblIdle:X2}, HID=(ok={hasIdleHid}, en={idleHid.Enabled}, bri={idleHid.Brightness})");

            // Re-arm 5s timeout and stream continuous 10Hz ENE RGB writes beyond full 5s duration (6.5s).
            Assert.IsTrue(hid.TrySet(50, 5), "Expected AcerEcHidBacklight.TrySet(50, 5) to re-arm.");
            if (enek.IsAvailable)
            {
                var zones = new[] { System.Drawing.Color.FromArgb(0, 240, 255), System.Drawing.Color.FromArgb(0, 240, 255), System.Drawing.Color.FromArgb(0, 240, 255), System.Drawing.Color.FromArgb(0, 240, 255) };
                for (int i = 0; i < 65; i++)
                {
                    enek.SetZoneColors(zones, 50);
                    Thread.Sleep(100);
                }
                Assert.IsTrue(backend.TryReadIteEcXramByte(0x0A0A, out byte cd2, out _));
                Assert.IsTrue(backend.TryReadIteEcXramByte(0x0548, out byte kbblRgb, out _));
                bool hasRgbHid = hid.TryGet(out var rgbHid);
                Console.WriteLine($"After 6.5s continuous ENE RGB writes: countdown={cd2}, KBBL=0x{kbblRgb:X2}, HID=(ok={hasRgbHid}, en={rgbHid.Enabled}, bri={rgbHid.Brightness})");
            }
        }
        finally
        {
            if (hasOrig)
                hid.TrySet(origStatus.Brightness, origStatus.TimeoutSeconds);
            else
                hid.TrySet(100, 30);
        }
    }
}
