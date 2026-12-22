// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Management;
using PreySense.Lighting;
using PreySense.Lighting.Engine;
using PreySense.Rgb;
using LightingRgb = PreySense.Lighting.Rgb;

namespace PreySense.Tests;

[TestClass]
public class Ph1672LogoLightingTests
{
    [TestMethod]
    public void DarfonCoverLogoProtocol_MatchesCapturedReportsAndChecksums()
    {
        var report = new byte[DarfonCoverLogoProtocol.FeatureReportLength];

        DarfonCoverLogoProtocol.WriteBrightnessReport(report, 100);
        CollectionAssert.AreEqual(
            new byte[] { 0x00, 0x08, 0x01, 0x01, 0x05, 0x64, 0x01, 0x00, 0x8B },
            report);

        DarfonCoverLogoProtocol.WriteBrightnessReport(report, 0);
        CollectionAssert.AreEqual(
            new byte[] { 0x00, 0x08, 0x01, 0x01, 0x05, 0x00, 0x01, 0x00, 0xEF },
            report);

        DarfonCoverLogoProtocol.WriteBrightnessReport(report, 200);
        Assert.AreEqual(100, report[5]);

        DarfonCoverLogoProtocol.WriteSegmentColorReport(report, 1, 0xFF, 0x00, 0x00);
        CollectionAssert.AreEqual(
            new byte[] { 0x00, 0x14, 0x01, 0x01, 0xFF, 0x00, 0x00, 0x03, 0xE7 },
            report);

        DarfonCoverLogoProtocol.WriteSegmentColorReport(report, 3, 0x00, 0x00, 0xFF);
        CollectionAssert.AreEqual(
            new byte[] { 0x00, 0x14, 0x01, 0x03, 0x00, 0x00, 0xFF, 0x03, 0xE5 },
            report);

        Assert.Throws<ArgumentOutOfRangeException>(() =>
            DarfonCoverLogoProtocol.WriteSegmentColorReport(report, 0, 0, 0, 0));
        Assert.Throws<ArgumentOutOfRangeException>(() =>
            DarfonCoverLogoProtocol.WriteSegmentColorReport(report, 4, 0, 0, 0));

        var second = new byte[DarfonCoverLogoProtocol.FeatureReportLength];
        DarfonCoverLogoProtocol.WriteModeReports(DarfonCoverLogoProtocol.ModeWave, 100, report, second);
        CollectionAssert.AreEqual(
            new byte[] { 0x00, 0x14, 0x03, 0x00, 0x00, 0x00, 0x00, 0x02, 0xE6 },
            report);
        CollectionAssert.AreEqual(
            new byte[] { 0x00, 0x08, 0x00, 0x03, 0x05, 0x64, 0x08, 0x04, 0x7F },
            second);

        DarfonCoverLogoProtocol.WriteModeReports(DarfonCoverLogoProtocol.ModeNeon, 100, report, second);
        CollectionAssert.AreEqual(
            new byte[] { 0x00, 0x14, 0x05, 0x00, 0x00, 0xAE, 0xC7, 0x02, 0x6F },
            report);
        CollectionAssert.AreEqual(
            new byte[] { 0x00, 0x08, 0x00, 0x05, 0x05, 0x64, 0x00, 0x02, 0x87 },
            second);
    }

    [TestMethod]
    public void AcerEcLogoProtocol_EncodesColorBehaviorAndModelScope()
    {
        Assert.AreEqual(0x0000_0050_0000_FF01UL,
            AcerEcLightingProtocol.CreateLogoLedColorPayload(0xFF, 0x00, 0x00, 80));
        Assert.AreEqual(0x0000_0064_C7AE_0001UL,
            AcerEcLightingProtocol.CreateLogoLedColorPayload(0x00, 0xAE, 0xC7, 100));
        Assert.AreEqual(0x0000_0564_1020_3001UL,
            AcerEcLightingProtocol.CreateLogoLedColorPayload(0x30, 0x20, 0x10, 150, speed: 5));

        Assert.AreEqual(0x10001UL, AcerEcLightingProtocol.CreateLogoLedBehaviorPayload(1));
        Assert.AreEqual(0x30001UL, AcerEcLightingProtocol.CreateLogoLedBehaviorPayload(3));
        Assert.AreEqual(0x40001UL, AcerEcLightingProtocol.CreateLogoLedBehaviorPayload(4));

        Assert.IsTrue(AcerEcLightingProtocol.IsBaseLogoModel("Predator PH16-72"));
        Assert.IsTrue(AcerEcLightingProtocol.IsBaseLogoModel("Predator PH18-72"));
        Assert.IsFalse(AcerEcLightingProtocol.IsBaseLogoModel("Predator PHN16S-71"));
        Assert.IsFalse(AcerEcLightingProtocol.IsBaseLogoModel("Predator PH16-71"));
    }

    [TestMethod]
    public void AcerEcBaseLogoDevice_AppliesStaticFramesAndEffectsAndResetsBehaviorCache()
    {
        var calls = new List<(string Method, ulong Input)>();
        var caps = new AcerEcLightingCapabilities(2, 92, true, true, 0);
        using var device = new AcerEcLightingDevice(
            caps,
            AcerEcLightingDevice.BaseLogoSideSelector,
            1,
            (method, value) => calls.Add((method, Convert.ToUInt64(value))));

        Assert.AreEqual("acer-ec-baselogo", device.Id);
        Assert.AreEqual("Base Logo", device.Name);
        Assert.IsTrue(device.IsLogo);
        Assert.IsTrue(device.IsBaseLogo);
        Assert.IsFalse(device.IsKeyboard);

        device.ApplyColors([0x00C7AE00u], 80);
        Assert.HasCount(2, calls);
        Assert.AreEqual(("SetGamingLEDColor", 0x0000_0050_C7AE_0001UL), calls[0]);
        Assert.AreEqual(("SetGamingLEDBehavior", 0x10001UL), calls[1]);

        calls.Clear();
        device.ApplyFrameColors([0x00112233u], 60);
        device.ApplyFrameColors([0x00445566u], 60);
        Assert.HasCount(2, calls);
        Assert.AreEqual(("SetGamingLEDColor", 0x0000_003C_1122_3301UL), calls[0]);
        Assert.AreEqual(("SetGamingLEDColor", 0x0000_003C_4455_6601UL), calls[1]);

        calls.Clear();
        device.ApplyMode(3, 7, 90, 0, 0xAA, 0xBB, 0xCC);
        Assert.HasCount(2, calls);
        Assert.AreEqual(("SetGamingLEDColor", 0x0000_075A_CCBB_AA01UL), calls[0]);
        Assert.AreEqual(("SetGamingLEDBehavior", 0x30001UL), calls[1]);

        calls.Clear();
        device.ApplyMode(4, 5, 100, 0, 0xAA, 0xBB, 0xCC);
        Assert.HasCount(2, calls);
        Assert.AreEqual(("SetGamingLEDColor", 0x0000_0564_0000_0001UL), calls[0]);
        Assert.AreEqual(("SetGamingLEDBehavior", 0x40001UL), calls[1]);

        calls.Clear();
        device.ResetPlatformEnablementVerification();
        device.ApplyFrameColors([0x00010203u], 50);
        Assert.HasCount(2, calls);
        Assert.AreEqual(("SetGamingLEDColor", 0x0000_0032_0102_0301UL), calls[0]);
        Assert.AreEqual(("SetGamingLEDBehavior", 0x10001UL), calls[1]);
    }

    [TestMethod]
    public void AcerEcBaseLogoSink_MapsBuiltInEffectsWithoutOpcodeCollisionAndFallsBackToNeon()
    {
        var calls = new List<(string Method, ulong Input)>();
        var caps = new AcerEcLightingCapabilities(2, 92, true, true, 0);
        using var device = new AcerEcLightingDevice(
            caps,
            AcerEcLightingDevice.BaseLogoSideSelector,
            1,
            (method, value) => calls.Add((method, Convert.ToUInt64(value))));
        var sink = new AcerEcTransportSink(device);

        Assert.AreEqual(LightingSinkKind.CoverLogo, sink.Kind);
        Assert.AreEqual(1, sink.LedCount);

        Assert.IsTrue(sink.ApplyBuiltInHardwareEffect(BuiltInEffect.Static, new LightingRgb(10, 20, 30), 50, 75, 0, false));
        Assert.AreEqual(("SetGamingLEDBehavior", 0x10001UL), calls[^1]);

        calls.Clear();
        Assert.IsTrue(sink.ApplyBuiltInHardwareEffect(BuiltInEffect.Breathing, new LightingRgb(10, 20, 30), 50, 75, 0, false));
        Assert.AreEqual(("SetGamingLEDBehavior", 0x30001UL), calls[^1]);

        calls.Clear();
        Assert.IsTrue(sink.ApplyBuiltInHardwareEffect(BuiltInEffect.Wave, new LightingRgb(10, 20, 30), 50, 75, 0, false));
        Assert.AreEqual(("SetGamingLEDBehavior", 0x40001UL), calls[^1]);
    }

    [TestMethod]
    public void SupportsEcLogoWmi_ValidatesExactMethodSignatures()
    {
        var valid = new Dictionary<string, EcWmiMethodSignature>(StringComparer.OrdinalIgnoreCase)
        {
            ["GetGamingLEDBehavior"] = new(CimType.UInt32, false, CimType.UInt64, false),
            ["SetGamingLEDBehavior"] = new(CimType.UInt64, false, CimType.UInt32, false),
            ["SetGamingLEDColor"] = new(CimType.UInt64, false, CimType.UInt32, false),
        };
        Assert.IsTrue(AcerEcLightingDevice.SupportsEcLogoWmi(valid));

        var missingSet = new Dictionary<string, EcWmiMethodSignature>(valid, StringComparer.OrdinalIgnoreCase);
        missingSet.Remove("SetGamingLEDColor");
        Assert.IsFalse(AcerEcLightingDevice.SupportsEcLogoWmi(missingSet));

        var wrongType = new Dictionary<string, EcWmiMethodSignature>(valid, StringComparer.OrdinalIgnoreCase)
        {
            ["SetGamingLEDColor"] = new(CimType.UInt32, false, CimType.UInt32, false),
        };
        Assert.IsFalse(AcerEcLightingDevice.SupportsEcLogoWmi(wrongType));
    }

    [TestMethod]
    public void Ph1672Topology_KeepsKeyboardCoverLogoBaseLogoAndRearBarDistinct()
    {
        var keyboard = new LightingDeviceInfo(
            "usb:sunrex666a",
            "Sunrex USB keyboard (666A)",
            "Keyboard",
            Enumerable.Range('A', 26).Select((c, i) => new LightingLedInfo(i, ((char)c).ToString())).ToArray(),
            [new(ModeKeyLighting.FollowOperatingMode, "Mode"), new(-1, "Static / individual keys")],
            "Keyboard");
        var darfonCover = new LightingDeviceInfo(
            "usb:darfonba51",
            "Cover Logo",
            "Logo",
            [new(0, "LED 1"), new(1, "LED 2"), new(2, "LED 3")],
            OemLightingController.BuildDarfonCoverLogoModes(),
            "Darfon Cover Logo");
        var ecBase = new LightingDeviceInfo(
            "acer-ec-baselogo",
            "Base Logo",
            "Logo",
            [new(0, "LED 1")],
            OemLightingController.BuildEcLogoModes(),
            "EC Base Logo");
        var rearBar = new LightingDeviceInfo(
            "acer-ec-rear",
            "Rear lightbar",
            "Light bar",
            Enumerable.Range(0, 7).Select(i => new LightingLedInfo(i, $"LED {i + 1}")).ToArray(),
            OemLightingController.BuildEcModes(false, 7),
            "Rear lightbar");

        var unique = LightingDeviceInfo.UniqueTargets([rearBar, ecBase, darfonCover, keyboard]);
        Assert.HasCount(4, unique);
        Assert.AreEqual("usb:sunrex666a", unique[0].Id);
        Assert.AreEqual("usb:darfonba51", unique[1].Id);
        Assert.AreEqual("Cover_Logo", unique[1].DisplayName);
        Assert.IsTrue(unique[1].IsCoverLogo);
        Assert.AreEqual("acer-ec-baselogo", unique[2].Id);
        Assert.AreEqual("Base_Logo", unique[2].DisplayName);
        Assert.IsTrue(unique[2].IsBaseLogo);
        Assert.AreEqual("acer-ec-rear", unique[3].Id);
        Assert.AreEqual("Dynamic_Bar", unique[3].DisplayName);
    }
}
