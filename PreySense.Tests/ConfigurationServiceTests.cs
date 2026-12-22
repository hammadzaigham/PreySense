using System;
using System.IO;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Configuration;

namespace PreySense.Tests
{
    [TestClass]
    public class ConfigurationServiceTests
    {
        [TestMethod]
        public void UnreadableProtectedCredentialSurvivesUnrelatedUpdate()
        {
            string dir = System.IO.Directory.CreateTempSubdirectory().FullName;
            try
            {
                using var store = new ConfigurationService(System.IO.Path.Combine(dir, "preysense.json"));
                const string invalidCiphertext = "cHJvdGVjdGVk";
                store.Update(c => c.Games.SteamGridDbApiKeyProtected = invalidCiphertext);
                Assert.IsNull(store.GetCurrent().Games.SteamGridDbApiKey);
                store.Update(c => c.General.DebugLogging = !c.General.DebugLogging);
                Assert.AreEqual(invalidCiphertext, store.Reload().Games.SteamGridDbApiKeyProtected);
                store.SetSteamGridDbApiKey(null);
                Assert.IsNull(store.Reload().Games.SteamGridDbApiKeyProtected);
            }
            finally { System.IO.Directory.Delete(dir, recursive: true); }
        }

        private string _testDir = null!;
        private string _testConfigPath = null!;

        [TestInitialize]
        public void Setup()
        {
            _testDir = Path.Combine(Path.GetTempPath(), "PreySenseConfigTests_" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(_testDir);
            _testConfigPath = Path.Combine(_testDir, ConfigurationService.ConfigFileName);
        }

        [TestCleanup]
        public void Cleanup()
        {
            try
            {
                if (Directory.Exists(_testDir))
                {
                    Directory.Delete(_testDir, true);
                }
            }
            catch { }
        }

        [TestMethod]
        public void SeparatePortableFoldersKeepGameFanOverridesIsolated()
        {
            var experimentalDirectory = Path.Combine(_testDir, "experimental");
            Directory.CreateDirectory(experimentalDirectory);
            var experimentalConfig = Path.Combine(experimentalDirectory, ConfigurationService.ConfigFileName);
            using var stable = new ConfigurationService(_testConfigPath);
            using var experimental = new ConfigurationService(experimentalConfig);
            var stableConfig = stable.GetCurrent();
            stableConfig.Games.Profiles.Add(new()
            {
                DisplayName = "Stable game",
                ExecutablePath = @"C:\Games\Stable\game.exe",
                ApplyFanOverride = true,
                FanMode = Mode.FanControlMode.Custom,
            });
            stable.Save(stableConfig);
            var original = File.ReadAllBytes(_testConfigPath);

            var experimentalConfigDraft = experimental.GetCurrent();
            Assert.HasCount(0, experimentalConfigDraft.Games.Profiles);
            experimentalConfigDraft.Games.Profiles.Add(new()
            {
                DisplayName = "Experimental game",
                ExecutablePath = @"C:\Games\Experimental\game.exe",
                ApplyFanOverride = true,
                FanMode = Mode.FanControlMode.Max,
            });
            experimental.Save(experimentalConfigDraft);

            CollectionAssert.AreEqual(original, File.ReadAllBytes(_testConfigPath));
            Assert.AreEqual(Mode.FanControlMode.Custom, stable.Reload().Games.Profiles.Single().FanMode);
            Assert.AreEqual(Mode.FanControlMode.Max, experimental.Reload().Games.Profiles.Single().FanMode);
        }

        [TestMethod]
        public void RemovedOverlayMetrics_AreClearedWithoutLegacyRemap()
        {
            var service = new ConfigurationService(_testConfigPath);
            service.Update(cfg => cfg.Overlay.Slots = new()
            {
                new() { CpuMetric = "P-Core Usage", GpuMetric = "Effective Clock" },
                new() { CpuMetric = "E-Core", GpuMetric = "Active Clock" },
                new() { CpuMetric = "Effective Clock", GpuMetric = "Clock" },
                new() { CpuMetric = "PL1", GpuMetric = "Power Limit" }
            });
            var slots = service.Reload().Overlay.Slots;
            // Unknown / retired names clear; no Active Clock or PL1 remap.
            Assert.AreEqual("None", slots[0].CpuMetric);
            Assert.AreEqual("None", slots[0].GpuMetric);
            Assert.AreEqual("None", slots[1].CpuMetric);
            Assert.AreEqual("None", slots[1].GpuMetric);
            Assert.AreEqual("Effective Clock", slots[2].CpuMetric);
            Assert.AreEqual("Clock", slots[2].GpuMetric);
            // PL1 clears; remaining GPU Power Limit completes the known couple.
            Assert.AreEqual("Power Limit", slots[3].CpuMetric);
            Assert.AreEqual("Power Limit", slots[3].GpuMetric);
        }

        [TestMethod]
        public void LoadOrInitialize_WhenFileDoesNotExist_ReturnsDocumentedDefaults()
        {
            var service = new ConfigurationService(_testConfigPath);
            var config = service.GetCurrent();

            Assert.IsNotNull(config);
            Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, config.SchemaVersion);
            Assert.AreEqual("en-US", config.General.Language);
            Assert.AreEqual(ApplicationTheme.Graphite, config.General.Theme);
            Assert.IsNull(config.Tuning.Quiet.CpuPl1Watts);
            Assert.IsNull(config.Tuning.Quiet.CpuPl2Watts);
            Assert.IsNull(config.Tuning.Turbo.CpuPl1Watts);
            Assert.IsNull(config.Tuning.Turbo.GpuWatts);
            Assert.IsNotNull(config.Overlay.Slots);
            Assert.IsNotEmpty(config.Overlay.Slots);
            Assert.IsFalse(File.Exists(_testConfigPath), "Loading defaults without save should not write to disk yet");
        }

        [TestMethod]
        public void Save_AtomicallyPersistsJson_AndRoundTripsCleanly()
        {
            var service = new ConfigurationService(_testConfigPath);
            var config = service.GetCurrent();

            config.General.Language = "fr-FR";
            config.General.Theme = ApplicationTheme.Light;
            config.Tuning.Balanced.CpuPl1Watts = 60;
            config.Tuning.Balanced.CpuPl2Watts = 85;
            config.Tuning.GpuBasePowerWatts = 115;
            config.Overlay.ScalePercent = 125;
            config.Overlay.PositionHorizontal = "Right";

            service.Save(config);

            Assert.IsTrue(File.Exists(_testConfigPath), "File must exist after save");

            // Verify a separate service instance reading the file gets exact values
            var roundTripService = new ConfigurationService(_testConfigPath);
            var loaded = roundTripService.GetCurrent();

            Assert.AreEqual("fr-FR", loaded.General.Language);
            Assert.AreEqual(ApplicationTheme.Light, loaded.General.Theme);
            Assert.AreEqual(60, loaded.Tuning.Balanced.CpuPl1Watts);
            Assert.AreEqual(85, loaded.Tuning.Balanced.CpuPl2Watts);
            Assert.AreEqual(115, loaded.Tuning.GpuBasePowerWatts);
            Assert.AreEqual(125, loaded.Overlay.ScalePercent);
            Assert.AreEqual("Right", loaded.Overlay.PositionHorizontal);
        }

        [TestMethod]
        public void Update_MutatesSpecificSection_AndPreservesUnrelatedSections()
        {
            var service = new ConfigurationService(_testConfigPath);
            var initial = service.GetCurrent();
            initial.General.Language = "es-ES";
            initial.Lighting.Keyboard.SelectedColorHex = "#FF00AA";
            service.Save(initial);

            // Update only Overlay settings
            service.Update(cfg =>
            {
                cfg.Overlay.Enabled = true;
                cfg.Overlay.BackgroundAlphaPercent = 80;
            });

            var reloaded = service.Reload();

            // Overlay updated
            Assert.IsTrue(reloaded.Overlay.Enabled);
            Assert.AreEqual(80, reloaded.Overlay.BackgroundAlphaPercent);

            // Unrelated sections untouched
            Assert.AreEqual("es-ES", reloaded.General.Language);
            Assert.AreEqual("#FF00AA", reloaded.Lighting.Keyboard.SelectedColorHex);
            Assert.IsNull(reloaded.Tuning.Balanced.CpuPl1Watts);
        }

        [TestMethod]
        public void Validate_RejectsOutOfRangeValues_WithClearErrors()
        {
            var service = new ConfigurationService(_testConfigPath);
            var config = service.GetCurrent();

            // PL1 out of range
            config.Tuning.Performance.CpuPl1Watts = 500;
            bool caughtPl1 = false;
            try
            {
                service.Save(config);
            }
            catch (ArgumentOutOfRangeException ex)
            {
                caughtPl1 = true;
                Assert.Contains("PL1 for Performance must be between 5W and 250W", ex.Message, ex.Message);
            }
            Assert.IsTrue(caughtPl1, "Expected ArgumentOutOfRangeException for PL1 > 250W");

            config.Tuning.Performance.CpuPl1Watts = 70;

            // Reset and test invalid power mode
            config.Session.ActivePowerMode = 99;
            bool caughtMode = false;
            try
            {
                service.Save(config);
            }
            catch (ArgumentOutOfRangeException ex)
            {
                caughtMode = true;
                Assert.Contains("ActivePowerMode must be 0, 1, 4, 5, or 6", ex.Message, ex.Message);
            }
            Assert.IsTrue(caughtMode, "Expected ArgumentOutOfRangeException for invalid power mode");
        }

        [TestMethod]
        public void Reload_OnMalformedJson_ThrowsClearInvalidOperationException()
        {
            File.WriteAllText(_testConfigPath, "{ \"General\": { \"Language\": \"en-US\" incomplete-json");

            bool caught = false;
            try
            {
                _ = new ConfigurationService(_testConfigPath);
            }
            catch (InvalidOperationException ex)
            {
                caught = true;
                Assert.Contains("Failed to load configuration file", ex.Message, ex.Message);
            }
            Assert.IsTrue(caught, "Expected InvalidOperationException for malformed JSON");
        }

        [TestMethod]
        public void MissingFields_ReceiveDocumentedDefaults()
        {
            // Minimal valid JSON containing only SchemaVersion and General
            string minimalJson = @"{
                ""SchemaVersion"": 4,
                ""General"": {
                    ""Language"": ""zh-CN""
                }
            }";
            File.WriteAllText(_testConfigPath, minimalJson);

            var service = new ConfigurationService(_testConfigPath);
            var config = service.GetCurrent();

            Assert.AreEqual("zh-CN", config.General.Language);
            Assert.IsNotNull(config.Tuning);
            Assert.IsNull(config.Tuning.Quiet.CpuPl1Watts);
            Assert.IsNotNull(config.Overlay);
            Assert.IsNotNull(config.Overlay.Slots);
            Assert.IsNotEmpty(config.Overlay.Slots);
            Assert.AreEqual("Usage", config.Overlay.Slots[0].CpuMetric);
        }

        [TestMethod]
        public void ResetToDefaults_PersistsDefaultValues()
        {
            var service = new ConfigurationService(_testConfigPath);
            service.Update(c =>
            {
                c.General.Language = "fr-FR";
                c.Tuning.Turbo.CpuPl1Watts = 120;
            });

            Assert.AreEqual(120, service.GetCurrent().Tuning.Turbo.CpuPl1Watts);

            var reset = service.ResetToDefaults();
            Assert.AreEqual("en-US", reset.General.Language);
            Assert.IsNull(reset.Tuning.Turbo.CpuPl1Watts);

            var reloaded = new ConfigurationService(_testConfigPath).GetCurrent();
            Assert.AreEqual("en-US", reloaded.General.Language);
            Assert.IsNull(reloaded.Tuning.Turbo.CpuPl1Watts);
        }
        [TestMethod]
        public void IdenticalSaveAndUpdate_DoNotRewriteTheFile()
        {
            var service = new ConfigurationService(_testConfigPath);
            service.Save(service.GetCurrent());
            var marker = new DateTime(2001, 2, 3, 4, 5, 6, DateTimeKind.Utc);
            File.SetLastWriteTimeUtc(_testConfigPath, marker);
            service.Save(service.GetCurrent());
            service.Update(config => config.General.Language = config.General.Language);
            Assert.AreEqual(marker, File.GetLastWriteTimeUtc(_testConfigPath));
            Assert.HasCount(1, Directory.GetFiles(_testDir));
        }

        [TestMethod]
        public void SaveStillOwnsItsSnapshotAndChangedUpdatesPersist()
        {
            var service = new ConfigurationService(_testConfigPath);
            var supplied = service.GetCurrent();
            supplied.General.Language = "fr-FR";
            service.Save(supplied);
            supplied.General.Language = "hi-IN";
            Assert.AreEqual("fr-FR", service.GetCurrent().General.Language);
            PreySenseConfig? retainedDraft = null;
            service.Update(config =>
            {
                retainedDraft = config;
                config.General.Language = "es-ES";
            });
            retainedDraft!.General.Language = "zh-CN";
            Assert.AreEqual("es-ES", service.GetCurrent().General.Language);
            Assert.AreEqual("es-ES", service.Reload().General.Language);
        }

        [TestMethod]
        public void FailedSaveDoesNotSuppressTheNextValidSave()
        {
            var service = new ConfigurationService(_testConfigPath);
            service.Save(service.GetCurrent());
            string original = File.ReadAllText(_testConfigPath);
            Assert.Throws<ArgumentOutOfRangeException>(() => service.Update(config => config.Overlay.ScalePercent = 999));
            Assert.AreEqual(original, File.ReadAllText(_testConfigPath));
            service.Update(config => config.Overlay.ScalePercent = 125);
            Assert.AreEqual(125, service.Reload().Overlay.ScalePercent);
        }

        [TestMethod]
        public void IdenticalSaveRecreatesADeletedFileAndReloadRefreshesTheCache()
        {
            var service = new ConfigurationService(_testConfigPath);
            service.Save(service.GetCurrent());
            File.Delete(_testConfigPath);
            service.Save(service.GetCurrent());
            Assert.IsTrue(File.Exists(_testConfigPath));
            var other = new ConfigurationService(_testConfigPath);
            other.Update(config => config.General.Language = "fr-FR");
            service.Reload();
            var marker = new DateTime(2001, 2, 3, 4, 5, 6, DateTimeKind.Utc);
            File.SetLastWriteTimeUtc(_testConfigPath, marker);
            service.Save(service.GetCurrent());
            Assert.AreEqual(marker, File.GetLastWriteTimeUtc(_testConfigPath));
            Assert.AreEqual("fr-FR", service.GetCurrent().General.Language);
        }
        [TestMethod]
        public void IdenticalSaveStillRestoresDesiredStateAfterAnExternalEdit()
        {
            var service = new ConfigurationService(_testConfigPath);
            service.Save(service.GetCurrent());
            var external = new ConfigurationService(_testConfigPath);
            external.Update(config => config.General.Language = "fr-FR");
            Assert.AreEqual("fr-FR", external.Reload().General.Language);
            service.Save(service.GetCurrent());
            Assert.AreEqual("en-US", service.Reload().General.Language);
        }

        [TestMethod]
        public void ReloadKeepsRevisionStrictlyIncreasing()
        {
            var service = new ConfigurationService(_testConfigPath);
            service.Update(config => config.Overlay.ScalePercent = 110);
            service.Update(config => config.Overlay.ScalePercent = 120);
            long beforeReload = service.Revision;

            service.Reload();

            Assert.IsGreaterThan(beforeReload, service.Revision, "Reload must advance Revision monotonically rather than resetting to 1.");
        }
    }
}
