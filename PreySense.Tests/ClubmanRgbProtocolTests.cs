using System.Drawing;
using System.Management;
using System.Runtime.Versioning;
using PreySense.Core.Hardware;
using PreySense.Rgb;

namespace PreySense.Tests;

[TestClass]
[SupportedOSPlatform("windows")]
public class ClubmanRgbProtocolTests
{
    [TestMethod]
    public void FromSmbios_DecodesClubmanThreeZoneKeyboardWithoutLightbars()
    {
        // SMBIOS Type 172 (version 2.81) captured from Predator PT314-51s (Clubman_TLM):
        // Tag 8 = 3 (3-zone EC keyboard), Tag 10 = 2 (RGB supported), Tag 23 = 0 (no lightbars).
        byte[] table = [172, 15, 0, 0, 2, 81, 8, 3, 0, 10, 2, 0, 23, 0, 0, 0, 0];

        var caps = AcerEcLightingCapabilities.FromSmbios(table);

        Assert.AreEqual(new AcerEcLightingCapabilities(2, 81, Keyboard: true, Lightbars: false, KeyboardZoneCount: 3), caps);
    }

    [TestMethod]
    public void TryResolveWmiSchema_AcceptsClubmanLegacyAndModernSchemas()
    {
        var caps = new AcerEcLightingCapabilities(2, 81, Keyboard: true, Lightbars: false, KeyboardZoneCount: 3);
        var clubmanMethods = new Dictionary<string, EcWmiMethodSignature>(StringComparer.OrdinalIgnoreCase)
        {
            ["SetGamingKBBacklight"] = new(CimType.UInt8, true, CimType.UInt32, false),
            ["SetGamingRgbKb"] = new(CimType.UInt32, false, CimType.UInt64, false),
            ["SetGamingLED"] = new(CimType.UInt64, false, CimType.UInt32, false),
            ["GetGamingKBBacklight"] = new(null, false, CimType.UInt8, true, HasReturnStatus: true),
            ["GetGamingSysInfo"] = new(CimType.UInt32, false, CimType.UInt64, false)
        };

        Assert.IsTrue(AcerEcLightingDevice.TryResolveWmiSchema(clubmanMethods, caps, out var clubmanSchema));
        Assert.IsTrue(clubmanSchema.LedMaskAsUInt64);
        Assert.IsTrue(clubmanSchema.ZoneColorAsUInt32);
        Assert.IsFalse(clubmanSchema.GetBacklightTakesInput);
        Assert.IsTrue(clubmanSchema.SupportsGetGamingSysInfo);

        var modernMethods = new Dictionary<string, EcWmiMethodSignature>(StringComparer.OrdinalIgnoreCase)
        {
            ["SetGamingKBBacklight"] = new(CimType.UInt8, true, CimType.UInt32, false),
            ["SetGamingRgbKb"] = new(CimType.UInt64, false, CimType.UInt32, false),
            ["SetGamingLED"] = new(CimType.UInt8, true, CimType.UInt32, false),
            ["GetGamingKBBacklight"] = new(CimType.UInt32, false, CimType.UInt8, true, HasReturnStatus: true)
        };

        Assert.IsTrue(AcerEcLightingDevice.TryResolveWmiSchema(modernMethods, caps, out var modernSchema));
        Assert.IsFalse(modernSchema.LedMaskAsUInt64);
        Assert.IsFalse(modernSchema.ZoneColorAsUInt32);
        Assert.IsTrue(modernSchema.GetBacklightTakesInput);
        Assert.IsFalse(modernSchema.SupportsGetGamingSysInfo);

        var legacyLightbarCaps = new AcerEcLightingCapabilities(2, 81, Keyboard: false, Lightbars: true, KeyboardZoneCount: 0);
        Assert.IsFalse(AcerEcLightingDevice.TryResolveWmiSchema(clubmanMethods, legacyLightbarCaps, out _));
    }

    [TestMethod]
    public void ThreeZoneApplyColors_EncodesUInt64LedMaskAndUInt32ZonePayloads()
    {
        var caps = new AcerEcLightingCapabilities(2, 81, Keyboard: true, Lightbars: false, KeyboardZoneCount: 3);
        var schema = new EcWmiSchema(LedMaskAsUInt64: true, ZoneColorAsUInt32: true, GetBacklightTakesInput: false, SupportsGetGamingSysInfo: true);
        var calls = new List<(string Method, object Value)>();
        var sysInfoQueries = new List<uint>();
        var memory = new FakePhysicalMemory { ByteValue = 0x24 };

        using var device = new AcerEcLightingDevice(
            caps,
            sideSelector: 0,
            count: 3,
            (method, value) => calls.Add((method, value)),
            getBacklight: null,
            schema: schema,
            physicalMemoryProvider: () => memory,
            invokeSysInfo: sysInfoQueries.Add,
            requiresPseeEnable: true);

        device.ApplyColors([0x000000FFu, 0x0000FF00u, 0x00FF0000u], brightness: 85);

        CollectionAssert.AreEqual(new[] { 0u }, sysInfoQueries);
        Assert.AreEqual((byte)0x34, memory.ByteValue, "PSEE bit 4 must be set while preserving unrelated EC 0x03 bits.");
        Assert.HasCount(5, calls); // SetGamingLED + SetGamingKBBacklight + 3 zone colors
        Assert.AreEqual("SetGamingLED", calls[0].Method);
        Assert.IsInstanceOfType<ulong>(calls[0].Value);
        Assert.AreEqual(0x0000070000000008UL, (ulong)calls[0].Value);
        Assert.AreEqual("SetGamingKBBacklight", calls[1].Method);
        CollectionAssert.AreEqual(AcerEcLightingProtocol.CreateKeyboardBrightness(85), (byte[])calls[1].Value);

        for (int zone = 0; zone < 3; zone++)
        {
            Assert.AreEqual("SetGamingRgbKb", calls[2 + zone].Method);
            Assert.IsInstanceOfType<uint>(calls[2 + zone].Value);
        }
        Assert.AreEqual(0x0000FF01u, (uint)calls[2].Value);
        Assert.AreEqual(0x00FF0002u, (uint)calls[3].Value);
        Assert.AreEqual(0xFF000004u, (uint)calls[4].Value);

        // Partial mask: zone 2 disabled -> mask 0x05 (zones 0 and 2)
        calls.Clear();
        device.ApplyColors([0x00112233u, 0u, 0x00445566u], brightness: 60);
        Assert.AreEqual(0x0000050000000008UL, (ulong)calls[0].Value);
        Assert.HasCount(1, sysInfoQueries, "GetGamingSysInfo(0) warmup runs once per session.");
    }

    [TestMethod]
    public void LegacyApplyMode_EnablesZonesViaSetGamingLedAndSetsMode()
    {
        var caps = new AcerEcLightingCapabilities(2, 81, Keyboard: true, Lightbars: false, KeyboardZoneCount: 3);
        var schema = new EcWmiSchema(LedMaskAsUInt64: true, ZoneColorAsUInt32: true, GetBacklightTakesInput: false);
        var calls = new List<(string Method, object Value)>();

        using var device = new AcerEcLightingDevice(
            caps, sideSelector: 0, count: 3, (m, v) => calls.Add((m, v)), schema: schema);

        device.ApplyMode(3, 5, 90, 1, 0x10, 0x20, 0x30);

        Assert.HasCount(2, calls);
        Assert.AreEqual("SetGamingLED", calls[0].Method);
        Assert.AreEqual(0x0000070000000008UL, (ulong)calls[0].Value);
        Assert.AreEqual("SetGamingKBBacklight", calls[1].Method);
        CollectionAssert.AreEqual(
            AcerEcLightingProtocol.CreateKeyboardMode(3, 5, 90, 1, 0x10, 0x20, 0x30),
            (byte[])calls[1].Value);
    }

    [TestMethod]
    [DataRow("Predator PT314-51s", "Clubman_TLM", true)]
    [DataRow("PT314-51s", "Clubman_TLM", true)]
    [DataRow("Predator PT314-51s", "", true)]
    [DataRow("", "Clubman_TLM", true)]
    [DataRow("Predator PT314-52s", "Sith_TGL", false)]
    [DataRow("Predator PHN16-71", "Riptide_RLS", false)]
    [DataRow("Predator PH16-73", "Emira_ARX", false)]
    [DataRow(null, null, false)]
    public void RequiresPseeEcEnable_MatchesOnlyClubmanPlatform(string? model, string? board, bool expected)
    {
        Assert.AreEqual(expected, AcerEcLightingProtocol.RequiresPseeEcEnable(model, board));
    }

    [TestMethod]
    public void ReactiveWake_RechecksFirstLitFrameAfterDarkRecoveryOnlyOnce()
    {
        var memory = new FakePhysicalMemory { ByteValue = 0x40 };
        bool clearDuringWrite = false;
        int litZoneWrites = 0;
        using var keyboard = new AcerEcLightingDevice(new(2, 81, true, false, 3), 0, 3,
            (method, _) =>
            {
                if (method == "SetGamingRgbKb" && memory.ByteValue == 0x50) litZoneWrites++;
                if (method != "SetGamingKBBacklight" || !clearDuringWrite) return;
                Assert.AreEqual((byte)0x50, memory.ByteValue);
                memory.ByteValue = 0x40;
                clearDuringWrite = false;
            }, schema: new(true, true), physicalMemoryProvider: () => memory, requiresPseeEnable: true);
        keyboard.ResetPlatformEnablementVerification();
        keyboard.ApplyFrameColors([0, 0, 0], 100);
        Assert.IsTrue(keyboard.VerifyPseeReadback().Verified);
        litZoneWrites = 0;
        memory.ByteValue = 0x40;
        clearDuringWrite = true;
        keyboard.ApplyFrameColors([0, 0xff, 0], 100);
        Assert.AreEqual((byte)0x50, memory.ByteValue);
        Assert.AreEqual(3, litZoneWrites, "Replay all zones after restoring the dropped flag.");
        int reads = memory.ReadCount;
        keyboard.ApplyFrameColors([0, 0, 0], 100);
        keyboard.ApplyFrameColors([1, 2, 3], 100);
        Assert.AreEqual(reads, memory.ReadCount);
    }

    [TestMethod]
    public void Resume_AlreadyEnabledBitAloneDoesNotConfirmKeyboardOutput()
    {
        var memory = new FakePhysicalMemory { ByteValue = 0x50 };
        using var keyboard = new AcerEcLightingDevice(new(2, 81, true, false, 3), 0, 3,
            (_, _) => { }, schema: new(true, true), physicalMemoryProvider: () => memory, requiresPseeEnable: true);
        keyboard.ResetPlatformEnablementVerification();
        Assert.IsFalse(keyboard.VerifyPseeReadback().Verified);
        keyboard.ApplyFrameColors([0x11, 0x22, 0x33], 80);
        Assert.IsTrue(keyboard.VerifyPseeReadback().Verified);
        keyboard.ResetPlatformEnablementVerification();
        Assert.IsFalse(keyboard.VerifyPseeReadback().Verified);
        keyboard.ApplyMode(1, 3, 75, 1, 0xAA, 0xBB, 0xCC);
        Assert.IsTrue(keyboard.VerifyPseeReadback().Verified);
        Assert.AreEqual(0, memory.WriteCount);
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void Phn1672Logo_ReplaysOnceWhenEnablementDropsAndRollsBackPersistentFailure(bool persistent)
    {
        var memory = new FakePhysicalMemory { ByteValue = 0x41 };
        var calls = new List<string>();
        using var logo = new AcerEcLightingDevice(new(2, 91, true, false, 4),
            AcerEcLightingDevice.CoverLogoSideSelector, 1, (method, _) =>
            {
                calls.Add(method);
                if (method == "SetGamingLEDBehavior" && (persistent || calls.Count == 2))
                    memory.ByteValue = 0x41;
            }, physicalMemoryProvider: () => memory, requiresPseeEnable: true);
        if (persistent)
            Assert.ThrowsExactly<InvalidOperationException>(() => logo.ApplyColors([0xFF], 100));
        else
            logo.ApplyColors([0xFF], 100);
        CollectionAssert.AreEqual(new[] { "SetGamingLEDColor", "SetGamingLEDBehavior",
            "SetGamingLEDColor", "SetGamingLEDBehavior" }, calls);
        Assert.AreEqual(persistent ? (byte)0x41 : (byte)0x51, memory.ByteValue);
    }

    [TestMethod]
    [DataRow("Predator PHN16-72", "EQE_RTX", true)]
    [DataRow("PHN16-72", "JH63T", true)]
    [DataRow("PHN16-72", "JH83T", true)]
    [DataRow("PHN16-72", "", false)]
    [DataRow("PHN16-72", "other", false)]
    [DataRow("PH16-72", "EQE_RTX", false)]
    [DataRow("PH315-55", "EQE_RTX", false)]
    [DataRow("PT314-51s", "Clubman_TLM", false)]
    public void LogoEnablement_RequiresMatchingProductAndBoard(string product, string board, bool expected)
    {
        Assert.AreEqual(expected, AcerEcLightingProtocol.RequiresLogoPsee(product, board));
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void Phn1672Logo_ChecksSavedEffectAndColorWithoutPollingFrames(bool persistent)
    {
        var memory = new FakePhysicalMemory { ByteValue = 0x40 };
        int writes = 0, reads = 0;
        using var logo = new AcerEcLightingDevice(new(2, 91, true, false, 4),
            AcerEcLightingDevice.CoverLogoSideSelector, 1, (_, _) => writes++,
            physicalMemoryProvider: () => memory, requiresPseeEnable: true,
            readLogo: method =>
            {
                reads++;
                if (method == "GetGamingLEDBehavior") return writes == 2 ? 1UL : 3UL;
                Assert.AreEqual("GetGamingLEDColor", method);
                return persistent ? 0UL : 0x0564332211UL;
            });
        void Apply() => logo.ApplyMode(3, 5, 100, 0, 0x11, 0x22, 0x33);
        if (persistent)
        {
            Assert.ThrowsExactly<InvalidOperationException>(Apply);
            Assert.AreEqual((byte)0x40, memory.ByteValue);
        }
        else
        {
            Apply();
            Assert.AreEqual(4, writes);
            logo.ApplyFrameColors([0x112233], 80);
        }
        Assert.AreEqual(4, reads);
    }

    [TestMethod]
    public void Phn1672Logo_VerifiesEnablementBeforeColorAndRestoresOnlyOwnedBit()
    {
        var memory = new FakePhysicalMemory { ByteValue = 0x41 };
        var writes = new List<string>();
        using (var logo = new AcerEcLightingDevice(new(2, 91, true, false, 4),
            AcerEcLightingDevice.CoverLogoSideSelector, 1, (method, _) =>
            {
                Assert.AreEqual((byte)0x51, memory.ByteValue);
                writes.Add(method);
            }, physicalMemoryProvider: () => memory, requiresPseeEnable: true))
        {
            logo.ApplyMode(3, 5, 100, 0, 0, 174, 199);
            CollectionAssert.AreEqual(new[] { "SetGamingLEDColor", "SetGamingLEDBehavior" }, writes);
            memory.ByteValue = 0x41;
            logo.ResetPlatformEnablementVerification();
            logo.ApplyFrameColors([0x112233], 75);
            int reads = memory.ReadCount;
            logo.ApplyFrameColors([0x110000], 75);
            Assert.AreEqual(reads, memory.ReadCount);
            Assert.AreEqual(2, memory.WriteCount);
            memory.ByteValue |= 0x02;
        }
        Assert.AreEqual((byte)0x43, memory.ByteValue);
    }

    [TestMethod]
    [DataRow((byte)0x40)]
    [DataRow((byte)0x50)]
    public void Phn1672Logo_FailedBehaviorRestoresPriorEnablement(byte original)
    {
        var memory = new FakePhysicalMemory { ByteValue = original };
        using var logo = new AcerEcLightingDevice(new(2, 91, true, false, 4),
            AcerEcLightingDevice.CoverLogoSideSelector, 1, (method, _) =>
            {
                if (method == "SetGamingLEDBehavior") throw new InvalidOperationException("offline");
            }, physicalMemoryProvider: () => memory, requiresPseeEnable: true);
        Assert.ThrowsExactly<InvalidOperationException>(() => logo.ApplyColors([0xff], 80));
        Assert.AreEqual(original, memory.ByteValue);
    }

    [TestMethod]
    public void Phn1672Logo_UnverifiedEnablementRollsBackBeforeAnyLogoCommand()
    {
        var memory = new FakePhysicalMemory { ByteValue = 0x40, FailReadNumber = 2 };
        using var logo = new AcerEcLightingDevice(new(2, 91, true, false, 4),
            AcerEcLightingDevice.CoverLogoSideSelector, 1, (_, _) => Assert.Fail("Logo write before readback"),
            physicalMemoryProvider: () => memory, requiresPseeEnable: true);
        Assert.ThrowsExactly<InvalidOperationException>(() => logo.ApplyColors([0xff], 80));
        Assert.AreEqual((byte)0x40, memory.ByteValue);
        Assert.AreEqual(2, memory.WriteCount);
    }

    [TestMethod]
    public void PseeLifecycle_EnablesWithReadback_ReassertsAfterReset_AndRestoresOwnershipOnly()
    {
        var caps = new AcerEcLightingCapabilities(2, 81, Keyboard: true, Lightbars: false, KeyboardZoneCount: 3);
        var schema = new EcWmiSchema(LedMaskAsUInt64: true, ZoneColorAsUInt32: true, GetBacklightTakesInput: false);
        var memory = new FakePhysicalMemory { ByteValue = 0x65 };

        using (var device = new AcerEcLightingDevice(
            caps, 0, 3, (_, _) => { }, schema: schema, physicalMemoryProvider: () => memory, requiresPseeEnable: true))
        {
            device.ApplyColors([1u, 2u, 3u], 100);
            Assert.AreEqual((byte)0x75, memory.ByteValue);
            Assert.AreEqual(1, memory.WriteCount);

            // Second frame skips redundant physical writes once PSEE is verified.
            device.ApplyColors([4u, 5u, 6u], 100);
            Assert.AreEqual(1, memory.WriteCount);

            // Simulate EC dropping PSEE bit during sleep followed by resume reassertion.
            memory.ByteValue = 0x65;
            device.ResetPlatformEnablementVerification();
            device.ApplyColors([4u, 5u, 6u], 100);
            Assert.AreEqual((byte)0x75, memory.ByteValue);
            Assert.AreEqual(2, memory.WriteCount);
        }

        Assert.AreEqual((byte)0x65, memory.ByteValue, "Dispose must clear only PSEE bit 4 when PreySense turned it on.");

        // If BIOS/SMM already set PSEE before PreySense started, Dispose must preserve it.
        var preEnabledMemory = new FakePhysicalMemory { ByteValue = 0x11 };
        using (var device = new AcerEcLightingDevice(
            caps, 0, 3, (_, _) => { }, schema: schema, physicalMemoryProvider: () => preEnabledMemory, requiresPseeEnable: true))
        {
            device.ApplyColors([1u, 2u, 3u], 100);
            Assert.AreEqual(0, preEnabledMemory.WriteCount);
        }

        Assert.AreEqual((byte)0x11, preEnabledMemory.ByteValue);
    }

    [TestMethod]
    public void PseeFailureOrUnavailableDriver_DoesNotBlockWmiLightingWrites()
    {
        var caps = new AcerEcLightingCapabilities(2, 81, Keyboard: true, Lightbars: false, KeyboardZoneCount: 3);
        var schema = new EcWmiSchema(LedMaskAsUInt64: true, ZoneColorAsUInt32: true, GetBacklightTakesInput: false);
        var failingMemory = new FakePhysicalMemory { ByteValue = 0x00, FailWrites = true };
        var calls = new List<string>();

        using var device = new AcerEcLightingDevice(
            caps, 0, 3, (m, _) => calls.Add(m), schema: schema, physicalMemoryProvider: () => failingMemory, requiresPseeEnable: true);

        device.ApplyColors([1u, 2u, 3u], 80);
        Assert.HasCount(5, calls);

        calls.Clear();
        using var noDriver = new AcerEcLightingDevice(
            caps, 0, 3, (m, _) => calls.Add(m), schema: schema, physicalMemoryProvider: () => null, requiresPseeEnable: true);

        noDriver.ApplyMode(1, 3, 80, 1, 0xFF, 0x00, 0x00);
        Assert.HasCount(2, calls);
    }

    [TestMethod]
    public void ParameterlessGetGamingKBBacklight_ReadsBrightness()
    {
        var caps = new AcerEcLightingCapabilities(2, 81, Keyboard: true, Lightbars: false, KeyboardZoneCount: 3);
        var schema = new EcWmiSchema(LedMaskAsUInt64: true, ZoneColorAsUInt32: true, GetBacklightTakesInput: false);
        uint? observedSlot = null;

        using var device = new AcerEcLightingDevice(
            caps,
            sideSelector: 0,
            count: 3,
            invoke: null,
            getBacklight: slot =>
            {
                observedSlot = slot;
                // [KBLE, KBLS, KBBP, 0xFF, KBED, KBCR, KBCG, KBCB, KLES, ...]
                return (true, [0x01, 0x03, 75, 0xFF, 0x01, 0x00, 0xAE, 0xC7, 0x03]);
            },
            schema: schema);

        Assert.IsTrue(device.TryReadBrightness(out int brightness));
        Assert.AreEqual(75, brightness);
        Assert.AreEqual(0u, observedSlot);
    }

    [TestMethod]
    public void ThreeZoneKeyboardDescriptor_UsesZoneEditor_AndOemFallbackAppliesThreeZones()
    {
        var threeZone = new LightingDeviceInfo(
            "acer-ec-keyboard",
            "Keyboard (3 zones)",
            "Keyboard",
            [new(0, "Zone 1"), new(1, "Zone 2"), new(2, "Zone 3")],
            OemLightingController.BuildEcModes(isKeyboard: true, ledCount: 3),
            "Keyboard with 3 independent color zones");

        Assert.AreEqual(LightingEditorKind.FourZoneKeyboard, threeZone.EditorKind);
        Assert.AreEqual("Keyboard", threeZone.DisplayName);

        Color[] fourColors =
        [
            Color.FromArgb(0x11, 0x22, 0x33),
            Color.FromArgb(0x44, 0x55, 0x66),
            Color.FromArgb(0x77, 0x88, 0x99),
            Color.FromArgb(0xAA, 0xBB, 0xCC)
        ];
        uint[] sliced = fourColors.Take(threeZone.Leds.Count).Select(c => (uint)(c.R | (c.G << 8) | (c.B << 16))).ToArray();
        Assert.HasCount(3, sliced);
        Assert.AreEqual(0x00998877u, sliced[2]);
    }

    [TestMethod]
    public void TransientPseeFailure_DoesNotLatchPermanentFailure_AndRecoversOnRetry()
    {
        var caps = new AcerEcLightingCapabilities(2, 81, Keyboard: true, Lightbars: false, KeyboardZoneCount: 3);
        var schema = new EcWmiSchema(LedMaskAsUInt64: true, ZoneColorAsUInt32: true, GetBacklightTakesInput: false);
        var memory = new FakePhysicalMemory { ByteValue = 0x65, FailReads = true };
        var calls = new List<string>();

        using (var device = new AcerEcLightingDevice(
            caps, 0, 3, (m, _) => calls.Add(m), schema: schema, physicalMemoryProvider: () => memory, requiresPseeEnable: true))
        {
            // First attempt fails physical read; WMI writes must still run and failure must NOT latch.
            device.ApplyColors([1u, 2u, 3u], 80);
            Assert.HasCount(5, calls);
            Assert.IsFalse(device.VerifyPseeReadback().Verified);

            // Second attempt reads successfully, fails write; WMI fallback still proceeds and failure still does NOT latch.
            calls.Clear();
            memory.FailReads = false;
            memory.FailWrites = true;
            device.ApplyMode(1, 3, 80, 1, 0xFF, 0x00, 0x00);
            Assert.HasCount(2, calls);
            Assert.IsFalse(device.VerifyPseeReadback().Verified);

            // Third attempt succeeds once physical memory write recovers, and enables PSEE with readback.
            calls.Clear();
            memory.FailWrites = false;
            device.ApplyColors([4u, 5u, 6u], 90);
            Assert.HasCount(5, calls);
            Assert.AreEqual((byte)0x75, memory.ByteValue);
            var verify = device.VerifyPseeReadback();
            Assert.IsTrue(verify.Supported);
            Assert.IsTrue(verify.Verified);
            Assert.AreEqual((byte)0x75, verify.RegisterValue);
        }

        Assert.AreEqual((byte)0x65, memory.ByteValue, "Dispose must still clear PSEE bit 4 once PreySense acquired ownership.");
    }

    [TestMethod]
    public void PostWmiPseeReadback_DetectsClearedBitAndReenables_AndReportsPlatformSupport()
    {
        var caps = new AcerEcLightingCapabilities(2, 81, Keyboard: true, Lightbars: false, KeyboardZoneCount: 3);
        var schema = new EcWmiSchema(LedMaskAsUInt64: true, ZoneColorAsUInt32: true, GetBacklightTakesInput: false);
        var memory = new FakePhysicalMemory { ByteValue = 0x24 };

        using (var device = new AcerEcLightingDevice(
            caps,
            sideSelector: 0,
            count: 3,
            (method, _) =>
            {
                // Simulate firmware/SMM clearing PSEE bit 4 during SetGamingKBBacklight.
                if (method == "SetGamingKBBacklight")
                    memory.ByteValue &= unchecked((byte)~AcerEcLightingProtocol.ClubmanPseeBitMask);
            },
            schema: schema,
            physicalMemoryProvider: () => memory,
            requiresPseeEnable: true))
        {
            device.ApplyColors([0x11u, 0x22u, 0x33u], 100);
            Assert.AreEqual((byte)0x34, memory.ByteValue, "Post-WMI PSEE readback must detect the cleared bit and re-enable it.");
            Assert.AreEqual(2, memory.WriteCount);

            device.ApplyMode(1, 3, 75, 1, 0xAA, 0xBB, 0xCC);
            Assert.AreEqual((byte)0x34, memory.ByteValue, "ApplyMode must also verify and restore PSEE after WMI writes.");
            Assert.AreEqual(3, memory.WriteCount);

            // Simulate firmware clearing PSEE externally after WMI finished.
            memory.ByteValue = 0x24;
            var afterDrop = device.VerifyPseeReadback();
            Assert.IsTrue(afterDrop.Supported);
            Assert.IsFalse(afterDrop.Verified);
            Assert.AreEqual((byte)0x24, afterDrop.RegisterValue);
        }

        using var nonClubman = new AcerEcLightingDevice(
            caps, 0, 3, (_, _) => { }, schema: schema, physicalMemoryProvider: () => memory, requiresPseeEnable: false);
        var notApplicable = nonClubman.VerifyPseeReadback();
        Assert.IsFalse(notApplicable.Supported);
        Assert.IsFalse(notApplicable.Verified);
    }

    [TestMethod]
    public void FrameStreaming_ThrottlesRepeatedPseeReads_WhenPhysicalMemoryFails()
    {
        var caps = new AcerEcLightingCapabilities(2, 81, Keyboard: true, Lightbars: false, KeyboardZoneCount: 3);
        var schema = new EcWmiSchema(LedMaskAsUInt64: true, ZoneColorAsUInt32: true, GetBacklightTakesInput: false);
        var memory = new FakePhysicalMemory { ByteValue = 0x24, FailReads = true };

        using var device = new AcerEcLightingDevice(
            caps, 0, 3, (_, _) => { }, schema: schema, physicalMemoryProvider: () => memory, requiresPseeEnable: true);

        for (int frame = 0; frame < 10; frame++)
            device.ApplyFrameColors([1u, 2u, 3u], 80);

        Assert.AreEqual(1, memory.ReadCount,
            "Continuous frame streaming must throttle failed PSEE reads rather than polling physical memory every frame.");

        // Explicit write must still retry immediately without waiting for the frame cooldown.
        memory.FailReads = false;
        device.ApplyColors([4u, 5u, 6u], 80);
        Assert.AreEqual((byte)0x34, memory.ByteValue);
    }

    private sealed class FakePhysicalMemory : IPhysicalMemoryByteAccess
    {
        public byte ByteValue { get; set; }
        public bool FailReads { get; set; }
        public int FailReadNumber { get; init; }
        public bool FailWrites { get; set; }
        public int ReadCount { get; private set; }
        public int WriteCount { get; private set; }

        public bool ReadPhysicalByte(ulong physicalAddress, out byte value)
        {
            ReadCount++;
            if (FailReads || ReadCount == FailReadNumber || physicalAddress != AcerEcLightingProtocol.ClubmanPseePhysicalAddress)
            {
                value = 0;
                return false;
            }
            value = ByteValue;
            return true;
        }

        public bool WritePhysicalByte(ulong physicalAddress, byte value)
        {
            if (FailWrites || physicalAddress != AcerEcLightingProtocol.ClubmanPseePhysicalAddress)
                return false;
            ByteValue = value;
            WriteCount++;
            return true;
        }

        public void Dispose() { }
    }
}
