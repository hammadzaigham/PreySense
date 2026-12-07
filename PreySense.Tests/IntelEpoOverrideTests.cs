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
        public int RestartCount { get; private set; }

        public bool IsAnyServiceInstalled() => Installed;

        public bool RestartRunningServices(out string? error)
        {
            if (!ShouldSucceed)
            {
                error = "Simulated service restart failure.";
                return false;
            }

            RestartCount++;
            error = null;
            return true;
        }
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
        Assert.AreEqual(segments.Count, stripped.Count);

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
            Assert.IsFalse(p1.ContainsKey("EnergyPerfPreferenceAtom"));
            Assert.IsFalse(p1.ContainsKey("EnergyPerfPreferenceCore"));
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
            Assert.IsFalse(state!.HadPreExistingExternalOverride);

            // 4. Service restart failure rolls back DriverData file
            byte[] beforeRollback = File.ReadAllBytes(driverDataEpo);
            File.WriteAllBytes(driverStoreEpo, BuildSyntheticEpoConfig(freqCap: 5100, epp: 25));
            svcCtrl.ShouldSucceed = false;
            var failedApply = service.Apply();
            Assert.IsFalse(failedApply.Success);
            CollectionAssert.AreEqual(beforeRollback, File.ReadAllBytes(driverDataEpo));

            // 5. Restore removes PreySense override and restarts services
            svcCtrl.ShouldSucceed = true;
            var restore = service.Restore();
            Assert.IsTrue(restore.Success, restore.Message);
            Assert.IsTrue(restore.Changed);
            Assert.IsTrue(restore.ServicesRestarted);
            Assert.IsFalse(File.Exists(driverDataEpo));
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
            Assert.IsFalse(SHA256.HashData(File.ReadAllBytes(driverDataEpo)).SequenceEqual(SHA256.HashData(externalBytes)));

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
}
