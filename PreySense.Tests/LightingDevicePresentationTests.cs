using PreySense.Rgb;

namespace PreySense.Tests;

[TestClass]
public class LightingDevicePresentationTests
{
    [TestMethod]
    public void DuplicateBarKeepsTheTransportWithAdvertisedAnimations()
    {
        var limited = new LightingDeviceInfo("acer-hid-front", "Front Lightbar", "Lightbar",
            [new(0, "LED 1")], [new(-2, "Mode"), new(2, "Static")], "");
        var animated = limited with { Id = "acer-service:front", Kind = "Lighting device",
            Modes = [new(-2, "Mode"), new(20, "Static"), new(30, "Wave", true), new(40, "Breathing", true)] };
        foreach (var devices in new[] { new[] { limited, animated }, new[] { animated, limited } })
        {
            var selected = LightingDeviceInfo.UniqueTargets(devices).Single();
            Assert.AreEqual(animated.Id, selected.Id);
            Assert.AreEqual("Dynamic_Bar_Front", selected.DisplayName);
            Assert.IsTrue(selected.GetEditorModes().Any(mode => mode.Value == 30 && mode.Name == "Wave"));
        }
    }

    [TestMethod]
    public void PerKeyKeyboard_UsesStaticEditorWithoutDuplicatingHardwareStatic()
    {
        var keys = Enumerable.Range('A', 26).Select((letter, i) => new LightingLedInfo(i, ((char)letter).ToString())).ToArray();
        var device = new LightingDeviceInfo("usb:sample", "Vendor keyboard", "Keyboard", keys,
            [new(-1, "Custom colors"), new(0, "Static"), new(3, "Wave", true)], "Sample");
        Assert.AreEqual("Keyboard", device.DisplayName);
        var modes = device.GetEditorModes();
        Assert.HasCount(3, modes);
        Assert.IsTrue(ModeKeyLighting.IsFollowMode(modes[2].Value));
        Assert.AreEqual("Static", modes[0].Name);
        Assert.AreEqual(-1, modes[0].Value, "The existing individual-color transport ID must be retained.");
        Assert.AreEqual(3, modes[1].Value);
        Assert.AreEqual("Custom colors", device.Modes[0].Name, "Presentation must not rewrite hardware metadata.");
    }

    [TestMethod]
    public void LightBar_StaticUsesIndependentLedColorsAndZoneKeyboardKeepsItsModes()
    {
        LightingLedInfo[] leds = [new(0, "LED 1"), new(1, "LED 2")];
        var bar = new LightingDeviceInfo("bar", "Dynamic bar", "Light bar", leds,
            [new(-1, "Custom colors"), new(2, "Static"), new(4, "Breathing", true)], "Sample");
        Assert.AreEqual("Dynamic_Bar", bar.DisplayName);
        Assert.AreEqual("Dynamic_Bar_Front", (bar with { Name = "Front lightbar" }).DisplayName);
        Assert.AreEqual("Static", bar.GetEditorModes()[0].Name);
        Assert.HasCount(3, bar.GetEditorModes());
        Assert.IsTrue(ModeKeyLighting.IsFollowMode(bar.GetEditorModes()[2].Value));
        var zones = bar with { Kind = "Keyboard", Name = "Acer keyboard" };
        Assert.AreEqual("Keyboard", zones.DisplayName);
        CollectionAssert.AreEqual(zones.Modes.ToArray(), zones.GetEditorModes().Where(m => !ModeKeyLighting.IsFollowMode(m.Value)).ToArray());
    }

    [TestMethod]
    public void Logos_DistinguishCoverAndBaseDisplayKeysWithoutMutatingRawIdentity()
    {
        LightingLedInfo[] led = [new(0, "LED 1")];
        LightingModeInfo[] modes = [new(2, "Static")];

        var acerUsbLogo = new LightingDeviceInfo("acer-service:usb-logo", "AcerUSBLogo Device", "Lighting device", led, modes, "USB");
        var coverLogo = new LightingDeviceInfo("acer-hid-first-83", "Cover Logo", "Logo", led, modes, "HID");
        var genericLogo = new LightingDeviceInfo("acer-service:logo", "Logo", "Lighting device", led, modes, "Service");
        var baseLogo = new LightingDeviceInfo("acer-hid-base", "Base Logo", "Logo", led, modes, "HID");
        var palmrestLogo = new LightingDeviceInfo("acer-hid-palmrest", "Palmrest Logo", "Lighting device", led, modes, "HID");

        foreach (var cover in new[] { acerUsbLogo, coverLogo, genericLogo })
        {
            Assert.IsTrue(cover.IsCoverLogo, $"{cover.Name} should be classified as Cover Logo.");
            Assert.IsFalse(cover.IsBaseLogo, $"{cover.Name} must not be classified as Base Logo.");
            Assert.AreEqual("Cover_Logo", cover.DisplayName);
        }

        Assert.AreEqual("AcerUSBLogo Device", acerUsbLogo.Name);
        Assert.AreEqual("acer-service:usb-logo", acerUsbLogo.Id);
        Assert.AreEqual("Cover Logo", coverLogo.Name);
        Assert.AreEqual("acer-hid-first-83", coverLogo.Id);
        Assert.AreEqual("Logo", genericLogo.Name);
        Assert.AreEqual("acer-service:logo", genericLogo.Id);

        foreach (var @base in new[] { baseLogo, palmrestLogo })
        {
            Assert.IsTrue(@base.IsBaseLogo, $"{@base.Name} should be classified as Base Logo.");
            Assert.IsFalse(@base.IsCoverLogo, $"{@base.Name} must not collide with Cover Logo.");
            Assert.AreEqual("Base_Logo", @base.DisplayName);
        }

        Assert.AreEqual("Base Logo", baseLogo.Name);
        Assert.AreEqual("acer-hid-base", baseLogo.Id);
    }
}
