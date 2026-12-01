using PreySense.Core.Hardware;

namespace PreySense.Tests;

[TestClass]
public class AcerEcHidBacklightTests
{
    private static byte[] Hex(string hex)
    {
        var bytes = Convert.FromHexString(hex.Replace(" ", ""));
        Array.Resize(ref bytes, AcerEcHidBacklight.PayloadLength);
        return bytes;
    }

    [TestMethod]
    public void SetPayloadMatchesAcerHardwareServiceLayout()
    {
        // Captured on PHN16-73: brightness 100, 15 s.
        var payload = AcerEcHidBacklight.BuildSetPayload(100, 15);
        Assert.HasCount(AcerEcHidBacklight.PayloadLength, payload);
        CollectionAssert.AreEqual(Hex("00 A0 0A 00 01 02 01 00 64 00 0F 00"), payload);
    }

    [TestMethod]
    public void SetPayloadEncodesLittleEndianAndClampsBrightness()
    {
        var payload = AcerEcHidBacklight.BuildSetPayload(250, 300);
        Assert.AreEqual(100, payload[8]);
        Assert.AreEqual(0, payload[9]);
        Assert.AreEqual(0x2C, payload[10]);
        Assert.AreEqual(0x01, payload[11]);
        Assert.AreEqual(0, AcerEcHidBacklight.BuildSetPayload(-5, -1)[10]);
    }

    [TestMethod]
    public void GetPayloadMatchesAcerHardwareServiceLayout()
    {
        CollectionAssert.AreEqual(Hex("00 A0 0A 00 02 02"), AcerEcHidBacklight.BuildGetPayload());
    }

    [TestMethod]
    public void ParsesGetReplyCapturedOnPhn1673()
    {
        var reply = Hex("00 E0 0A 00 00 02 01 00 64 00 14 00 FF FF");
        Assert.IsTrue(AcerEcHidBacklight.TryParseStatus(reply, out var status));
        Assert.AreEqual(new AcerEcHidBacklight.Status(true, 100, 20), status);
    }

    [TestMethod]
    public void SetReplyIsAcknowledgedEvenThoughDataBytesAreFilled()
    {
        var reply = Hex("00 E0 0A 00 FF FF FF FF FF FF FF FF FF FF");
        Assert.IsTrue(AcerEcHidBacklight.IsAcknowledged(reply));
        Assert.IsFalse(AcerEcHidBacklight.TryParseStatus(reply, out _), "A set ack carries no status.");
    }

    [TestMethod]
    public void RejectsErrorCodesAndOtherCommands()
    {
        Assert.IsFalse(AcerEcHidBacklight.IsAcknowledged(Hex("00 A0 0A 00 02 02")), "Echoed request, not processed.");
        Assert.IsFalse(AcerEcHidBacklight.IsAcknowledged(Hex("0F E0 0A 00")));
        Assert.IsFalse(AcerEcHidBacklight.IsAcknowledged(Hex("00 E0 0B 00")));
        Assert.IsFalse(AcerEcHidBacklight.TryParseStatus(Hex("00 E0 0A 00 00 03 01 00 64 00 14 00"), out _));
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_ProbeBacklightChannels_ReportsBehavior()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        using var ec = new AcerEcHidBacklight();
        using var enek = new PreySense.EnekRgbClient();
        using var oem = new PreySense.Rgb.OemLightingController();
        var backend = PreySense.Core.Hardware.CpuDriverRuntime.Backend;
        var devices = oem.Discover();
        string? kbdId = devices.FirstOrDefault(d => string.Equals(d.Kind, "Keyboard", StringComparison.OrdinalIgnoreCase))?.Id;

        bool ecOk = ec.TryGet(out var origStatus);
        int? origOemBri = kbdId is not null ? oem.TryGetDeviceBrightness(kbdId) : null;
        Console.WriteLine($"INITIAL: EC_Avail={ec.IsAvailable}, EC_Get={ecOk} (En={origStatus.Enabled}, Bri={origStatus.Brightness}, To={origStatus.TimeoutSeconds}) | OEM_Devices={devices.Count} (KbdId={kbdId ?? "none"}, Bri={origOemBri?.ToString() ?? "null"}) | ENEK_Avail={enek.IsAvailable}");
        Assert.IsTrue(ec.IsAvailable, "Expected EC HID backlight to be available on PHN16S-71.");
        Assert.IsTrue(ecOk, "Expected AcerEcHidBacklight.TryGet to succeed.");

        var colors = new[]
        {
            System.Drawing.Color.FromArgb(0, 180, 255),
            System.Drawing.Color.FromArgb(0, 180, 255),
            System.Drawing.Color.FromArgb(0, 180, 255),
            System.Drawing.Color.FromArgb(0, 180, 255)
        };

        try
        {
            foreach (int b in new[] { 25, 50, 75, 37, 0, 100 })
            {
                bool enekSet = enek.SetZoneColors(colors, (byte)b);
                Thread.Sleep(50);
                bool g1 = ec.TryGet(out var s2);
                int? w2 = kbdId is not null ? oem.TryGetDeviceBrightness(kbdId) : null;
                Console.WriteLine($"AFTER ENEK SetZoneColors({b}, ok={enekSet}): EC_Get={g1} (En={s2.Enabled}, Bri={s2.Brightness}, To={s2.TimeoutSeconds}) | OEM_Bri={w2?.ToString() ?? "null"}");
            }

            foreach (int b in new[] { 25, 50, 75, 37, 0, 100 })
            {
                bool ecSet = ec.TrySet(b, origStatus.TimeoutSeconds);
                Thread.Sleep(50);
                bool g1 = ec.TryGet(out var s3);
                int? w3 = kbdId is not null ? oem.TryGetDeviceBrightness(kbdId) : null;
                var regs = EcDiagnosticsReader.TryReadBacklightRegisters(backend, "Predator PHN16S-71");
                Console.WriteLine($"AFTER EC TrySet({b}, {origStatus.TimeoutSeconds}, ok={ecSet}): EC_Get={g1} (En={s3.Enabled}, Bri={s3.Brightness}, To={s3.TimeoutSeconds}) | OEM_Bri={w3?.ToString() ?? "null"} | XRAM(step={regs?.BrightnessStep.ToString() ?? "null"}, pwm={regs?.PwmBrightnessPercent.ToString() ?? "null"}, en={regs?.EnabledFlag}, act={regs?.ActiveFlag})");
            }
        }
        finally
        {
            ec.TrySet(origStatus.Brightness, origStatus.TimeoutSeconds);
            if (enek.IsAvailable)
                enek.SetZoneColors(colors, (byte)Math.Clamp(origStatus.Brightness, 0, 100));
        }
    }
}
