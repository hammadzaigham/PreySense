using System.Drawing;
using PreySense.Lighting.Layout;
using PreySense.Rgb;

namespace PreySense.Tests;

[TestClass]
public class OemUsbLightingProtocolTests
{
    [TestMethod]
    public void AcerAndDarfonUseReservedByteThenRgbInOriginalKeyOrder()
    {
        // Per-key output applies the floored gamma 2.2 LED curve; 0x12 (18) maps to 0 while higher channels remain non-zero.
        var c0 = Color.FromArgb(0x12, 0x34, 0x56);
        var c1 = Color.FromArgb(0xab, 0xcd, 0xef);
        byte[] expectedPrefix =
        [
            0, OemUsbLightingProtocol.ApplyLedGamma(c0.R), OemUsbLightingProtocol.ApplyLedGamma(c0.G), OemUsbLightingProtocol.ApplyLedGamma(c0.B),
            0, OemUsbLightingProtocol.ApplyLedGamma(c1.R), OemUsbLightingProtocol.ApplyLedGamma(c1.G), OemUsbLightingProtocol.ApplyLedGamma(c1.B)
        ];
        foreach (var (family, pid) in new[] { (OemUsbKeyboardFamily.Acer, (ushort)0x0117), (OemUsbKeyboardFamily.Acer, (ushort)0x011a), (OemUsbKeyboardFamily.Acer, (ushort)0x0119), (OemUsbKeyboardFamily.Darfon, (ushort)0xba51) })
        {
            var frame = OemUsbLightingProtocol.BuildStaticFrame(family, pid, [c0, c1]);
            Assert.HasCount(512, frame);
            CollectionAssert.AreEqual(expectedPrefix, frame[..8]);
            Assert.IsTrue(frame.Skip(8).All(b => b == 0));
        }
    }

    [TestMethod]
    public void SunrexMapsEscapeAndControlToFirmwareSlots()
    {
        var keys = OemUsbLightingProtocol.GetKeys(OemUsbKeyboardFamily.Sunrex, 0x666a);
        Assert.AreEqual(new OemUsbKey(0, "Left Control", 5), keys.Single(k => k.Index == 0));
        Assert.AreEqual(new OemUsbKey(5, "Escape", 0), keys.Single(k => k.Index == 5));
        var colors = new Color[6];
        colors[0] = Color.FromArgb(64, 128, 255);
        colors[5] = Color.FromArgb(80, 160, 220);
        var frame = OemUsbLightingProtocol.BuildStaticFrame(OemUsbKeyboardFamily.Sunrex, 0x666a, colors);
        Assert.HasCount(504, frame);
        CollectionAssert.AreEqual(
            new byte[] { 0, OemUsbLightingProtocol.ApplyLedGamma(80), OemUsbLightingProtocol.ApplyLedGamma(160), OemUsbLightingProtocol.ApplyLedGamma(220) },
            frame[..4]);
        CollectionAssert.AreEqual(
            new byte[] { 0, OemUsbLightingProtocol.ApplyLedGamma(64), OemUsbLightingProtocol.ApplyLedGamma(128), OemUsbLightingProtocol.ApplyLedGamma(255) },
            frame[20..24]);
    }

    [TestMethod]
    public void TransferMatchesOemFeatureCommandsAndChunkBoundary()
    {
        var transfer = OemUsbLightingProtocol.BuildTransfer(OemUsbKeyboardFamily.Sunrex, 0x767a, [], 50);
        CollectionAssert.AreEqual(new byte[] { 0, 0x12, 0, 0, 8, 0, 0, 0, 0xe5 }, transfer.BeginFeatureReport);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 0x33, 5, 50, 8, 1, 0x82 }, transfer.CommitFeatureReport);
        Assert.HasCount(8, transfer.BodyWriteReports);
        Assert.IsTrue(transfer.BodyWriteReports.Take(7).All(r => r.Length == 65));
        Assert.HasCount(57, transfer.BodyWriteReports[7]);
        Assert.AreEqual(0, transfer.BeforeBodyDelayMs);
        Assert.AreEqual(0, transfer.BetweenWritesDelayMs);
        Assert.AreEqual(0, transfer.BeforeCommitDelayMs);

        var darfon = OemUsbLightingProtocol.BuildTransfer(OemUsbKeyboardFamily.Darfon, 0xba51, [], 0);
        Assert.HasCount(8, darfon.BodyWriteReports);
        Assert.IsTrue(darfon.BodyWriteReports.All(r => r.Length == 65));
        Assert.AreEqual(0, darfon.BeforeBodyDelayMs);
        Assert.AreEqual(0, darfon.BetweenWritesDelayMs);
        Assert.AreEqual(0, darfon.BeforeCommitDelayMs);

        foreach (var pid in new ushort[] { 0x0117, 0x011a, 0x0119 })
        {
            var acer = OemUsbLightingProtocol.BuildTransfer(OemUsbKeyboardFamily.Acer, pid, [], 0);
            Assert.IsTrue(acer.BodyWriteReports.All(r => r.Length == 65));
            Assert.AreEqual((byte)0xb4, acer.CommitFeatureReport[^1]);
            Assert.AreEqual(0, acer.BeforeBodyDelayMs);
            Assert.AreEqual(0, acer.BetweenWritesDelayMs);
            Assert.AreEqual(0, acer.BeforeCommitDelayMs);
        }
    }

    [TestMethod]
    public void ChiconyPids011AAnd0119SharePh1671LayoutAndModes()
    {
        var baseKeys = OemUsbLightingProtocol.GetKeys(OemUsbKeyboardFamily.Acer, 0x0117);
        var baseModes = OemUsbLightingProtocol.GetSupportedModes(OemUsbKeyboardFamily.Acer, 0x0117);
        foreach (var pid in new ushort[] { 0x011a, 0x0119 })
        {
            Assert.IsTrue(OemUsbLightingProtocol.IsKnownProduct(OemUsbKeyboardFamily.Acer, pid));
            CollectionAssert.AreEqual(baseKeys.ToArray(), OemUsbLightingProtocol.GetKeys(OemUsbKeyboardFamily.Acer, pid).ToArray());
            CollectionAssert.AreEqual(baseModes.ToArray(), OemUsbLightingProtocol.GetSupportedModes(OemUsbKeyboardFamily.Acer, pid).ToArray());
        }
    }

    [TestMethod]
    public void GammaCurveSuppressesLowValuesAndPreservesEndpointsAndMonotonicity()
    {
        Assert.AreEqual((byte)0, OemUsbLightingProtocol.ApplyLedGamma(0));
        Assert.AreEqual((byte)255, OemUsbLightingProtocol.ApplyLedGamma(255));
        for (var i = 1; i <= 20; i++)
            Assert.AreEqual((byte)0, OemUsbLightingProtocol.ApplyLedGamma((byte)i), $"Expected 0 at {i}");
        Assert.IsGreaterThanOrEqualTo((byte)1, OemUsbLightingProtocol.ApplyLedGamma(21));
        Assert.IsTrue(OemUsbLightingProtocol.ApplyLedGamma(128) is >= 50 and <= 60);
        for (var i = 1; i < 256; i++)
            Assert.IsGreaterThanOrEqualTo(OemUsbLightingProtocol.ApplyLedGamma((byte)(i - 1)), OemUsbLightingProtocol.ApplyLedGamma((byte)i), $"Monotonicity failed at {i}");

        var frame = OemUsbLightingProtocol.BuildStaticFrame(OemUsbKeyboardFamily.Acer, 0x0117, [Color.FromArgb(10, 128, 255)]);
        Assert.AreEqual((byte)0, frame[1]);
        Assert.AreEqual(OemUsbLightingProtocol.ApplyLedGamma(128), frame[2]);
        Assert.AreEqual((byte)255, frame[3]);
    }

    [TestMethod]
    public void UnknownProductsAndNontransmittedSlotsAreNotAdvertised()
    {
        Assert.IsFalse(OemUsbLightingProtocol.IsKnownProduct(OemUsbKeyboardFamily.Sunrex, 0xffff));
        Assert.Throws<NotSupportedException>(() => OemUsbLightingProtocol.BuildStaticFrame(OemUsbKeyboardFamily.Sunrex, 0xffff, []));
        Assert.Throws<ArgumentException>(() => OemUsbLightingProtocol.BuildStaticFrame(OemUsbKeyboardFamily.Acer, 0x0117, new Color[128]));
        foreach (var key in OemUsbLightingProtocol.GetKeys(OemUsbKeyboardFamily.Sunrex, 0x666c))
        {
            Assert.IsTrue(key.Slot is >= 0 and < 126);
            Assert.AreNotEqual("Unused", key.Name);
        }
        var initial = OemUsbLightingProtocol.BuildInitializationReport();
        Assert.HasCount(65, initial);
        CollectionAssert.AreEqual(new byte[] { 0, 0x41, 1 }, initial[..3]);
    }

    [TestMethod]
    public void PerKeySinkTargetsSixtyFpsWithoutArtificialPerFrameDelays()
    {
        var sink = (OemUsbPerKeySink)System.Runtime.CompilerServices.RuntimeHelpers.GetUninitializedObject(typeof(OemUsbPerKeySink));
        Assert.AreEqual(60, sink.MaxTargetFps);
    }

    [TestMethod]
    public void BuiltInAcerHidModeMappingAvoidsOpcodeCollisionsWithBuiltInEnumValues()
    {
        Assert.AreEqual((byte)2, LightingSinkHelpers.MapBuiltInToAcerHidMode(PreySense.Lighting.BuiltInEffect.Static));
        Assert.AreEqual((byte)4, LightingSinkHelpers.MapBuiltInToAcerHidMode(PreySense.Lighting.BuiltInEffect.Breathing));
        Assert.AreEqual((byte)5, LightingSinkHelpers.MapBuiltInToAcerHidMode(PreySense.Lighting.BuiltInEffect.Neon));
        Assert.AreEqual((byte)7, LightingSinkHelpers.MapBuiltInToAcerHidMode(PreySense.Lighting.BuiltInEffect.Wave));
        Assert.AreEqual((byte)8, LightingSinkHelpers.MapBuiltInToAcerHidMode(PreySense.Lighting.BuiltInEffect.Ripple));
        Assert.AreEqual((byte)10, LightingSinkHelpers.MapBuiltInToAcerHidMode(PreySense.Lighting.BuiltInEffect.Snake));
    }

    [TestMethod]
    public void DirectHidAndUsbLightingSinksTargetSixtyFps()
    {
        using var enek = new EnekRgbClient();
        Assert.AreEqual(60, new EnekZoneKeyboardSink(enek).MaxTargetFps);
        Assert.AreEqual(60, new EnekCoverLogoSink(enek).MaxTargetFps);

        var hidSink = (AcerHidTransportSink)System.Runtime.CompilerServices.RuntimeHelpers.GetUninitializedObject(typeof(AcerHidTransportSink));
        var darfonSink = (DarfonCoverLogoSink)System.Runtime.CompilerServices.RuntimeHelpers.GetUninitializedObject(typeof(DarfonCoverLogoSink));
        Assert.AreEqual(60, hidSink.MaxTargetFps);
        Assert.AreEqual(60, darfonSink.MaxTargetFps);
    }

    [TestMethod]
    public void Sunrex666And667LayoutsMapAllPhysicalSlotsAndPreviouslyUnlitKeys()
    {
        (int Index, string Name, int Slot)[] expectedAnsi =
        [
            (13, "\\ (ANSI)", 92),
            (15, "Q", 8),
            (20, "A", 9),
            (26, "S", 15),
            (60, "Right Alt", 59),
            (72, "Option", 65),
            (73, "/", 70),
            (74, ";", 63),
            (80, "'", 69),
            (81, "]", 74),
            (82, "Backspace", 91),
            (86, "Left Enter", 93),
            (103, "Media Next Track", 108),
            (104, "Media Previous", 96),
            (105, "Media Play/Pause", 102),
            (106, "PredatorSense", 97),
            (107, "Power", 114),
            (115, "Number Pad 3", 112),
            (120, "Number Pad Enter", 119),
            (122, "Number Pad +", 117),
            (123, "Number Pad -", 116),
            (124, "Number Pad *", 115),
        ];

        foreach (ushort pid in new ushort[] { 0x666a, 0x666d, 0x866a, 0x866d, 0x667a, 0x667d, 0x867a, 0x867d })
        {
            var keys = OemUsbLightingProtocol.GetKeys(OemUsbKeyboardFamily.Sunrex, pid);
            Assert.HasCount(103, keys, $"Unexpected key count for Sunrex {pid:X4}");
            foreach (var (index, name, slot) in expectedAnsi)
                Assert.AreEqual(new OemUsbKey(index, name, slot), keys.Single(k => k.Index == index));
        }

        // Verify full-keyboard frame routing illuminates all 103 firmware slots (no dropped keys or blank white slots).
        var sunrex666a = OemUsbLightingProtocol.GetKeys(OemUsbKeyboardFamily.Sunrex, 0x666a);
        var bridgeMap = OemKeyBridge.BuildOemIndexToFrameCellMap(sunrex666a.Select(k => (k.Index, k.Name)), 126);
        var frame = new PreySense.Lighting.Frame();
        frame.Fill(new PreySense.Lighting.Rgb(255, 255, 255));
        var oemRgb = new PreySense.Lighting.Rgb[126];
        OemKeyBridge.MapFrameToOemBuffer(frame.Cells, bridgeMap, oemRgb);
        var colors = oemRgb.Select(c => Color.FromArgb(c.R, c.G, c.B)).ToArray();
        var wire = OemUsbLightingProtocol.BuildStaticFrame(OemUsbKeyboardFamily.Sunrex, 0x666a, colors);
        foreach (var (_, name, slot) in expectedAnsi)
        {
            int offset = slot * 4;
            Assert.AreEqual((byte)255, wire[offset + 1], $"Slot {slot} ({name}) R channel remained unlit.");
            Assert.AreEqual((byte)255, wire[offset + 2], $"Slot {slot} ({name}) G channel remained unlit.");
            Assert.AreEqual((byte)255, wire[offset + 3], $"Slot {slot} ({name}) B channel remained unlit.");
        }

        // ISO and JIS siblings keep region-specific keys mapped alongside those slots.
        var iso = OemUsbLightingProtocol.GetKeys(OemUsbKeyboardFamily.Sunrex, 0x667b);
        Assert.AreEqual(new OemUsbKey(13, "045", 10), iso.Single(k => k.Index == 13));
        Assert.AreEqual(new OemUsbKey(87, "042", 87), iso.Single(k => k.Index == 87));
        Assert.AreEqual(new OemUsbKey(86, "Left Enter", 93), iso.Single(k => k.Index == 86));

        var jp = OemUsbLightingProtocol.GetKeys(OemUsbKeyboardFamily.Sunrex, 0x666c);
        Assert.AreEqual(new OemUsbKey(66, "Left Space", 29), jp.Single(k => k.Index == 66));
        Assert.AreEqual(new OemUsbKey(87, "]", 87), jp.Single(k => k.Index == 87));
    }
}
