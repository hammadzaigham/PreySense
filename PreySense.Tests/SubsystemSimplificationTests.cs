using System;
using System.Collections.Generic;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Hardware;
using PreySense.Frontend.Services;
using PreySense.Rgb;

namespace PreySense.Tests;

[TestClass]
public class SubsystemSimplificationTests
{
    private sealed class MemoryStub : IPhysicalMemoryByteAccess
    {
        public Dictionary<ulong, byte> Bytes { get; } = new();
        public int ReadCount { get; private set; }

        public bool ReadPhysicalByte(ulong address, out byte value)
        {
            ReadCount++;
            return Bytes.TryGetValue(address, out value);
        }

        public bool WritePhysicalByte(ulong address, byte value)
        {
            Bytes[address] = value;
            return true;
        }

        public void Dispose() { }
    }

    [TestMethod]
    public void EramTryResolveVerified_CachesAndResetsConsistently()
    {
        AcerEramRegion.Reset();
        try
        {
            var mem = new MemoryStub();
            ulong eram = AcerEramRegion.Phn16s71Base;
            ulong erm4 = eram - 0x100UL;
            byte[] sig = "Predator"u8.ToArray();
            for (int i = 0; i < sig.Length; i++)
                mem.Bytes[erm4 + (ulong)i] = sig[i];
            mem.Bytes[eram + AcerEramRegion.ActpOffset] = 0x08;

            Assert.IsTrue(AcerEramRegion.TryResolveVerified(mem, "PHN16S-71", out ulong resolved1, out _));
            Assert.AreEqual(eram, resolved1);
            int readsAfterFirst = mem.ReadCount;

            Assert.IsTrue(EcDiagnosticsReader.TryResolveVerifiedPredatorEramBase(mem, "PHN16S-71", out ulong resolved2, out _));
            Assert.AreEqual(eram, resolved2);
            Assert.AreEqual(readsAfterFirst, mem.ReadCount, "Second call should hit unified ConditionalWeakTable cache.");

            AcerEramRegion.Reset();
            Assert.IsTrue(AcerEramRegion.TryResolveVerified(mem, "PHN16S-71", out ulong resolved3, out _));
            Assert.AreEqual(eram, resolved3);
            Assert.IsGreaterThan(readsAfterFirst, mem.ReadCount);
        }
        finally
        {
            AcerEramRegion.Reset();
        }
    }

    [TestMethod]
    public void AdapterPowerLimitProfile_FormatsDetailedAndDefaultExperimentalWarnings()
    {
        Assert.IsTrue(AdapterPowerLimitService.TryGetProfile("Predator PHN16S-71", out var phn16s71));
        string phnWarning = phn16s71.FormatExperimentalWarning(AdapterPowerLimitService.Preset330WWatts);
        StringAssert.Contains(phnWarning, "230 W (19.5 V, 11.8 A)");
        StringAssert.Contains(phnWarning, "330 W (~16.9 A)");

        Assert.IsTrue(AdapterPowerLimitService.TryGetProfile("Nitro ANV15-51", out var nitro));
        string nitroWarning = nitro.FormatExperimentalWarning(230);
        StringAssert.Contains(nitroWarning, "ANV15-51 factory limit is 135 W");
        StringAssert.Contains(nitroWarning, "230 W");
    }

    [TestMethod]
    public void LightingDescriptors_ExposeExplicitEditorCapabilities()
    {
        var fourZone = new LightingDeviceInfo(
            "ec-kbd", "4-Zone Keyboard", "Keyboard",
            [new(0, "Zone 1"), new(1, "Zone 2"), new(2, "Zone 3"), new(3, "Zone 4")],
            [new(2, "Static"), new(4, "Breathing"), new(5, "Neon", SupportsColor: false), new(ModeKeyLighting.FollowOperatingMode, "Mode")],
            "4 zones");

        Assert.AreEqual(LightingEditorKind.FourZoneKeyboard, fourZone.EditorKind);
        Assert.IsFalse(fourZone.IsCoverLogo);
        Assert.IsFalse(fourZone.IsModeKey);
        Assert.IsTrue(fourZone.Modes[0].SupportsColorFields);
        Assert.IsTrue(fourZone.Modes[0].SupportsColorWheel);
        Assert.IsFalse(fourZone.Modes[2].SupportsColorFields);
        Assert.IsFalse(fourZone.Modes[2].SupportsColorWheel);
        Assert.IsFalse(fourZone.Modes[3].SupportsColorFields);

        var logo = new LightingDeviceInfo("hid-logo", "Cover Logo", "Logo", [new(0, "LED 1")], [], "Logo");
        Assert.AreEqual(LightingEditorKind.CoverLogo, logo.EditorKind);
        Assert.IsTrue(logo.IsCoverLogo);

        var modeKey = new LightingDeviceInfo("hid-hotkey", "Mode Key", "Hotkey", [new(0, "LED 1")], [], "Hotkey");
        Assert.AreEqual(LightingEditorKind.ModeKey, modeKey.EditorKind);
        Assert.IsTrue(modeKey.IsModeKey);
    }

    [TestMethod]
    public void HotkeyCoordinator_DeduplicatesModeAndBrightnessAcrossTransports()
    {
        var coordinator = new HotkeyCoordinator(dashboardWindowMs: 400, modeCooldownMs: 350, brightnessCooldownMs: 150);
        int modeCount = 0;
        int brightnessSum = 0;

        using var hook = new KeyboardHook(
            onPredatorSensePressed: () => { },
            onPredatorNumberPressed: null,
            onPredatorRPressed: null,
            onModeKeyPressed: () => modeCount++,
            onBrightnessDelta: d => brightnessSum += d,
            onPredatorGPressed: null,
            startHook: false,
            dashboardDeduplicator: coordinator.Dashboard,
            hotkeyCoordinator: coordinator);

        using var hid = new HidModeKeyWatcher(
            onModeKeyPressed: () => modeCount++,
            onBrightnessDelta: d => brightnessSum += d,
            onDashboardKeyPressed: null,
            dashboardDeduplicator: coordinator.Dashboard,
            startWatchers: false,
            hotkeyCoordinator: coordinator);

        // Simultaneous Mode key from KeyboardHook + HidModeKeyWatcher -> 1 activation.
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, HotkeyCodeTable.ModeKeyScanCode, isKeyDown: true, isKeyUp: false, now: 1000));
        Assert.IsFalse(hid.ProcessReport([0x04, 0x85, 0xFF], 3, HidModeKeyWatcher.HidReportSource.AcerEc, nowMs: 1050));
        Assert.AreEqual(1, modeCount);

        // After cooldown -> next Mode key accepted.
        Assert.IsTrue(hid.ProcessReport([0x04, 0x85, 0xFF], 3, HidModeKeyWatcher.HidReportSource.AcerEc, nowMs: 1500));
        Assert.AreEqual(2, modeCount);

        // Simultaneous BrightnessDown from KeyboardHook + HidModeKeyWatcher -> 1 delta.
        Assert.IsTrue(hook.ProcessKeyEvent(0xFF, 0x11, isKeyDown: true, isKeyUp: false, now: 2000));
        Assert.IsFalse(hid.ProcessReport([0x04, 0x11, 0xFF], 3, HidModeKeyWatcher.HidReportSource.AcerEc, nowMs: 2020));
        Assert.AreEqual(-1, brightnessSum);

        // Opposite direction BrightnessUp is accepted after HidModeKeyWatcher's 30ms hardware debounce.
        Assert.IsTrue(hid.ProcessReport([0x04, 0x12, 0xFF], 3, HidModeKeyWatcher.HidReportSource.AcerEc, nowMs: 2060));
        Assert.AreEqual(0, brightnessSum);
    }
}
