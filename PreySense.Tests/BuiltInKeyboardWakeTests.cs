using System.Collections.Generic;
using PreySense.Core.Hardware;
using PreySense.Frontend.Services;
using PreySense.Helpers;
using PreySense.Lighting;
using PreySense.Lighting.Engine;
using PreySense.Lighting.Layout;
using PreySense.Rgb;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class BuiltInKeyboardWakeTests
{
    [TestMethod]
    [DataRow(true)]
    [DataRow(false)]
    public void PredatorAndConsumedChords_LightOnceAcrossHookAndHid(bool isolated)
    {
        bool previous = KeyboardActivity.IsBuiltInWakeIsolationActive;
        KeyboardActivity.RegisterScanHook();
        KeyboardActivity.SetBuiltInWakeIsolationActive(isolated);
        KeyboardActivity.ResetHeldScanKeys();
        using var source = new PreySenseKeyPressSource();
        var cells = new List<int>();
        source.CellPressed += cells.Add;
        int taps = 0, shortcuts = 0, wakes = 0;
        using var hook = new KeyboardHook(() => taps++, _ => shortcuts++, startHook: false);
        void Wake(uint scan, bool extended, uint vk)
        {
            if (scan == HotkeyCodeTable.PredatorScanCode && extended) wakes++;
        }
        KeyboardActivity.BuiltInKeyDownDetails += Wake;
        try
        {
            long now = 0;
            bool Predator(bool down) => hook.HandleHookTransition(0xff, 0x75, down, ++now, 1);
            bool G(bool down) => hook.HandleHookTransition(0x47, 0x22, down, ++now);
            Assert.IsFalse(hook.HandleHookTransition(0xff, 0x75, true, ++now, 0x11));
            Assert.IsTrue(Predator(true));
            KeyboardActivity.NotePredatorTransition(true);
            Assert.IsTrue(Predator(false));
            KeyboardActivity.NotePredatorTransition(false);
            KeyboardActivity.NotePredatorTransition(true);
            Assert.IsTrue(Predator(true));
            Assert.IsTrue(G(true));
            Assert.IsTrue(G(true));
            Assert.IsTrue(Predator(false));
            KeyboardActivity.NotePredatorTransition(false);
            Assert.IsTrue(G(false));
            Assert.IsFalse(G(true));
            KeyboardActivity.NoteKeyboardTransition(0x22, false, true, 0x47, fromRawInput: true);
            Assert.AreEqual(1, taps);
            Assert.AreEqual(1, shortcuts);
            Assert.AreEqual(2, wakes);
            int predator = KeyMap.Find("Predator")!.Cell, g = KeyMap.Find("G")!.Cell;
            CollectionAssert.AreEqual(new[] { predator, predator, g, g }, cells);
        }
        finally
        {
            KeyboardActivity.BuiltInKeyDownDetails -= Wake;
            KeyboardActivity.ResetHeldScanKeys();
            KeyboardActivity.SetBuiltInWakeIsolationActive(previous);
            KeyboardActivity.UnregisterScanHook();
        }
    }

    [TestMethod]
    [DataRow(true, true)]
    [DataRow(true, false)]
    [DataRow(false, true)]
    public void Typing_UsesOneStreamWithOrWithoutLivePreviewAndRecoversFirstIdleKey(bool isolated, bool preview)
    {
        bool previous = KeyboardActivity.IsBuiltInWakeIsolationActive;
        KeyboardActivity.RegisterScanHook();
        KeyboardActivity.SetBuiltInWakeIsolationActive(isolated);
        KeyboardActivity.ResetHeldScanKeys();
        using var engine = new UnifiedLightingEngine(keySourceFactory: () => new PreySenseKeyPressSource())
        {
            Effect = new RainbowKeysEffect(),
            DispatchSynchronously = true
        };
        engine.SetLivePreviewDemand(this, preview);
        var frame = new Frame();
        var presses = new List<uint>();
        void OnScan(uint scan, bool extended) => presses.Add(scan);
        void OnWake(uint scan, bool extended, uint vk) => ProductionHardwareService.WakeLightingWithKey(engine, scan, extended, vk);
        KeyboardActivity.PhysicalKeyScanDown += OnScan;
        KeyboardActivity.BuiltInKeyDownDetails += OnWake;
        KeyboardActivity.KeyDown += engine.WakeFromInput;
        try
        {
            void Transition(uint scan, bool down, bool builtIn = true)
            {
                KeyboardActivity.NoteKeyboardTransition(scan, false, down, 0, fromRawInput: false);
                KeyboardActivity.NoteKeyboardTransition(scan, false, down, 0, fromRawInput: true, builtIn);
            }

            Transition(0x11, true);
            Transition(0x11, true);
            Transition(0x11, false);
            Transition(0x11, true);
            Transition(0x11, false);
            Assert.HasCount(2, presses);
            engine.StepOnce(0.016);
            engine.CopyLatestFrame(frame);
            Assert.AreNotEqual(PreySense.Lighting.Rgb.Black, frame[KeyMap.Find("W")!.Cell]);
            engine.IsIdleDimmed = true;
            if (isolated)
            {
                Transition(0x1E, true, builtIn: false);
                Transition(0x1E, false, builtIn: false);
                Assert.IsTrue(engine.IsIdleDimmed);
            }
            Transition(0x22, true);
            Transition(0x22, false);
            engine.StepOnce(0.016);
            engine.CopyLatestFrame(frame);
            Assert.IsFalse(engine.IsIdleDimmed);
            Assert.AreNotEqual(PreySense.Lighting.Rgb.Black, frame[KeyMap.Find("G")!.Cell]);

            engine.IsIdleDimmed = true;
            using var hook = new KeyboardHook(() => { }, _ => { }, startHook: false);
            Assert.IsTrue(hook.HandleHookTransition(0xff, 0x75, true, 100, 1));
            engine.StepOnce(0.016);
            Assert.IsFalse(engine.IsIdleDimmed);
            Assert.IsTrue(hook.HandleHookTransition(0x52, 0x13, true, 120));
            Assert.IsTrue(hook.HandleHookTransition(0x52, 0x13, false, 130));
            Assert.IsTrue(hook.HandleHookTransition(0xff, 0x75, false, 140, 1));
            engine.StepOnce(0.016);
            engine.CopyLatestFrame(frame);
            Assert.AreNotEqual(PreySense.Lighting.Rgb.Black, frame[KeyMap.Find("Predator")!.Cell]);
            Assert.AreNotEqual(PreySense.Lighting.Rgb.Black, frame[KeyMap.Find("R")!.Cell]);
        }
        finally
        {
            KeyboardActivity.KeyDown -= engine.WakeFromInput;
            KeyboardActivity.BuiltInKeyDownDetails -= OnWake;
            KeyboardActivity.PhysicalKeyScanDown -= OnScan;
            KeyboardActivity.ResetHeldScanKeys();
            KeyboardActivity.SetBuiltInWakeIsolationActive(previous);
            KeyboardActivity.UnregisterScanHook();
        }
    }

    [TestMethod]
    public void ClassifyKeyboardDevice_IdentifiesAcpiAndNonAcpiBuiltInKeyboards()
    {
        // PS/2 / ACPI keyboard
        Assert.IsTrue(BuiltInKeyboardWatcher.ClassifyKeyboardDevice(
            @"\\?\ACPI#10251749#4&1ce6eab1&0#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"));

        // Acer EC HID non-ACPI keyboard
        Assert.IsTrue(BuiltInKeyboardWatcher.ClassifyKeyboardDevice(
            @"\\?\HID#1025174B&Col05#5&154bc755&0&0004#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"));

        // Known internal OEM USB per-key keyboards (Chicony / Sunrex)
        Assert.IsTrue(BuiltInKeyboardWatcher.ClassifyKeyboardDevice(
            @"\\?\HID#VID_04F2&PID_011A&MI_00#7&1234&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"));
        Assert.IsTrue(BuiltInKeyboardWatcher.ClassifyKeyboardDevice(
            @"\\?\HID#VID_05AF&PID_667B&MI_00#7&1234&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"));

        // Generic I2C / ACPI-parented HID keyboard
        Assert.IsTrue(BuiltInKeyboardWatcher.ClassifyKeyboardDevice(
            @"\\?\HID#ELAN0001&Col01#5&1234&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
            _ => new BuiltInKeyboardWatcher.KeyboardPnpMetadata(@"ACPI\ELAN0001\4&1234&0", true, 1)));

        // Internal motherboard USB keyboard marked InLocalMachineContainer without surprise removal
        Assert.IsTrue(BuiltInKeyboardWatcher.ClassifyKeyboardDevice(
            @"\\?\HID#VID_1234&PID_ABCD&MI_00#7&1234&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
            _ => new BuiltInKeyboardWatcher.KeyboardPnpMetadata(@"USB\VID_1234&PID_ABCD\6&1234&0", true, 1)));
    }

    [TestMethod]
    public void ClassifyKeyboardDevice_RejectsExternalUsbBluetoothVirtualAndButtonConverters()
    {
        // External USB keyboard
        Assert.IsFalse(BuiltInKeyboardWatcher.ClassifyKeyboardDevice(
            @"\\?\HID#VID_1D57&PID_FA60&MI_00#7&1560dc78&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
            _ => new BuiltInKeyboardWatcher.KeyboardPnpMetadata(@"USB\VID_1D57&PID_FA60&MI_00\6&3abdf3e2&0&0000", false, 3)));

        // Bluetooth HID keyboard
        Assert.IsFalse(BuiltInKeyboardWatcher.ClassifyKeyboardDevice(
            @"\\?\HID#{00001812-0000-1000-8000-00805f9b34fb}_Dev_VID&02046d_PID&b366#8&1234&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
            _ => new BuiltInKeyboardWatcher.KeyboardPnpMetadata(@"BTHLEDevice\{00001812-0000-1000-8000-00805f9b34fb}", false, 3)));

        // Virtual / RDP / ButtonConverter
        Assert.IsFalse(BuiltInKeyboardWatcher.ClassifyKeyboardDevice(@"\\?\ROOT#RDP_KBD#0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}"));
        Assert.IsFalse(BuiltInKeyboardWatcher.ClassifyKeyboardDevice(
            @"\\?\HID#CONVERTEDDEVICE&Col01#5&20d821d2&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
            _ => new BuiltInKeyboardWatcher.KeyboardPnpMetadata(@"ButtonConverter\ConvertedDevice\4&55f6ee1&0&0", true, 1)));
    }

    [TestMethod]
    public void BuiltInWakeIsolation_BlocksGlobalNoteKeyDownWhilePreservingReactiveAndBuiltInWake()
    {
        bool previousIsolation = KeyboardActivity.IsBuiltInWakeIsolationActive;
        int wakeCount = 0;
        int scanEvents = 0;
        void OnKeyDown() => wakeCount++;
        void OnScanDown(uint _, bool __) => scanEvents++;

        KeyboardActivity.KeyDown += OnKeyDown;
        KeyboardActivity.PhysicalKeyScanDown += OnScanDown;
        try
        {
            KeyboardActivity.SetBuiltInWakeIsolationActive(true);
            KeyboardActivity.NoteKeyDown();
            Assert.AreEqual(0, wakeCount, "External/global NoteKeyDown must not wake lighting while isolation is active.");

            KeyboardActivity.NotePhysicalScanKey(0x1E, false, true);
            KeyboardActivity.NotePhysicalScanKey(0x1E, false, false);
            Assert.AreEqual(1, scanEvents, "Reactive typing scan events must remain preserved while isolation is active.");

            KeyboardActivity.NoteBuiltInKeyDown();
            Assert.AreEqual(1, wakeCount, "Built-in keyboard input must still wake lighting.");

            // Fallback when no built-in keyboard is active
            KeyboardActivity.SetBuiltInWakeIsolationActive(false);
            KeyboardActivity.NoteKeyDown();
            Assert.AreEqual(2, wakeCount);
        }
        finally
        {
            KeyboardActivity.SetBuiltInWakeIsolationActive(previousIsolation);
            KeyboardActivity.KeyDown -= OnKeyDown;
            KeyboardActivity.PhysicalKeyScanDown -= OnScanDown;
        }
    }

    [TestMethod]
    public void EnekRgbClient_ForceReconnectAndWmiReset_DoNotThrowWithoutOpenHandles()
    {
        using var enek = new EnekRgbClient();
        enek.ForceReconnect();
        using var wmi = new WmiController();
        wmi.ResetKeyboardLightingTransport();
    }

    [TestMethod]
    public void BuiltInWakeWithScanDetails_ForwardsWakingKeyAndResetRecoversStuckSlots()
    {
        bool previousIsolation = KeyboardActivity.IsBuiltInWakeIsolationActive;
        var details = new List<(uint Scan, bool Ext, uint Vk)>();
        var scanEvents = new List<(uint Scan, bool Ext)>();
        void OnDetails(uint scan, bool ext, uint vk) => details.Add((scan, ext, vk));
        void OnScan(uint scan, bool ext) => scanEvents.Add((scan, ext));

        KeyboardActivity.BuiltInKeyDownDetails += OnDetails;
        KeyboardActivity.PhysicalKeyScanDown += OnScan;
        try
        {
            KeyboardActivity.ResetHeldScanKeys();
            KeyboardActivity.SetBuiltInWakeIsolationActive(true);
            KeyboardActivity.NoteBuiltInKeyDown(0x1Eu, extended: false, vkCode: 0x41u);
            CollectionAssert.AreEqual(new[] { (0x1Eu, false, 0x41u) }, details);

            KeyboardActivity.NotePhysicalScanKey(0x1Eu, extended: false, isKeyDown: true, vkCode: 0x41u);
            KeyboardActivity.NotePhysicalScanKey(0x1Eu, extended: false, isKeyDown: true, vkCode: 0x41u);
            Assert.HasCount(1, scanEvents);

            // Simulate resume recovery after a missed WM_KEYUP.
            KeyboardActivity.ResetHeldScanKeys();
            KeyboardActivity.NotePhysicalScanKey(0x1Eu, extended: false, isKeyDown: true, vkCode: 0x41u);
            Assert.HasCount(2, scanEvents);
            KeyboardActivity.NotePhysicalScanKey(0x1Eu, extended: false, isKeyDown: false, vkCode: 0x41u);
        }
        finally
        {
            KeyboardActivity.ResetHeldScanKeys();
            KeyboardActivity.SetBuiltInWakeIsolationActive(previousIsolation);
            KeyboardActivity.BuiltInKeyDownDetails -= OnDetails;
            KeyboardActivity.PhysicalKeyScanDown -= OnScan;
        }
    }

    [TestMethod]
    public void TryWakeFromInput_ReturnsTrueOnlyOnIdleDimmedTransition()
    {
        using var engine = new PreySense.Lighting.Engine.UnifiedLightingEngine
        {
            DispatchSynchronously = true,
            Effect = PreySense.Lighting.Effects.Find("nitro-type-flash")!
        };
        Assert.IsFalse(engine.TryWakeFromInput());
        engine.IsIdleDimmed = true;
        Assert.IsTrue(engine.TryWakeFromInput());
        Assert.IsFalse(engine.IsIdleDimmed);
        Assert.IsFalse(engine.TryWakeFromInput());
    }
}
