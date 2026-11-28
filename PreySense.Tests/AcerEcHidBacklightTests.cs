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
        Assert.AreEqual(AcerEcHidBacklight.PayloadLength, payload.Length);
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
}
