using System.Globalization;
using System.IO;
using System.Text.Json;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Hardware;
using PreySense.Helpers;
using PreySense.Mode;
using PreySense.Rgb;

namespace PreySense.Tests;

[TestClass]
public sealed class SharedHardwareDefinitionsParityTests
{
    private static string FindRepoRoot()
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            if (File.Exists(Path.Combine(dir, "PreySense.slnx")) ||
                File.Exists(Path.Combine(dir, "PreySense.Core", "PreySense.Core.csproj")))
                return dir;
            dir = Path.GetDirectoryName(dir);
        }
        throw new DirectoryNotFoundException("Could not locate PreySense repository root.");
    }

    private static ulong ParseHex(string hex) =>
        ulong.Parse(hex.AsSpan(2), NumberStyles.HexNumber, CultureInfo.InvariantCulture);

    [TestMethod]
    public void CanonicalJson_MatchesProbeJson_AndGeneratedCoreConstants()
    {
        string root = FindRepoRoot();
        string coreJsonPath = Path.Combine(root, "PreySense.Core", "Resources", "HardwareDefinitions.json");
        string probeJsonPath = Path.Combine(root, "tools", "hardware-research", "probe-definitions.json");

        Assert.IsTrue(File.Exists(coreJsonPath), $"Missing {coreJsonPath}");
        Assert.IsTrue(File.Exists(probeJsonPath), $"Missing {probeJsonPath}");

        string coreRaw = File.ReadAllText(coreJsonPath).Replace("\r\n", "\n");
        string probeRaw = File.ReadAllText(probeJsonPath).Replace("\r\n", "\n");
        Assert.AreEqual(coreRaw, probeRaw, "probe-definitions.json must stay synchronized with HardwareDefinitions.json.");

        using var doc = JsonDocument.Parse(coreRaw);
        var rootEl = doc.RootElement;

        // PCI & MCHBAR
        var pci = rootEl.GetProperty("pci");
        Assert.AreEqual(IntelMchbarLayouts.IntelVendorId, (ushort)pci.GetProperty("intelVendorId").GetInt32());
        Assert.AreEqual(HardwareDefinitions.Pci.NvidiaVendorToken, pci.GetProperty("nvidiaVendorToken").GetString());
        Assert.IsTrue(IntelMchbarLayouts.TryGetLayout((ushort)pci.GetProperty("pantherLakeHostBridgeId").GetInt32(), out var ptlLayout));
        Assert.AreEqual(IntelMchbarAddressLayout.Bits42To17, ptlLayout);

        var i51 = rootEl.GetProperty("platforms").GetProperty("phn16sI51");
        Assert.AreEqual(HardwareDefinitions.Platforms.Phn16sI51ModelId, i51.GetProperty("modelId").GetString());
        Assert.AreEqual(HardwareDefinitions.Platforms.Phn16sI51BoardProduct, i51.GetProperty("boardProduct").GetString());

        // ERAM & XRAM
        var eram = rootEl.GetProperty("registers").GetProperty("eram");
        Assert.AreEqual(AcerEramRegion.Phn16s71Base, ParseHex(eram.GetProperty("phn16s71Base").GetString()!));
        Assert.AreEqual(AcerEramRegion.Phn1671Base, ParseHex(eram.GetProperty("phn1671Base").GetString()!));
        Assert.AreEqual(AcerEramRegion.ActpOffset, (byte)ParseHex(eram.GetProperty("actpOffset").GetString()!));

        var xram = rootEl.GetProperty("registers").GetProperty("xram");
        Assert.AreEqual(DiscoveryFanReference.TableBaseAddress, (ushort)ParseHex(xram.GetProperty("fanTableBase").GetString()!));
        Assert.AreEqual(DiscoveryFanReference.FanmAddress, (ushort)ParseHex(xram.GetProperty("fanm").GetString()!));
        Assert.AreEqual(DiscoveryFanReference.LoadedSlotAddress, (ushort)ParseHex(xram.GetProperty("loadedSlot").GetString()!));

        // WMI
        var wmi = rootEl.GetProperty("wmi");
        Assert.AreEqual(AcerWmi.Namespace, wmi.GetProperty("namespace").GetString());
        Assert.AreEqual(AcerWmi.Classes.GamingFunction, wmi.GetProperty("classes").GetProperty("gamingFunction").GetString());
        Assert.AreEqual(AcerWmi.Classes.ApgeAction, wmi.GetProperty("classes").GetProperty("apgeAction").GetString());
        Assert.AreEqual(AcerWmi.Classes.BatteryControl, wmi.GetProperty("classes").GetProperty("batteryControl").GetString());
        Assert.AreEqual(AcerWmi.Sensors.CpuTemperature, (ulong)wmi.GetProperty("sensors").GetProperty("cpuTemperature").GetInt64());
        Assert.AreEqual(AcerWmi.Sensors.GpuTemperature, (ulong)wmi.GetProperty("sensors").GetProperty("gpuTemperature").GetInt64());

        // SMBIOS 172 & HID Lighting
        var lighting = rootEl.GetProperty("smbiosAndLighting");
        Assert.AreEqual((int)HardwareDefinitions.SmbiosAndLighting.SmbiosType, lighting.GetProperty("smbiosType").GetInt32());
        Assert.AreEqual(HidModeKeyWatcher.AcerEcHardwareId, lighting.GetProperty("acerEcHardwareId").GetString());
        Assert.AreEqual(HidModeKeyWatcher.ChiconyVendorId, (ushort)lighting.GetProperty("chiconyVendorId").GetInt32());
        Assert.AreEqual(HidModeKeyWatcher.ChiconySpecialKeyUsagePage, (ushort)lighting.GetProperty("chiconySpecialKeyUsagePage").GetInt32());
        var usb = lighting.GetProperty("usbLighting");
        Assert.AreEqual(OemUsbLightingProtocol.Ph1673SunrexProductId, (ushort)usb.GetProperty("ph1673SunrexProductId").GetInt32());
        Assert.AreEqual(OemUsbLightingProtocol.OrdinaryWaveModeId, (byte)usb.GetProperty("ordinaryWaveModeId").GetInt32());
        Assert.AreEqual(OemUsbLightingProtocol.RowWaveModeId, (byte)usb.GetProperty("rowWaveModeId").GetInt32());
    }
}
