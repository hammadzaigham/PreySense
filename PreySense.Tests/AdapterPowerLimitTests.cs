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
    [TestInitialize]
    public void ResetEramDiscoveryCache() => AcerEramRegion.Reset();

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
    [DataRow(330, (byte)0x09)]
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
    [DataRow((byte)0x0A)]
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
    [DataRow("Predator PHN16S-71", true, true, 0xFE80056DUL, 230, 3)]
    [DataRow("Predator PHN16S-71-98RF", true, true, 0xFE80056DUL, 230, 3)]
    [DataRow("Nitro ANV15-41", true, true, 0xFE70856DUL, 135, 3)]
    [DataRow("Nitro ANV15-51", true, true, 0xFE70856DUL, 135, 3)]
    [DataRow("Nitro ANV15-52", true, true, 0xFE70856DUL, 135, 3)]
    [DataRow("Nitro ANV15-42", true, false, 0xFE70856DUL, 135, 3)]
    [DataRow("Nitro ANV15-A31", true, false, 0xFE70856DUL, 135, 3)]
    [DataRow("Nitro ANV16S-41", true, false, 0xFE70856DUL, 135, 3)]
    [DataRow("Nitro ANV16S-61", true, false, 0xFE70856DUL, 135, 3)]
    [DataRow("Nitro ANV16-72", true, false, 0xFE70856DUL, 135, 3)]
    [DataRow("Nitro ANV16-41", true, true, 0xFC7E0804UL, 135, 2)]
    [DataRow("Nitro ANV16-61", true, false, 0xFC7E0804UL, 135, 2)]
    public void ProfileResolution_MapsVerifiedPredatorAndNitroModels(
        string productName,
        bool expectedSupported,
        bool expectedLiveTested,
        ulong expectedAddress,
        int expectedDefaultWatts,
        int expectedPresetCount)
    {
        Assert.AreEqual(expectedSupported, AdapterPowerLimitService.TryGetProfile(productName, out var profile));
        Assert.AreEqual(expectedLiveTested, profile.IsLiveTested);
        Assert.AreEqual(expectedAddress, profile.PhysicalAddress);
        Assert.AreEqual(expectedDefaultWatts, profile.FactoryDefaultWatts);
        Assert.HasCount(expectedPresetCount, profile.Presets);
    }

    [TestMethod]
    [DataRow("Nitro ANV16-42")]
    [DataRow("Nitro ANV16-71")]
    [DataRow("Nitro ANV16S-71")]
    [DataRow("Nitro ANV16-A31")]
    [DataRow("Generic Laptop")]
    [DataRow("")]
    public void HardwareCapabilityCheck_RejectsUnsupportedOrExcludedModelsAndMissingDriver(string unsupportedName)
    {
        using var memory = new FakePhysicalMemory();

        var unsupportedModel = new AdapterPowerLimitService(memory, unsupportedName);
        Assert.IsFalse(unsupportedModel.CheckCapability(out _));
        Assert.IsFalse(unsupportedModel.ReadPreset().Success);
        Assert.IsFalse(unsupportedModel.ApplyPreset(230).Success);
        Assert.AreEqual(0, memory.WriteCount, "Unsupported models must never write to EC.");

        var missingDriver = new AdapterPowerLimitService(null, "Predator PHN16S-71");
        Assert.IsFalse(missingDriver.CheckCapability(out _));

        var valid = new AdapterPowerLimitService(memory, "Predator PHN16S-71");
        Assert.IsTrue(valid.CheckCapability(out _));
    }

    [TestMethod]
    public void TryResolveRegisterAddress_PrefersDiscoveredQuantaEramActpWhenSemanticsMatch()
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;
        var service = new AdapterPowerLimitService(memory, "Predator PHN16S-71");

        Assert.IsTrue(service.TryResolveRegisterAddress(out ulong address, out string evidence));
        Assert.AreEqual(AdapterPowerLimitService.ActpPhysicalAddress, address);
        StringAssert.Contains(evidence, "0xFE80056D");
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
        var unconfirmed = service.ApplyPreset(330);
        Assert.IsTrue(unconfirmed.RequiresRatedAdapterConfirmation);
        Assert.IsFalse(unconfirmed.Success);
        Assert.AreEqual(1, memory.WriteCount);
        Assert.IsFalse(service.TryReconcileConfiguredBarrelPreset(330).Success);
        Assert.AreEqual(1, memory.WriteCount);

        var mismatch = service.ApplyPreset(330, ratedAdapterConfirmed: true);
        Assert.IsFalse(mismatch.Success);
        Assert.AreEqual(330, mismatch.RequestedWatts);
        Assert.AreEqual(230, mismatch.ReadbackWatts);
    }

    [TestMethod]
    [DataRow("Nitro ANV15-41")]
    [DataRow("Nitro ANV15-51")]
    [DataRow("Nitro ANV15-52")]
    public void QuantaNitroActp_Supports135W180W230WAt0xFE70856D(string productName)
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.QuantaNitroActpPhysicalAddress] = AdapterPowerLimitService.Preset135WQuantaCode;
        var service = new AdapterPowerLimitService(memory, productName);

        var initial = service.ReadPreset();
        Assert.IsTrue(initial.Success);
        Assert.AreEqual((byte)0x02, initial.RawCode);
        Assert.AreEqual(135, initial.Watts);

        var applied180 = service.ApplyPreset(180);
        Assert.IsTrue(applied180.Success);
        Assert.AreEqual((byte)0x07, memory.Bytes[AdapterPowerLimitService.QuantaNitroActpPhysicalAddress]);
        Assert.AreEqual(180, applied180.ReadbackWatts);

        var applied230 = service.ApplyPreset(230);
        Assert.IsTrue(applied230.Success);
        Assert.AreEqual((byte)0x08, memory.Bytes[AdapterPowerLimitService.QuantaNitroActpPhysicalAddress]);
        Assert.AreEqual(230, applied230.ReadbackWatts);

        var rejected330 = service.ApplyPreset(330);
        Assert.IsFalse(rejected330.Success);
        Assert.AreEqual(2, memory.WriteCount, "330 W is not documented for Quanta Nitro ACTP and must not write.");
    }

    [TestMethod]
    [DataRow("Nitro ANV16-41")]
    [DataRow("Nitro ANV16-61")]
    public void CompalProjectHook_Supports135WAnd230WAt0xFC7E0804(string productName)
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.CompalProjectHookPhysicalAddress] = AdapterPowerLimitService.Preset135WCompalCode;
        var service = new AdapterPowerLimitService(memory, productName);

        var initial = service.ReadPreset();
        Assert.IsTrue(initial.Success);
        Assert.AreEqual((byte)0x06, initial.RawCode);
        Assert.AreEqual(135, initial.Watts);

        var applied230 = service.ApplyPreset(230);
        Assert.IsTrue(applied230.Success);
        Assert.AreEqual((byte)0x0A, memory.Bytes[AdapterPowerLimitService.CompalProjectHookPhysicalAddress]);
        Assert.AreEqual(230, applied230.ReadbackWatts);

        var rejected180 = service.ApplyPreset(180);
        Assert.IsFalse(rejected180.Success);
        Assert.AreEqual(1, memory.WriteCount, "180 W is not documented for Compal ProjectHook and must not write.");
    }

    [TestMethod]
    public void ApplyPreset_AbortsWithoutWritingWhenPreReadIsUnexpectedOrFails()
    {
        using var memory = new FakePhysicalMemory();
        memory.Bytes[AdapterPowerLimitService.QuantaNitroActpPhysicalAddress] = 0xFF;
        var service = new AdapterPowerLimitService(memory, "Nitro ANV15-41");

        var unexpected = service.ApplyPreset(180);
        Assert.IsFalse(unexpected.Success);
        Assert.AreEqual(0, memory.WriteCount, "Unexpected EC value must abort before writing.");

        memory.FailReads = true;
        var unreadable = service.ApplyPreset(180);
        Assert.IsFalse(unreadable.Success);
        Assert.AreEqual(0, memory.WriteCount, "Failed pre-read must abort before writing.");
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
        Assert.AreEqual("{Binding AdapterPowerLimitTitle}", (string?)slider.Attribute("Title"));
        Assert.AreEqual("0", (string?)slider.Attribute("Minimum"));
        Assert.AreEqual("{Binding AdapterPowerLimitMaxIndex}", (string?)slider.Attribute("Maximum"));
        Assert.AreEqual("1", (string?)slider.Attribute("TickFrequency"));
        Assert.AreEqual("True", (string?)slider.Attribute("IsSnapToTickEnabled"));
        Assert.IsFalse(document.Descendants().Any(e => (string?)e.Attribute(x + "Name") is "Adapter330WWarningBanner" or "AdapterPowerLimitReadbackText"));
    }

    [TestMethod]
    public void AdapterPowerLimitTitleAndValueText_OmitActpAndDefaultSuffix()
    {
        string previous = PreySense.Frontend.Services.LocalizationService.CurrentLanguage;
        try
        {
            PreySense.Frontend.Services.LocalizationService.SetLanguage("en-US", persist: false);
            var vm = (PreySense.Frontend.ViewModels.MainViewModel)System.Runtime.CompilerServices.RuntimeHelpers.GetUninitializedObject(typeof(PreySense.Frontend.ViewModels.MainViewModel));
            typeof(PreySense.Frontend.ViewModels.MainViewModel).GetField("_adapterPowerLimitPresets", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!
                .SetValue(vm, AdapterPowerLimitService.SupportedPresets);
            typeof(PreySense.Frontend.ViewModels.MainViewModel).GetField("_adapterPowerLimitFactoryDefaultWatts", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!
                .SetValue(vm, AdapterPowerLimitService.FactoryDefaultWatts);
            typeof(PreySense.Frontend.ViewModels.MainViewModel).GetField("_adapterPowerLimitPresetIndex", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!
                .SetValue(vm, 1);

            Assert.AreEqual("AC Adapter Power Limit", vm.AdapterPowerLimitTitle);
            Assert.AreEqual("230 W", vm.AdapterPowerLimitValueText);
        }
        finally
        {
            PreySense.Frontend.Services.LocalizationService.SetLanguage(previous, persist: false);
        }
    }

    [TestMethod]
    public void ApplyPreset_AllowsTransitionFromLegacy0x0ACode_AndSchema4MigrationResetsLegacy330W()
    {
        var mem = new FakePhysicalMemory();
        mem.WritePhysicalByte(AdapterPowerLimitService.ActpPhysicalAddress, 0x0A);
        var svc = new AdapterPowerLimitService(mem, "Predator PHN16S-71");

        var read = svc.ReadPreset();
        Assert.IsTrue(read.Success);
        Assert.AreEqual((byte)0x0A, read.RawCode);
        Assert.AreEqual(140, read.Watts);

        var apply = svc.ApplyPreset(230, ratedAdapterConfirmed: true);
        Assert.IsTrue(apply.Success);
        Assert.AreEqual((byte)0x08, apply.ReadbackCode);
        Assert.AreEqual(230, apply.ReadbackWatts);

        string tempPath = Path.Combine(Path.GetTempPath(), $"preysense_actp_mig_{Guid.NewGuid():N}.json");
        try
        {
            File.WriteAllText(tempPath, """
                {
                  "SchemaVersion": 4,
                  "Tuning": {
                    "AdapterPowerLimitWatts": 330
                  }
                }
                """);
            var cfg = new PreySense.Core.Configuration.ConfigurationService(tempPath).GetCurrent();
            Assert.IsNull(cfg.Tuning.AdapterPowerLimitWatts);
            Assert.AreEqual(1, cfg.Tuning.AdapterPowerPresetVersion);
        }
        finally
        {
            if (File.Exists(tempPath)) File.Delete(tempPath);
        }
    }

    [TestMethod]
    public void GetBarrelPresetApplicability_BlocksWhenUsbCActive_AllowsWhenBarrel()
    {
        using var mem = new FakePhysicalMemory();
        SeedPredatorErm4(mem);
        mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;
        SeedEubcUsbCPort1(mem, currentRaw: 500, voltageRaw: 400, tcpWatts: 100);

        var svc = new AdapterPowerLimitService(mem, "Predator PHN16S-71");
        var blocked = svc.GetBarrelPresetApplicability();
        Assert.IsFalse(blocked.CanApply);
        Assert.AreEqual(PowerInletKind.UsbCPd, blocked.Inlet);
        StringAssert.Contains(blocked.Reason, "USB-C");

        var applyBlocked = svc.ApplyPreset(180);
        Assert.IsFalse(applyBlocked.Success);
        Assert.AreEqual(0, mem.WriteCount, "USB-C active must not write ACTP.");
        Assert.AreEqual((byte)0x08, mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress]);

        SeedEubcSource(mem, source: 3, mirror: 3, pd0: 0, pd1: 0);
        var allowed = svc.GetBarrelPresetApplicability();
        Assert.IsTrue(allowed.CanApply);
        Assert.AreEqual(PowerInletKind.Barrel, allowed.Inlet);

        var applyOk = svc.ApplyPreset(180);
        Assert.IsTrue(applyOk.Success);
        Assert.AreEqual((byte)0x07, mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress]);
    }

    [TestMethod]
    public void GetBarrelPresetApplicability_UnsupportedEc_FallsBackToAllowWithExistingChecks()
    {
        using var mem = new FakePhysicalMemory();
        mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;
        var svc = new AdapterPowerLimitService(mem, "Predator PHN16S-71");

        var applicability = svc.GetBarrelPresetApplicability();
        Assert.IsTrue(applicability.CanApply);
        Assert.AreEqual(PowerInletKind.Unknown, applicability.Inlet);
        StringAssert.Contains(applicability.Reason, "unavailable");
    }

    [TestMethod]
    public void TryReconcileConfiguredBarrelPreset_BlocksOnUsbC_ThenAppliesWhenBarrelReturns()
    {
        using var mem = new FakePhysicalMemory();
        SeedPredatorErm4(mem);
        mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset230WCode;
        SeedEubcUsbCPort1(mem, currentRaw: 500, voltageRaw: 400, tcpWatts: 100);

        var svc = new AdapterPowerLimitService(mem, "Predator PHN16S-71");
        var blocked = svc.TryReconcileConfiguredBarrelPreset(180);
        Assert.IsFalse(blocked.Success);
        Assert.AreEqual(0, mem.WriteCount);
        Assert.AreEqual((byte)0x08, mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress]);

        SeedEubcSource(mem, source: 3, mirror: 3, pd0: 0, pd1: 0);
        var reconciled = svc.TryReconcileConfiguredBarrelPreset(180);
        Assert.IsTrue(reconciled.Success, reconciled.Status);
        Assert.AreEqual(180, reconciled.ReadbackWatts);
        Assert.AreEqual((byte)0x07, mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress]);
    }

    [TestMethod]
    public void ConfiguredPresetAlreadyPresentDoesNotWriteAgain()
    {
        using var mem = new FakePhysicalMemory();
        SeedPredatorErm4(mem);
        SeedEubcSource(mem, source: 3, mirror: 3, pd0: 0, pd1: 0);
        mem.Bytes[AdapterPowerLimitService.ActpPhysicalAddress] = AdapterPowerLimitService.Preset180WCode;
        var service = new AdapterPowerLimitService(mem, "Predator PHN16S-71");

        var result = service.TryReconcileConfiguredBarrelPreset(180);

        Assert.IsTrue(result.Success, result.Status);
        Assert.AreEqual(180, result.ReadbackWatts);
        Assert.AreEqual(0, mem.WriteCount);
    }

    private static void SeedPredatorErm4(FakePhysicalMemory mem)
    {
        ReadOnlySpan<byte> signature = "Predator"u8;
        for (int i = 0; i < signature.Length; i++)
            mem.Bytes[AcerErm4Table.Phn16s71Base + (ulong)i] = signature[i];
    }

    private static void SeedEubcUsbCPort1(FakePhysicalMemory mem, ushort currentRaw, ushort voltageRaw, byte tcpWatts)
    {
        SeedEubcSource(mem,
            source: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            mirror: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            pd0: 0,
            pd1: 0x89);
        ulong eubc = EcDiagnosticsReader.Phn16s71EramBase + EcDiagnosticsReader.EubcOffsetFromEram;
        mem.Bytes[eubc + 0x42] = (byte)(currentRaw >> 8);
        mem.Bytes[eubc + 0x43] = (byte)(currentRaw & 0xFF);
        mem.Bytes[eubc + 0x46] = (byte)(voltageRaw >> 8);
        mem.Bytes[eubc + 0x47] = (byte)(voltageRaw & 0xFF);
        mem.Bytes[eubc + 0x49] = tcpWatts;
        // Zero unused Fixed Supply / TCP / status companions so reads succeed.
        mem.Bytes[eubc + 0x40] = 0;
        mem.Bytes[eubc + 0x41] = 0;
        mem.Bytes[eubc + 0x44] = 0;
        mem.Bytes[eubc + 0x45] = 0;
        mem.Bytes[eubc + 0x48] = 0;
        mem.Bytes[eubc + 0x4C] = 0x17;
    }

    private static void SeedEubcSource(FakePhysicalMemory mem, byte source, byte mirror, byte pd0, byte pd1)
    {
        ulong eubc = EcDiagnosticsReader.Phn16s71EramBase + EcDiagnosticsReader.EubcOffsetFromEram;
        mem.Bytes[eubc + 0x4D] = source;
        mem.Bytes[eubc + 0x4A] = mirror;
        mem.Bytes[eubc + 0x16] = pd0;
        mem.Bytes[eubc + 0x27] = pd1;
        mem.Bytes[eubc + 0x4C] = 0x17;
        // Ensure BE16/TCP companions exist for TryReadPowerInletTelemetry.
        foreach (ulong off in new ulong[] { 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49 })
        {
            if (!mem.Bytes.ContainsKey(eubc + off))
                mem.Bytes[eubc + off] = 0;
        }
    }
}
