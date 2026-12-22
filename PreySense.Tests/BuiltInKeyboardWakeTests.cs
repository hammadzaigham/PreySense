using System.Collections.Generic;
using PreySense.Core.Hardware;
using PreySense.Frontend.Services;
using PreySense.Helpers;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class BuiltInKeyboardWakeTests
{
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
