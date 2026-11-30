using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Xml.Linq;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;

namespace PreySense.Tests;

[TestClass]
public class AdapterPowerLimitTests
{
    private sealed class FakePhysicalMemory : IPhysicalMemoryByteAccess
    {
        public Dictionary<ulong, byte> Bytes { get; } = new();
        public byte? ForcedReadbackOverride { get; set; }
        public bool FailReads { get; set; }
        public bool FailWrites { get; set; }
        public int WriteCount { get; private set; }

        public bool ReadPhysicalByte(ulong physicalAddress, out byte value)
        {
            if (FailReads)
            {
                value = 0;
                return false;
            }
            if (ForcedReadbackOverride.HasValue)
            {
                value = ForcedReadbackOverride.Value;
                return true;
            }
            return Bytes.TryGetValue(physicalAddress, out value);
        }

        public bool WritePhysicalByte(ulong physicalAddress, byte value)
        {
            WriteCount++;
            if (FailWrites) return false;
            Bytes[physicalAddress] = value;
            return true;
        }

        public void Dispose() { }
    }

    [TestMethod]
    [DataRow(180, (byte)0x07)]
    [DataRow(230, (byte)0x08)]
    [DataRow(330, (byte)0x0A)]
    public void PresetEncodingAndDecoding_RoundTripsSupportedValues(int expectedWatts, byte expectedCode)
    {
        Assert.IsTrue(AdapterPowerLimitService.TryEncodeWatts(expectedWatts, out byte encoded));
        Assert.AreEqual(expectedCode, encoded);

        Assert.IsTrue(AdapterPowerLimitService.TryDecodeCode(expectedCode, out int decoded));
        Assert.AreEqual(expectedWatts, decoded);
    }

    [TestMethod]
    [DataRow(135)]
    [DataRow(200)]
    [DataRow(280)]
    [DataRow(0)]
    public void PresetEncoding_RejectsUnsupportedWattages(int watts)
    {
        Assert.IsFalse(AdapterPowerLimitService.TryEncodeWatts(watts, out byte code));
        Assert.AreEqual((byte)0, code);
        Assert.IsFalse(AdapterPowerLimitService.IsSupportedWatts(watts));
    }

    [TestMethod]
    [DataRow((byte)0x00)]
    [DataRow((byte)0x06)]
    [DataRow((byte)0x09)]
    [DataRow((byte)0xFF)]
    public void PresetDecoding_RejectsUnknownCodes(byte code)
    {
        Assert.IsFalse(AdapterPowerLimitService.TryDecodeCode(code, out int watts));
        Assert.AreEqual(0, watts);
        Assert.IsFalse(AdapterPowerLimitService.IsSupportedCode(code));
    }

    [TestMethod]
    public void PresetIndexConversions_MapDiscreteSliderIndices()
    {
        Assert.AreEqual(180, AdapterPowerLimitService.PresetIndexToWatts(0));
        Assert.AreEqual(230, AdapterPowerLimitService.PresetIndexToWatts(1));
        Assert.AreEqual(330, AdapterPowerLimitService.PresetIndexToWatts(2));

        Assert.AreEqual(0, AdapterPowerLimitService.WattsToPresetIndex(180));
        Assert.AreEqual(1, AdapterPowerLimitService.WattsToPresetIndex(230));
        Assert.AreEqual(2, AdapterPowerLimitService.WattsToPresetIndex(330));

        Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => AdapterPowerLimitService.PresetIndexToWatts(3));
        Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => AdapterPowerLimitService.WattsToPresetIndex(250));
    }

    [TestMethod]
    public void HardwareCapabilityCheck_RequiresSupportedModelAndDriver()
    {
        using var memory = new FakePhysicalMemory();

        var unsupportedModel = new AdapterPowerLimitService(memory, "Nitro ANV16-41");
        Assert.IsFalse(unsupportedModel.CheckCapability(out _));

        var missingDriver = new AdapterPowerLimitService(null, "Predator PHN16S-71");
        Assert.IsFalse(missingDriver.CheckCapability(out _));

        var valid = new AdapterPowerLimitService(memory, "Predator PHN16S-71");
        Assert.IsTrue(valid.CheckCapability(out _));
    }

    [TestMethod]
    public void ReadAndApplyPreset_UsesActpAddressAndVerifiesReadback()
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;
        var service = new AdapterPowerLimitService(memory, "Predator PHN16S-71");

        var initial = service.ReadPreset();
        Assert.IsTrue(initial.Success);
        Assert.AreEqual((byte)0x08, initial.RawCode);
        Assert.AreEqual(230, initial.Watts);

        var applied180 = service.ApplyPreset(180);
        Assert.IsTrue(applied180.Success);
        Assert.AreEqual((byte)0x07, memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress]);
        Assert.AreEqual(180, applied180.ReadbackWatts);

        var invalid = service.ApplyPreset(240);
        Assert.IsFalse(invalid.Success);
        Assert.AreEqual(1, memory.WriteCount, "Invalid wattage must not write to EC.");

        memory.ForcedReadbackOverride = 0x08;
        var mismatch = service.ApplyPreset(330);
        Assert.IsFalse(mismatch.Success);
        Assert.AreEqual(330, mismatch.RequestedWatts);
        Assert.AreEqual(230, mismatch.ReadbackWatts);
    }

    [TestMethod]
    public void TuningConfig_PersistsAndClonesAdapterPowerLimitWatts()
    {
        var config = new TuningConfig { AdapterPowerLimitWatts = 330 };
        var cloned = config.Clone();
        Assert.AreEqual(330, cloned.AdapterPowerLimitWatts);

        string json = JsonSerializer.Serialize(config);
        var roundTripped = JsonSerializer.Deserialize<TuningConfig>(json);
        Assert.IsNotNull(roundTripped);
        Assert.AreEqual(330, roundTripped.AdapterPowerLimitWatts);
    }

    [TestMethod]
    public void TuningSettingsWindow_HasDiscreteAdapterSliderAnd330WWarningBanner()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PreySense.slnx")))
            root = root.Parent;
        Assert.IsNotNull(root);

        var document = XDocument.Load(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "TuningSettingsWindow.xaml"));
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";

        var slider = document.Descendants().Single(e => (string?)e.Attribute(x + "Name") == "AdapterPowerLimitSlider");
        Assert.AreEqual("0", (string?)slider.Attribute("Minimum"));
        Assert.AreEqual("2", (string?)slider.Attribute("Maximum"));
        Assert.AreEqual("1", (string?)slider.Attribute("TickFrequency"));
        Assert.AreEqual("True", (string?)slider.Attribute("IsSnapToTickEnabled"));

        var banner = document.Descendants().Single(e => (string?)e.Attribute(x + "Name") == "Adapter330WWarningBanner");
        Assert.IsNotNull(banner);
    }
}
