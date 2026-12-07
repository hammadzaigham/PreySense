using System.Drawing;
using PreySense.Rgb;

namespace PreySense.Tests;

[TestClass]
public class OemUsbLightingModeTests
{
    [TestMethod]
    public void Ph1673RowWaveSerializesOemParametersWithoutDirectionOrColor()
    {
        var mode = OemUsbLightingProtocol.GetSupportedModes(OemUsbKeyboardFamily.Sunrex, 0x667b)
            .Single(mode => mode.Id == 0x31);
        Assert.AreEqual("ROWWAVE", mode.Name);
        Assert.IsFalse(mode.SupportsDirection);
        Assert.IsFalse(mode.SupportsColor);
        Assert.IsFalse(mode.SupportsRandomColors);
        var steps = OemUsbLightingProtocol.BuildModeTransfer(
            OemUsbKeyboardFamily.Sunrex, 0x667b, 0x31, Color.Red, 60);

        Assert.HasCount(4, steps);
        CollectionAssert.AreEqual(new byte[] { 0, 0xb1, 0, 0, 0, 0, 0, 0, 0x4e }, steps[0].Report);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 0, 0, 0, 0, 0, 0xf5 }, steps[1].Report);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 0x31, 5, 30, 0, 0, 0xa1 }, steps[2].Report);
        CollectionAssert.AreEqual(new byte[] { 0, 0x14, 0, 0, 0, 0, 0, 0, 0xeb }, steps[3].Report);
        CollectionAssert.AreEqual(new[] { 15, 15, 15, 0 }, steps.Select(step => step.DelayAfterMs).ToArray());
    }

    [TestMethod]
    public void RowWaveRejectsDirectionRandomColorAndOutOfRangeSpeed()
    {
        Assert.Throws<ArgumentOutOfRangeException>(() => OemUsbLightingProtocol.BuildModeTransfer(
            OemUsbKeyboardFamily.Sunrex, 0x667b, 0x31, Color.Black, 100, direction: 1));
        Assert.Throws<ArgumentOutOfRangeException>(() => OemUsbLightingProtocol.BuildModeTransfer(
            OemUsbKeyboardFamily.Sunrex, 0x667b, 0x31, Color.Black, 100, speed: 10));
        Assert.Throws<ArgumentException>(() => OemUsbLightingProtocol.BuildModeTransfer(
            OemUsbKeyboardFamily.Sunrex, 0x667b, 0x31, Color.Black, 100, randomColors: true));
    }

    [TestMethod]
    public void Ph1673EditorWaveProjectsRowWaveFlagsAndSerializesAsRowWave()
    {
        Assert.IsTrue(OemUsbLightingProtocol.UsesWaveToRowWaveTranslation(
            OemUsbKeyboardFamily.Sunrex, OemUsbLightingProtocol.Ph1673SunrexProductId));
        Assert.AreEqual(OemUsbLightingProtocol.RowWaveModeId,
            OemUsbLightingProtocol.ResolveWireModeId(
                OemUsbKeyboardFamily.Sunrex, OemUsbLightingProtocol.Ph1673SunrexProductId,
                OemUsbLightingProtocol.OrdinaryWaveModeId));

        var editor = OemUsbLightingProtocol.GetEditorModes(
            OemUsbKeyboardFamily.Sunrex, OemUsbLightingProtocol.Ph1673SunrexProductId);
        Assert.IsFalse(editor.Any(mode => mode.Id == OemUsbLightingProtocol.RowWaveModeId));
        var wave = editor.Single(mode => mode.Name == "WAVE");
        Assert.AreEqual(OemUsbLightingProtocol.OrdinaryWaveModeId, wave.Id);
        Assert.IsFalse(wave.SupportsDirection);
        Assert.IsFalse(wave.SupportsColor);
        Assert.IsFalse(wave.SupportsRandomColors);

        // Saved WAVE (0x03) with a retained direction preference still wires as ROWWAVE 0x31.
        var steps = OemUsbLightingProtocol.BuildModeTransfer(
            OemUsbKeyboardFamily.Sunrex, OemUsbLightingProtocol.Ph1673SunrexProductId,
            OemUsbLightingProtocol.OrdinaryWaveModeId, Color.Red, 60, direction: 2);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 0x31, 5, 30, 0, 0, 0xa1 }, steps[2].Report);
        CollectionAssert.AreEqual(new byte[] { 0, 0x14, 0, 0, 0, 0, 0, 0, 0xeb }, steps[3].Report);
    }

    [TestMethod]
    public void Ph1673LegacySavedRowWaveNormalizesToEditorWaveAndStillWiresAsRowWave()
    {
        // Users could save ROWWAVE 0x31 when GetSupportedModes exposed it before GetEditorModes hid it.
        byte savedRowWave = OemUsbLightingProtocol.RowWaveModeId;
        byte logical = OemUsbLightingProtocol.NormalizeLogicalModeId(
            OemUsbKeyboardFamily.Sunrex, OemUsbLightingProtocol.Ph1673SunrexProductId, savedRowWave);
        Assert.AreEqual(OemUsbLightingProtocol.OrdinaryWaveModeId, logical);

        var editor = OemUsbLightingProtocol.GetEditorModes(
            OemUsbKeyboardFamily.Sunrex, OemUsbLightingProtocol.Ph1673SunrexProductId);
        var mode = editor.FirstOrDefault(m => m.Id == logical);
        Assert.IsNotNull(mode);
        Assert.AreEqual("WAVE", mode.Name);

        var steps = OemUsbLightingProtocol.BuildModeTransfer(
            OemUsbKeyboardFamily.Sunrex, OemUsbLightingProtocol.Ph1673SunrexProductId,
            logical, Color.Red, 60);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 0x31, 5, 30, 0, 0, 0xa1 }, steps[2].Report);

        // Other Sunrex PIDs keep a raw ROWWAVE selection as ROWWAVE.
        Assert.AreEqual(savedRowWave, OemUsbLightingProtocol.NormalizeLogicalModeId(
            OemUsbKeyboardFamily.Sunrex, 0x767a, savedRowWave));
    }

    [TestMethod]
    public void OtherSunrexKeyboardsKeepOrdinaryWaveSeparateFromRowWave()
    {
        ushort pid = 0x767a;
        Assert.IsFalse(OemUsbLightingProtocol.UsesWaveToRowWaveTranslation(OemUsbKeyboardFamily.Sunrex, pid));
        var wave = OemUsbLightingProtocol.GetSupportedModes(OemUsbKeyboardFamily.Sunrex, pid)
            .Single(mode => mode.Name == "WAVE");
        Assert.AreEqual((byte)3, wave.Id);
        Assert.IsTrue(wave.SupportsDirection);
        var editorWave = OemUsbLightingProtocol.GetEditorModes(OemUsbKeyboardFamily.Sunrex, pid)
            .Single(mode => mode.Name == "WAVE");
        Assert.IsTrue(editorWave.SupportsDirection);
        var steps = OemUsbLightingProtocol.BuildModeTransfer(
            OemUsbKeyboardFamily.Sunrex, pid, wave.Id, Color.Black, 60, direction: 2);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 3, 5, 30, 0, 3, 0xcc }, steps[2].Report);
    }

    [TestMethod]
    public void BrightnessPercentMapsToRecoveredFiftyStepRange()
    {
        Assert.AreEqual((byte)0, OemUsbLightingProtocol.MapBrightnessPercent(0));
        Assert.AreEqual((byte)30, OemUsbLightingProtocol.MapBrightnessPercent(60));
        Assert.AreEqual((byte)50, OemUsbLightingProtocol.MapBrightnessPercent(100));
        Assert.AreEqual((byte)50, OemUsbLightingProtocol.MapBrightnessPercent(255));
        Assert.Throws<ArgumentOutOfRangeException>(() => OemUsbLightingProtocol.BuildTransfer(OemUsbKeyboardFamily.Acer, 0x0117, [], 100));
    }

    [TestMethod]
    public void FamilySpecificWaveIdsAndSpeedBoundsStaySeparate()
    {
        var acer = OemUsbLightingProtocol.GetSupportedModes(OemUsbKeyboardFamily.Acer, 0x0117).Single(m => m.Name == "WAVE");
        var darfon = OemUsbLightingProtocol.GetSupportedModes(OemUsbKeyboardFamily.Darfon, 0xba51).Single(m => m.Name == "WAVE");
        var sunrex = OemUsbLightingProtocol.GetSupportedModes(OemUsbKeyboardFamily.Sunrex, 0x767a).Single(m => m.Name == "WAVE");
        Assert.AreEqual((byte)3, acer.Id);
        Assert.AreEqual((byte)4, darfon.Id);
        Assert.AreEqual((byte)3, sunrex.Id);
        Assert.AreEqual(11, acer.SpeedMax);
        Assert.AreEqual(9, sunrex.SpeedMax);
        Assert.IsTrue(acer.SupportsDirection);
        Assert.Throws<ArgumentOutOfRangeException>(() => OemUsbLightingProtocol.BuildModeTransfer(OemUsbKeyboardFamily.Sunrex, 0x767a, 3, Color.Red, 100, 10));
        Assert.Throws<NotSupportedException>(() => OemUsbLightingProtocol.BuildModeTransfer(OemUsbKeyboardFamily.Sunrex, 0x767a, 0x22, Color.Red, 100));
    }

    [TestMethod]
    public void AcerBreathingMatchesNativeFeatureOrderAndChecksums()
    {
        var steps = OemUsbLightingProtocol.BuildModeTransfer(OemUsbKeyboardFamily.Acer, 0x0117, 2, Color.FromArgb(0x12, 0x34, 0x56), 100, 5);
        Assert.HasCount(3, steps);
        CollectionAssert.AreEqual(new byte[] { 0, 0xb1, 0, 0, 0, 0, 0, 0, 0x4e }, steps[0].Report);
        CollectionAssert.AreEqual(new byte[] { 0, 0x14, 0, 0, 0x12, 0x34, 0x56, 0, 0x4f }, steps[1].Report);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 2, 5, 50, 1, 1, 0xba }, steps[2].Report);
        CollectionAssert.AreEqual(new[] { 15, 15, 0 }, steps.Select(s => s.DelayAfterMs).ToArray());
    }

    [TestMethod]
    public void DarfonUsesZeroCommandByteAndInvertedSpeedIncludingNativeWrap()
    {
        var steps = OemUsbLightingProtocol.BuildModeTransfer(OemUsbKeyboardFamily.Darfon, 0xba51, 4, Color.Red, 50, 11, 2);
        Assert.HasCount(4, steps);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 0, 0, 0, 0, 0, 0xf5 }, steps[1].Report);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 0, 4, 0xff, 25, 1, 3, 0xd7 }, steps[3].Report);
    }

    [TestMethod]
    public void Ph1673ColorCycleReplacesNativeNeonAndMatchesOemCapture()
    {
        var family = OemUsbKeyboardFamily.Sunrex;
        var mode = OemUsbLightingProtocol.GetEditorModes(family, 0x667b)
            .Single(m => m.Id == OemUsbLightingProtocol.Ph1673ColorCycleModeId);
        Assert.AreEqual("Color Cycle", mode.Name);
        Assert.IsFalse(mode.SupportsSpeed);
        Assert.IsFalse(mode.SupportsRandomColors);
        Assert.IsFalse(mode.SupportsColor);
        var steps = OemUsbLightingProtocol.BuildModeTransfer(family, 0x667b, mode.Id, Color.Red, 100, speed: 5);
        CollectionAssert.AreEqual(new byte[] { 0, 0xb1, 0, 0, 0, 0, 0, 0, 0x4e }, steps[0].Report);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 0, 0, 0, 0, 0, 0xf5 }, steps[1].Report);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 2, 1, 0x32, 0xe0, 0, 0xe0 }, steps[2].Report);
        CollectionAssert.AreEqual(new byte[] { 0, 0x14, 0, 0, 0, 0, 0, 0, 0xeb }, steps[3].Report);
        Assert.AreEqual((byte)8, OemUsbLightingProtocol.ResolveWireModeId(family, 0x666a, 8));
    }

    [TestMethod]
    public void Ph1673OffUsesExistingZeroBrightnessDirectTransfer()
    {
        var family = OemUsbKeyboardFamily.Sunrex;
        var transfer = OemUsbLightingProtocol.BuildTransfer(family, 0x667b, Array.Empty<Color>(), 0);
        CollectionAssert.AreEqual(new byte[] { 0, 0x12, 0, 0, 8, 0, 0, 0, 0xe5 }, transfer.BeginFeatureReport);
        Assert.HasCount(8, transfer.BodyWriteReports);
        Assert.IsTrue(transfer.BodyWriteReports.All(report => report.All(b => b == 0)));
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 0x33, 5, 0, 8, 1, 0xb4 }, transfer.CommitFeatureReport);
        Assert.ThrowsExactly<NotSupportedException>(() =>
            OemUsbLightingProtocol.BuildModeTransfer(family, 0x667b, 0, Color.Black, 100));
    }

    [TestMethod]
    public void SunrexRandomEffectPlacesModeBeforeColorAndOffIsSingleReport()
    {
        var steps = OemUsbLightingProtocol.BuildModeTransfer(OemUsbKeyboardFamily.Sunrex, 0x666a, 2, Color.Red, 100, 5, randomColors: true);
        Assert.HasCount(4, steps);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 2, 2, 5, 50, 0xe0, 0, 0xdc }, steps[2].Report);
        CollectionAssert.AreEqual(new byte[] { 0, 0x14, 0, 0, 0, 0, 0, 0, 0xeb }, steps[3].Report);
        var off = OemUsbLightingProtocol.BuildModeTransfer(OemUsbKeyboardFamily.Sunrex, 0x666a, 0, Color.Red, 100);
        Assert.HasCount(1, off);
        CollectionAssert.AreEqual(new byte[] { 0, 8, 1, 0, 0, 0, 0, 0, 0xf6 }, off[0].Report);
    }
}
