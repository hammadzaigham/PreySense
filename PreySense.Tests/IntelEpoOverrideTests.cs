using System.Security.Cryptography;
using System.Text.Json.Nodes;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Configuration;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class IntelEpoOverrideTests
{
    private sealed class FakeIntelDttServiceController : IIntelDttServiceController
    {
        public bool Installed { get; set; } = true;
        public bool ShouldSucceed { get; set; } = true;
        public bool FailNextRestart { get; set; }
        public bool? EpoPolicyLoaded { get; set; }
        public int RestartCount { get; private set; }

        public bool IsAnyServiceInstalled() => Installed;
        public bool IsAnyServiceRunning() => Installed;
        public bool? IsEpoPolicyLoaded() => EpoPolicyLoaded;

        public bool RestartRunningServices(out string? error)
        {
            if (!ShouldSucceed || FailNextRestart)
            {
                FailNextRestart = false;
                error = "Simulated service restart failure.";
                return false;
            }

            RestartCount++;
            error = null;
            return true;
        }
    }

    [TestMethod]
    [DataRow(4)]
    [DataRow(5)]
    [DataRow(6)]
    public void LegacyProcessorPackages_StripOnlyFrequencyCapsAndValidate(int version)
    {
        var root = JsonNode.Parse("""
            {
              "Version": 4,
              "Platform": {
                "Desktop": { "PPMSettings": {
                  "AC": { "P1": { "ProcPower": {
                    "FrequencyCapAtom": { "GUID": "75b0ae3f-bce0-45a7-8c89-c9611c25e100", "value": 0 },
                    "FrequencyCapCore": { "GUID": "75b0ae3f-bce0-45a7-8c89-c9611c25e101", "value": 3500 },
                    "EnergyPerfPreferenceAtom": { "GUID": "preserve-me", "value": 40 }
                  }, "OtherSettings": { "FrequencyCapAtom": 123 } } },
                  "DC": { "P6": { "ProcPower": { "FrequencyCapCore": { "GUID": "preserve-format", "value": 2600 } } } }
                } },
                "Mobile": { "PPMSettings": {
                  "AC": { "P2": { "ProcPower": { "FrequencyCapAtom": { "GUID": "preserve-format", "value": 2000 } } } }
                } }
              }
            }
            """)!;
        root["Version"] = version;
        var target = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { "0xB067" };
        string[] original = [root.ToJsonString(), """{"Unrelated":true}"""];
        byte[] originalBytes = IntelDttConfigCodec.EncodeSegments(original);
        Assert.IsTrue(IntelDttConfigCodec.TryReadOemEpoReferences(originalBytes, "0xB067", out _, out var refs));
        Assert.IsTrue(refs["FrequencyCapAtom"].ContainsUnlimited);
        Assert.IsFalse(IntelDttConfigCodec.ValidateModifiedEpoConfig(originalBytes, original.Length, target, out _));

        var (stripped, count) = IntelDttConfigCodec.StripConflictingEpoProcessorSettings(original, target);
        Assert.AreEqual(4, count);
        Assert.AreEqual(original[1], stripped[1]);
        var modified = JsonNode.Parse(stripped[0])!;
        var desktop = modified["Platform"]!["Desktop"]!["PPMSettings"]!;
        var ac = desktop["AC"]!["P1"]!;
        Assert.IsNull(ac["ProcPower"]!["FrequencyCapAtom"]);
        Assert.IsNull(ac["ProcPower"]!["FrequencyCapCore"]);
        Assert.AreEqual(40, ac["ProcPower"]!["EnergyPerfPreferenceAtom"]!["value"]!.GetValue<int>());
        Assert.AreEqual("preserve-me", ac["ProcPower"]!["EnergyPerfPreferenceAtom"]!["GUID"]!.GetValue<string>());
        Assert.AreEqual(123, ac["OtherSettings"]!["FrequencyCapAtom"]!.GetValue<int>());
        Assert.IsNull(desktop["DC"]!["P6"]!["ProcPower"]!["FrequencyCapCore"]);
        Assert.IsNull(modified["Platform"]!["Mobile"]!["PPMSettings"]!["AC"]!["P2"]!["ProcPower"]!["FrequencyCapAtom"]);
        Assert.IsTrue(IntelDttConfigCodec.ValidateModifiedEpoConfig(
            IntelDttConfigCodec.EncodeSegments(stripped), original.Length, target, out var error), error);
    }

    [TestMethod]
    public void DefaultPolicies_DistinguishAbsentPresentAndUnknown()
    {
        const string apo = """{"Platform":{"Desktop":{"DefaultPolicies":[{"APO":"3BD73919-B7E7-4ACB-BA23-72C39B9BC3BD"}]}}}""";
        const string epo = """{"ApplicableEnvironment":{"PlatformCpuIds":["0xC066"]},"Configuration":{"DefaultPolicies":[{"Policy":"64BA264E-AEDE-E244-8796-95E7D0584890"}]}}""";
        const string splitLegacy = """
            {
              "Platform": {
                "Mobile": { ".cpuid": ["0xB06A"], "DefaultPolicies": [{"EPO":"64BA264E-AEDE-E244-8796-95E7D0584890"}] },
                "Desktop": { ".cpuid": ["0xB067", "0xB06F"], "DefaultPolicies": [{"APO":"3BD73919-B7E7-4ACB-BA23-72C39B9BC3BD"}] }
              }
            }
            """;
        Assert.IsFalse(IntelDttConfigCodec.ReadEpoDefaultPolicy([apo], "0xB067"));
        Assert.IsTrue(IntelDttConfigCodec.ReadEpoDefaultPolicy([epo], "0xC066"));
        Assert.IsFalse(IntelDttConfigCodec.ReadEpoDefaultPolicy([splitLegacy], "0xB067"));
        Assert.IsTrue(IntelDttConfigCodec.ReadEpoDefaultPolicy([splitLegacy], "0xB06A"));
        Assert.IsNull(IntelDttConfigCodec.ReadEpoDefaultPolicy([epo], "0xB067"));
        Assert.IsNull(IntelDttConfigCodec.ReadEpoDefaultPolicy(["{}"], "0xB067"));
    }

    [TestMethod]
    public void LegacyPlatformVariants_RespectDotCpuidSelectionAndBalancedTables()
    {
        const string seg0 = """
            {
              "Version": 4,
              "Platform": {
                "Mobile": {
                  ".cpuid": ["0x906A"],
                  "PPMSettings": { "AC": { "P1": { "ProcPower": { "FrequencyCapCore": { "GUID": "75b0ae3f-bce0-45a7-8c89-c9611c25e101", "value": 0 } } } } }
                }
              }
            }
            """;
        const string seg1 = """
            {
              "Version": 5,
              "Platform": {
                "Mobile": {
                  ".cpuid": ["0xB065"],
                  "PPMSettings": {
                    "AC": { "P1": { "ProcPower": { "FrequencyCapCore": { "GUID": "75b0ae3f-bce0-45a7-8c89-c9611c25e101", "value": 4100 } } } },
                    "DC": { "P1": { "ProcPower": { "FrequencyCapCore": { "GUID": "75b0ae3f-bce0-45a7-8c89-c9611c25e101", "value": 3200 } } } }
                  }
                },
                "Desktop": {
                  ".cpuid": ["0x0C066", "0xC06A"],
                  "Tables": [{
                    "Name": "EPOT",
                    "Rows": [
                      { "PowerSource": { "Value": "AC" }, "Mode": { "Value": "Balanced" }, "DefaultGear": { "Value": 2 } },
                      { "PowerSource": { "Value": "DC" }, "Mode": { "Value": "Balanced" }, "DefaultGear": { "Value": 5 } }
                    ]
                  }],
                  "Gears": {
                    "AC": { "Balanced": { "2": { "BurPPM": "P2" } } },
                    "DC": { "Balanced": { "5": { "BurPPM": "P5" } } }
                  },
                  "PPMSettings": {
                    "AC": {
                      "P1": { "ProcPower": { "FrequencyCapCore": { "GUID": "75b0ae3f-bce0-45a7-8c89-c9611c25e101", "value": 0 } } },
                      "P2": { "ProcPower": {
                        "FrequencyCapCore": { "GUID": "75b0ae3f-bce0-45a7-8c89-c9611c25e101", "value": 5300 },
                        "EnergyPerfPreferenceCore": { "GUID": "36687f9e-e3a5-4dbf-b1dc-15eb381c6864", "value": 33 }
                      } }
                    },
                    "DC": {
                      "P5": { "ProcPower": { "FrequencyCapCore": { "GUID": "75b0ae3f-bce0-45a7-8c89-c9611c25e101", "value": 3900 } } }
                    }
                  }
                }
              }
            }
            """;

        byte[] bytes = IntelDttConfigCodec.EncodeSegments([seg0, seg1]);
        Assert.IsTrue(IntelDttConfigCodec.TryReadOemEpoReferences(bytes, "0xC066", out string? matched, out var refs));
        Assert.AreEqual("0x0C066", matched);
        Assert.AreEqual(5300, refs["FrequencyCapCore"].AcValue);
        Assert.AreEqual(3900, refs["FrequencyCapCore"].DcValue);
        Assert.IsTrue(refs["FrequencyCapCore"].ContainsUnlimited);

        var target = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { "0xC066" };
        var (stripped, count) = IntelDttConfigCodec.StripConflictingEpoProcessorSettings([seg0, seg1], target);
        Assert.AreEqual(3, count);
        Assert.AreEqual(seg0, stripped[0]);
        var modSeg1 = JsonNode.Parse(stripped[1])!;
        Assert.AreEqual(4100, modSeg1["Platform"]!["Mobile"]!["PPMSettings"]!["AC"]!["P1"]!["ProcPower"]!["FrequencyCapCore"]!["value"]!.GetValue<int>());
        Assert.IsNull(modSeg1["Platform"]!["Desktop"]!["PPMSettings"]!["AC"]!["P2"]!["ProcPower"]!["FrequencyCapCore"]);
        Assert.AreEqual(33, modSeg1["Platform"]!["Desktop"]!["PPMSettings"]!["AC"]!["P2"]!["ProcPower"]!["EnergyPerfPreferenceCore"]!["value"]!.GetValue<int>());
        Assert.IsTrue(IntelDttConfigCodec.ValidateModifiedEpoConfig(
            IntelDttConfigCodec.EncodeSegments(stripped), 2, target, out string? error), error);
    }

    [TestMethod]
    public void ServiceLifecycle_ApoOnlyPolicyDoesNotRequireOverride_AndLiveUmdfPolicyTakesPrecedence()
    {
        string root = Path.Combine(Path.GetTempPath(), $"preysense_epo_policy_{Guid.NewGuid():N}");
        string oem = Path.Combine(root, "DriverStore", "dtt_sw.inf_amd64_test", "configuration");
        string external = Path.Combine(root, "DriverData", "epo.config");
        Directory.CreateDirectory(oem);
        try
        {
            File.WriteAllBytes(Path.Combine(oem, "epo.config"), BuildSyntheticEpoConfig(4500, 50));
            File.WriteAllBytes(Path.Combine(oem, "dtt.config"), IntelDttConfigCodec.EncodeSegments(
                ["""{"Configuration":{"DefaultPolicies":[{"APO":"3BD73919-B7E7-4ACB-BA23-72C39B9BC3BD"}]}}"""]));
            var controller = new FakeIntelDttServiceController();
            var service = new IntelEpoOverrideService(external, Path.Combine(root, "DriverStore"),
                () => null, _ => { }, controller);
            Assert.IsFalse(service.ReadConfiguredEpoPolicy());
            Assert.AreEqual(IntelEpoOverrideStatus.NotAvailable, service.GetStatus());
            Assert.IsFalse(service.IsEpoStackRunning());
            Assert.IsFalse(service.Apply().Success);
            Assert.IsFalse(File.Exists(external));
            Assert.AreEqual(0, controller.RestartCount);

            // Platforms like Arrow Lake-HX list DefaultPolicies=[APO] in dtt.config while ACPI loads
            // DptfPolicyEnergyPerformanceOptimizer.dll inside WUDFHost.exe; live UMDF detection must win.
            controller.EpoPolicyLoaded = true;
            Assert.AreEqual(IntelEpoOverrideStatus.Inactive, service.GetStatus());
            Assert.IsTrue(service.IsEpoStackRunning());

            // Live UMDF absence confirms APO-only even when dtt.config is absent or ambiguous.
            controller.EpoPolicyLoaded = false;
            Assert.AreEqual(IntelEpoOverrideStatus.NotAvailable, service.GetStatus());
            Assert.IsFalse(service.IsEpoStackRunning());

            controller.EpoPolicyLoaded = null;
            Directory.CreateDirectory(Path.GetDirectoryName(external)!);
            File.WriteAllBytes(Path.Combine(Path.GetDirectoryName(external)!, "dtt.config"),
                IntelDttConfigCodec.EncodeSegments([ """{"Configuration":{"DefaultPolicies":[{"EPO":"64BA264E-AEDE-E244-8796-95E7D0584890"}]}}""" ]));
            Assert.IsTrue(service.ReadConfiguredEpoPolicy());
            Assert.AreEqual(IntelEpoOverrideStatus.Inactive, service.GetStatus());
            Assert.IsTrue(service.IsEpoStackRunning());
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [TestMethod]
    public void LzmaAlone_UnknownSizeRequiresEndMarkerAndDecodesRepeatedAndMultiKbData()
    {
        // Independently encoded by Python's standard liblzma FORMAT_ALONE.
        byte[] bytes = Convert.FromBase64String(
            "XQAAgAD//////////wAoHIiny98x/C9gkF4XV1d4DqYUshZXHGyrwm4e5jaUYQv2tfptk2InRckJaWLNwcYI1GVHIprxSL5xeN3EGB30TzG+goR5GJUiiExrDxUoND///eNwAA==");
        byte[] expected = System.Text.Encoding.UTF8.GetBytes(string.Concat(Enumerable.Repeat("PreySense EPO legacy config\n", 500)));
        CollectionAssert.AreEqual(expected, LzmaAloneCodec.Decompress(bytes));

        // Multi-KB payload (>4096 byte initial buffer) with lc=2, lp=1, pb=1, dict=4096.
        byte[] multiKb = Convert.FromBase64String("OAAQAAD//////////wAg7/u//qOxXuLXlyzGI7pbjOLqDzkYzOmFLMSwcK/x73PuGP//RogAAA==");
        byte[] expectedMultiKb = System.Text.Encoding.ASCII.GetBytes(new string('A', 5000) + "BCDEF");
        CollectionAssert.AreEqual(expectedMultiKb, LzmaAloneCodec.Decompress(multiKb));

        Assert.HasCount(0, LzmaAloneCodec.Decompress(Convert.FromBase64String("XQAAgAD//////////wCD//v//8AAAAA=")));
        Assert.ThrowsExactly<InvalidDataException>(() => LzmaAloneCodec.Decompress(bytes[..^1]));
        Assert.ThrowsExactly<InvalidDataException>(() => LzmaAloneCodec.Decompress(bytes[..^8]));
        Assert.ThrowsExactly<InvalidDataException>(() => LzmaAloneCodec.Decompress(multiKb[..^1]));

        byte[] invalidNegSize = (byte[])multiKb.Clone();
        invalidNegSize[5] = 0xFE; // outSize = -2
        Assert.ThrowsExactly<InvalidDataException>(() => LzmaAloneCodec.Decompress(invalidNegSize));

        byte[] invalidHugeSize = (byte[])multiKb.Clone();
        BitConverter.TryWriteBytes(invalidHugeSize.AsSpan(5, 8), 32L * 1024 * 1024);
        Assert.ThrowsExactly<InvalidDataException>(() => LzmaAloneCodec.Decompress(invalidHugeSize));
    }

    [TestMethod]
    public void RealDriverStoreEpoConfig_DecodesStripsAndValidatesCleanly()
    {
        var probe = new IntelEpoOverrideService(
            Path.Combine(Path.GetTempPath(), "unused_epo.config"),
            IntelEpoOverrideService.DefaultDriverStoreRoot,
            () => null,
            _ => { },
            new FakeIntelDttServiceController());

        string? oemPath = probe.FindInstalledDriverStoreEpoConfig();
        if (oemPath is null)
            Assert.Inconclusive("Intel DTT DriverStore epo.config is not installed on this machine.");

        byte[] raw = File.ReadAllBytes(oemPath);
        IReadOnlyList<string> segments = IntelDttConfigCodec.DecodeSegments(raw);
        Assert.IsGreaterThan(1, segments.Count);

        var (stripped, strippedCount) = IntelDttConfigCodec.StripConflictingEpoProcessorSettings(segments);
        Assert.IsGreaterThan(0, strippedCount);
        Assert.HasCount(segments.Count, stripped);

        byte[] encoded = IntelDttConfigCodec.EncodeSegments(stripped);
        Assert.IsTrue(
            IntelDttConfigCodec.ValidateModifiedEpoConfig(encoded, segments.Count, null, out string? error),
            error);

        // Verify Segment 0 WindowsOsSettings.Settings and Segment 9 Core Parking / CLMT / SocGear are preserved.
        IReadOnlyList<string> roundTripped = IntelDttConfigCodec.DecodeSegments(encoded);
        JsonNode seg0 = JsonNode.Parse(roundTripped[0])!;
        var osSettings = seg0["CommonConfiguration"]!["WindowsOsSettings"]!["Settings"]!.AsArray();
        Assert.IsGreaterThan(0, osSettings.Count);
        Assert.IsTrue(osSettings.Any(n => n?["Name"]?.GetValue<string>() == "FrequencyCapAtom"));

        JsonNode? arlSeg = roundTripped
            .Select(s => JsonNode.Parse(s)!)
            .FirstOrDefault(n => n["ApplicableEnvironment"]?["PlatformCpuIds"]?.AsArray().Any(c => c?.GetValue<string>() == "0xC066") == true);
        if (arlSeg is not null)
        {
            var p1 = arlSeg["Configuration"]!["PPMSettings"]!["AC"]![0]!["P1"]!.AsObject();
            Assert.IsFalse(p1.ContainsKey("FrequencyCapAtom"));
            Assert.IsFalse(p1.ContainsKey("FrequencyCapCore"));
            Assert.IsTrue(p1.ContainsKey("EnergyPerfPreferenceAtom"));
            Assert.IsTrue(p1.ContainsKey("EnergyPerfPreferenceCore"));
            Assert.IsTrue(p1.ContainsKey("CPMinCoresAtom"));
            Assert.IsTrue(p1.ContainsKey("SoftParkLatency"));
        }
    }

    [TestMethod]
    public void ServiceLifecycle_ApplyIdempotentStaleDetectionAndExternalBackupRestore()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), $"preysense_epo_test_{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempRoot);
        try
        {
            string driverStoreDir = Path.Combine(tempRoot, "DriverStore", "dtt_sw.inf_amd64_test", "configuration");
            Directory.CreateDirectory(driverStoreDir);
            string driverStoreEpo = Path.Combine(driverStoreDir, "epo.config");
            string driverDataEpo = Path.Combine(tempRoot, "DriverData", "Intel", "DTT", "configuration", "epo.config");

            byte[] oemBytes = BuildSyntheticEpoConfig(freqCap: 4500, epp: 50);
            File.WriteAllBytes(driverStoreEpo, oemBytes);

            // Seed a pre-existing external OEM override in DriverData before PreySense runs
            Directory.CreateDirectory(Path.GetDirectoryName(driverDataEpo)!);
            byte[] externalBytes = BuildSyntheticEpoConfig(freqCap: 4800, epp: 30);
            File.WriteAllBytes(driverDataEpo, externalBytes);

            IntelEpoOverrideState? state = null;
            var svcCtrl = new FakeIntelDttServiceController();
            var service = new IntelEpoOverrideService(
                driverDataEpo,
                Path.Combine(tempRoot, "DriverStore"),
                () => state,
                s => state = s,
                svcCtrl);

            Assert.AreEqual(IntelEpoOverrideStatus.Inactive, service.GetStatus());

            // 1. First Apply backs up external override, strips conflicting keys, restarts services once
            var apply1 = service.Apply();
            Assert.IsTrue(apply1.Success, apply1.Message);
            Assert.IsTrue(apply1.Changed);
            Assert.IsTrue(apply1.ServicesRestarted);
            Assert.AreEqual(1, svcCtrl.RestartCount);
            Assert.AreEqual(IntelEpoOverrideStatus.ActiveUpToDate, service.GetStatus());
            Assert.IsNotNull(state);
            Assert.IsTrue(state.HadPreExistingExternalOverride);

            // Verify modified file preserves WindowsOsSettings and CPMinCoresAtom
            IReadOnlyList<string> appliedSegs = IntelDttConfigCodec.DecodeSegments(File.ReadAllBytes(driverDataEpo));
            JsonNode appliedP1 = JsonNode.Parse(appliedSegs[1])!["Configuration"]!["PPMSettings"]!["AC"]![0]!["P1"]!;
            Assert.IsNull(appliedP1["FrequencyCapAtom"]);
            Assert.AreEqual(32, appliedP1["CPMinCoresAtom"]!.GetValue<int>());

            // 2. Idempotent second Apply does nothing and does NOT restart services
            var apply2 = service.Apply();
            Assert.IsTrue(apply2.Success);
            Assert.IsFalse(apply2.Changed);
            Assert.IsFalse(apply2.ServicesRestarted);
            Assert.AreEqual(1, svcCtrl.RestartCount);

            // 3. DriverStore update triggers StaleDriverUpdated detection
            byte[] updatedOemBytes = BuildSyntheticEpoConfig(freqCap: 5000, epp: 40);
            File.WriteAllBytes(driverStoreEpo, updatedOemBytes);
            Assert.AreEqual(IntelEpoOverrideStatus.StaleDriverUpdated, service.GetStatus());

            // Re-applying regenerates from the updated OEM DriverStore config
            var apply3 = service.Apply();
            Assert.IsTrue(apply3.Success, apply3.Message);
            Assert.IsTrue(apply3.Changed);
            Assert.AreEqual(2, svcCtrl.RestartCount);
            Assert.AreEqual(IntelEpoOverrideStatus.ActiveUpToDate, service.GetStatus());
            Assert.IsTrue(state!.HadPreExistingExternalOverride);

            // 4. Service restart failure rolls back DriverData file
            byte[] beforeRollback = File.ReadAllBytes(driverDataEpo);
            File.WriteAllBytes(driverStoreEpo, BuildSyntheticEpoConfig(freqCap: 5100, epp: 25));
            svcCtrl.FailNextRestart = true;
            var failedApply = service.Apply();
            Assert.IsFalse(failedApply.Success);
            Assert.AreEqual(3, svcCtrl.RestartCount);
            CollectionAssert.AreEqual(beforeRollback, File.ReadAllBytes(driverDataEpo));

            // 5. Restore removes PreySense override and restarts services
            svcCtrl.FailNextRestart = true;
            var failedRestore = service.Restore();
            Assert.IsFalse(failedRestore.Success);
            Assert.AreEqual(4, svcCtrl.RestartCount);
            CollectionAssert.AreEqual(beforeRollback, File.ReadAllBytes(driverDataEpo));
            Assert.IsNotNull(state);
            var restore = service.Restore();
            Assert.IsTrue(restore.Success, restore.Message);
            Assert.IsTrue(restore.Changed);
            Assert.IsTrue(restore.ServicesRestarted);
            CollectionAssert.AreEqual(externalBytes, File.ReadAllBytes(driverDataEpo));
            Assert.IsNull(state);
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    }

    [TestMethod]
    public void ServiceLifecycle_RestoresPreExistingExternalOverrideExactBytes()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), $"preysense_epo_ext_{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempRoot);
        try
        {
            string driverStoreDir = Path.Combine(tempRoot, "DriverStore", "dtt_sw.inf_amd64_test", "configuration");
            Directory.CreateDirectory(driverStoreDir);
            File.WriteAllBytes(Path.Combine(driverStoreDir, "epo.config"), BuildSyntheticEpoConfig(freqCap: 4500, epp: 50));

            string driverDataEpo = Path.Combine(tempRoot, "DriverData", "epo.config");
            Directory.CreateDirectory(Path.GetDirectoryName(driverDataEpo)!);
            byte[] externalBytes = BuildSyntheticEpoConfig(freqCap: 4700, epp: 20);
            File.WriteAllBytes(driverDataEpo, externalBytes);

            IntelEpoOverrideState? state = null;
            var svcCtrl = new FakeIntelDttServiceController();
            var service = new IntelEpoOverrideService(
                driverDataEpo,
                Path.Combine(tempRoot, "DriverStore"),
                () => state,
                s => state = s,
                svcCtrl);

            Assert.IsTrue(service.Apply().Success);
            byte[] ownedBytes = File.ReadAllBytes(driverDataEpo);
            Assert.IsFalse(SHA256.HashData(ownedBytes).SequenceEqual(SHA256.HashData(externalBytes)));

            byte[] externalReplacement = BuildSyntheticEpoConfig(freqCap: 4900, epp: 30);
            File.WriteAllBytes(driverDataEpo, externalReplacement);
            Assert.IsFalse(service.Restore().Success);
            CollectionAssert.AreEqual(externalReplacement, File.ReadAllBytes(driverDataEpo));
            Assert.IsNotNull(state);
            File.WriteAllBytes(driverDataEpo, ownedBytes);

            var restore = service.Restore();
            Assert.IsTrue(restore.Success, restore.Message);
            CollectionAssert.AreEqual(externalBytes, File.ReadAllBytes(driverDataEpo));
            Assert.IsNull(state);
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    }

    [TestMethod]
    public void ServiceLifecycle_DurablePreApplyJournal_RecoversFromCrashAndRollback()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), $"preysense_epo_wal_{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempRoot);
        try
        {
            string driverStoreDir = Path.Combine(tempRoot, "DriverStore", "dtt_sw.inf_amd64_test", "configuration");
            Directory.CreateDirectory(driverStoreDir);
            byte[] oemBytes = BuildSyntheticEpoConfig(freqCap: 4500, epp: 50);
            File.WriteAllBytes(Path.Combine(driverStoreDir, "epo.config"), oemBytes);

            string driverDataEpo = Path.Combine(tempRoot, "DriverData", "epo.config");
            IntelEpoOverrideState? state = null;
            var savedHistory = new List<IntelEpoOverrideState?>();
            var svcCtrl = new FakeIntelDttServiceController();
            var service = new IntelEpoOverrideService(
                driverDataEpo,
                Path.Combine(tempRoot, "DriverStore"),
                () => state,
                s =>
                {
                    state = s?.Clone();
                    savedHistory.Add(state);
                },
                svcCtrl);

            // 1. Apply persists PendingApply=true before writing, then PendingApply=false after restart.
            Assert.IsTrue(service.Apply().Success);
            Assert.HasCount(2, savedHistory);
            Assert.IsTrue(savedHistory[0]!.PendingApply);
            Assert.IsFalse(savedHistory[1]!.PendingApply);
            byte[] ownedBytes = File.ReadAllBytes(driverDataEpo);

            // 2. Simulate crash between WriteFileAtomic and PendingApply=false clearing:
            //    state already records HadPreExistingExternalOverride=false and GeneratedOverrideSha256.
            state = savedHistory[0]!.Clone();
            Assert.IsTrue(service.Apply().Success);
            Assert.IsFalse(state!.HadPreExistingExternalOverride);
            Assert.IsFalse(state.PendingApply);

            // 3. Simulate crash between saving PendingApply=true and WriteFileAtomic (file absent on disk):
            //    Restore cleans up pending state without error.
            File.Delete(driverDataEpo);
            state = savedHistory[0]!.Clone();
            var restoreAfterPreWriteCrash = service.Restore();
            Assert.IsTrue(restoreAfterPreWriteCrash.Success);
            Assert.IsNull(state);

            // 4. Restart failure rolls back both DriverData and saved state.
            svcCtrl.ShouldSucceed = false;
            var failedApply = service.Apply();
            Assert.IsFalse(failedApply.Success);
            Assert.IsFalse(File.Exists(driverDataEpo));
            Assert.IsNull(state);
            svcCtrl.ShouldSucceed = true;
            _ = ownedBytes;
        }
        finally
        {
            if (Directory.Exists(tempRoot))
                Directory.Delete(tempRoot, recursive: true);
        }
    }

    private static byte[] BuildSyntheticEpoConfig(int freqCap, int epp)
    {
        string seg0 = """
        {
          "CommonConfiguration": {
            "WindowsOsSettings": {
              "Settings": [
                { "Name": "FrequencyCapAtom", "Guid": "75b0ae3f-bce0-45a7-8c89-c9611c25e100", "Subgroup": "Processor" },
                { "Name": "FrequencyCapCore", "Guid": "75b0ae3f-bce0-45a7-8c89-c9611c25e101", "Subgroup": "Processor" },
                { "Name": "EnergyPerfPreferenceAtom", "Guid": "36687f9e-e3a5-4dbf-b1dc-15eb381c6863", "Subgroup": "Processor" },
                { "Name": "EnergyPerfPreferenceCore", "Guid": "36687f9e-e3a5-4dbf-b1dc-15eb381c6864", "Subgroup": "Processor" },
                { "Name": "CPMinCoresAtom", "Guid": "0cc5b647-c1df-4637-891a-dec35c318583", "Subgroup": "Processor" }
              ]
            }
          }
        }
        """;

        string seg1 = $$"""
        {
          "ApplicableEnvironment": {
            "PlatformCpuIds": ["0xC066"]
          },
          "Configuration": {
            "PPMSettings": {
              "AC": [
                {
                  "P1": {
                    "FrequencyCapAtom": {{freqCap}},
                    "FrequencyCapCore": {{freqCap}},
                    "EnergyPerfPreferenceAtom": {{epp}},
                    "EnergyPerfPreferenceCore": {{epp}},
                    "CPMinCoresAtom": 32
                  }
                }
              ],
              "DC": [
                {
                  "P1": {
                    "FrequencyCapAtom": {{freqCap}},
                    "EnergyPerfPreferenceAtom": {{epp}},
                    "CPMinCoresAtom": 21
                  }
                }
              ]
            },
            "CLMT": { "Enabled": true }
          }
        }
        """;

        return IntelDttConfigCodec.EncodeSegments([seg0, seg1]);
    }

    [TestMethod]
    public void TryReadOemEpoReferences_DistinguishesDynamicRangesFromStaticValues_AndUsesBalancedDefaultGear()
    {
        string seg0 = """
        {
          "CommonConfiguration": {
            "WindowsOsSettings": {
              "Settings": [
                { "Name": "FrequencyCapAtom", "Guid": "75b0ae3f-bce0-45a7-8c89-c9611c25e100", "Subgroup": "Processor" }
              ]
            }
          }
        }
        """;

        string seg1 = """
        {
          "ApplicableEnvironment": { "PlatformCpuIds": ["0xC066", "0xC06A"] },
          "Configuration": {
            "Tables": [
              {
                "Name": "EPOT",
                "Rows": [
                  { "PowerSource": { "Value": "AC" }, "Mode": { "Value": "Balanced" }, "DefaultGear": { "Value": 2 } },
                  { "PowerSource": { "Value": "DC" }, "Mode": { "Value": "Balanced" }, "DefaultGear": { "Value": 5 } }
                ]
              }
            ],
            "Gears": {
              "AC": { "Balanced": { "2": { "BurPPM": "P2" } } },
              "DC": { "Balanced": { "5": { "BurPPM": "P7" } } }
            },
            "PPMSettings": {
              "AC": [
                { "P1": { "FrequencyCapAtom": 0, "FrequencyCapCore": 0, "EnergyPerfPreferenceAtom": 25, "EnergyPerfPreferenceCore": 25 } },
                { "P2": { "FrequencyCapAtom": 5300, "FrequencyCapCore": 5300, "EnergyPerfPreferenceAtom": 33, "EnergyPerfPreferenceCore": 33 } },
                { "P4": { "FrequencyCapAtom": 4700, "FrequencyCapCore": 4700, "EnergyPerfPreferenceAtom": 33, "EnergyPerfPreferenceCore": 33 } }
              ],
              "DC": [
                { "P1": { "FrequencyCapAtom": 0, "FrequencyCapCore": 0, "EnergyPerfPreferenceAtom": 33, "EnergyPerfPreferenceCore": 33 } },
                { "P7": { "FrequencyCapAtom": 3500, "FrequencyCapCore": 3500, "EnergyPerfPreferenceAtom": 52, "EnergyPerfPreferenceCore": 52 } }
              ]
            }
          }
        }
        """;

        byte[] epoBytes = IntelDttConfigCodec.EncodeSegments([seg0, seg1]);
        Assert.IsTrue(IntelDttConfigCodec.TryReadOemEpoReferences(epoBytes, "0xC066", out string? matched, out var refs));
        Assert.AreEqual("0xC066", matched);

        var freqCore = refs["FrequencyCapCore"];
        Assert.IsTrue(freqCore.IsDynamic);
        Assert.IsTrue(freqCore.ContainsUnlimited);
        Assert.AreEqual(5300, freqCore.AcValue);
        Assert.AreEqual(3500, freqCore.DcValue);
        Assert.AreEqual(4700, freqCore.AcMin);
        Assert.AreEqual(5300, freqCore.AcMax);

        Assert.IsFalse(refs.ContainsKey("EnergyPerfPreferenceCore"));

        // Static config (single P1 entry across AC and DC with identical values) reports IsDynamic = false.
        byte[] staticBytes = BuildSyntheticEpoConfig(freqCap: 4800, epp: 30);
        Assert.IsTrue(IntelDttConfigCodec.TryReadOemEpoReferences(staticBytes, "0xC066", out _, out var staticRefs));
        Assert.IsFalse(staticRefs["FrequencyCapAtom"].IsDynamic);
        Assert.AreEqual(4800, staticRefs["FrequencyCapAtom"].AcValue);
        Assert.IsFalse(staticRefs.ContainsKey("EnergyPerfPreferenceAtom"));
    }

    [TestMethod]
    public void RealDriverStoreEpoConfig_ReadsMatchedPlatformReferences()
    {
        var probe = new IntelEpoOverrideService(
            Path.Combine(Path.GetTempPath(), "unused_epo.config"),
            IntelEpoOverrideService.DefaultDriverStoreRoot,
            () => null,
            _ => { },
            new FakeIntelDttServiceController());

        string? oemPath = probe.FindInstalledDriverStoreEpoConfig();
        if (oemPath is null)
            Assert.Inconclusive("Intel DTT DriverStore epo.config is not installed on this machine.");

        var refs = probe.ReadOemEpoReferences(out string? detected, out string? matched, cpuIdOverride: "0xC066");
        Assert.AreEqual("0xC066", detected);
        Assert.AreEqual("0xC066", matched);
        Assert.IsTrue(refs.ContainsKey("FrequencyCapCore"));
        Assert.IsTrue(refs["FrequencyCapCore"].IsDynamic);
        Assert.IsTrue(refs["FrequencyCapCore"].ContainsUnlimited);
        Assert.AreEqual(5300, refs["FrequencyCapCore"].AcValue);
        Assert.IsFalse(refs.ContainsKey("EnergyPerfPreferenceCore"));
    }
}
