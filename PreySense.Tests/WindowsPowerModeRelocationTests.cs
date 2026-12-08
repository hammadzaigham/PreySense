using System.IO;
using System.Linq;
using System.Xml.Linq;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class WindowsPowerModeRelocationTests
{
    private static DirectoryInfo SolutionRoot()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PreySense.slnx")))
            root = root.Parent;
        Assert.IsNotNull(root);
        return root;
    }

    [TestMethod]
    public void ConfigurationService_MigratesLegacyUnchangedToDisabledWithModeDefault()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), $"preysense-wpm-{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempDir);
        string configPath = Path.Combine(tempDir, "preysense.json");
        try
        {
            var legacy = new PreySenseConfig { SchemaVersion = PreySenseConfig.CurrentSchemaVersion };
            legacy.Tuning.Quiet.WindowsPowerMode = WindowsPowerMode.Unchanged;
            legacy.Tuning.Eco.WindowsPowerMode = WindowsPowerMode.Unchanged;
            legacy.Tuning.Balanced.WindowsPowerMode = WindowsPowerMode.Unchanged;
            legacy.Tuning.Performance.WindowsPowerMode = WindowsPowerMode.Unchanged;
            legacy.Tuning.Turbo.WindowsPowerMode = WindowsPowerMode.Unchanged;

            string json = System.Text.Json.JsonSerializer.Serialize(legacy);
            File.WriteAllText(configPath, json);

            var service = new ConfigurationService(configPath);
            var loaded = service.GetCurrent();

            Assert.IsFalse(loaded.Tuning.Quiet.ApplyWindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Efficiency, loaded.Tuning.Quiet.WindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Unchanged, WindowsPowerPolicy.Resolve(loaded.Tuning, 0x00));

            Assert.IsFalse(loaded.Tuning.Eco.ApplyWindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Efficiency, loaded.Tuning.Eco.WindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Unchanged, WindowsPowerPolicy.Resolve(loaded.Tuning, 0x06));

            Assert.IsFalse(loaded.Tuning.Balanced.ApplyWindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Balanced, loaded.Tuning.Balanced.WindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Unchanged, WindowsPowerPolicy.Resolve(loaded.Tuning, 0x01));

            Assert.IsFalse(loaded.Tuning.Performance.ApplyWindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Performance, loaded.Tuning.Performance.WindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Unchanged, WindowsPowerPolicy.Resolve(loaded.Tuning, 0x04));

            Assert.IsFalse(loaded.Tuning.Turbo.ApplyWindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Performance, loaded.Tuning.Turbo.WindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Unchanged, WindowsPowerPolicy.Resolve(loaded.Tuning, 0x05));
        }
        finally
        {
            if (Directory.Exists(tempDir))
                Directory.Delete(tempDir, recursive: true);
        }
    }

    [TestMethod]
    [DoNotParallelize]
    public void WindowsPowerModeService_ApplyForMode_NoOpsWhenDisabled()
    {
        var config = ConfigurationService.Instance.GetCurrent();
        bool originalApply = config.Tuning.Balanced.ApplyWindowsPowerMode;
        try
        {
            ConfigurationService.Instance.Update(cfg => cfg.Tuning.Balanced.ApplyWindowsPowerMode = false);
            Assert.IsTrue(WindowsPowerModeService.ApplyForMode(0x01, PowerSourceKind.Unknown));
        }
        finally
        {
            ConfigurationService.Instance.Update(cfg => cfg.Tuning.Balanced.ApplyWindowsPowerMode = originalApply);
        }
    }

    [TestMethod]
    public void XamlRelocation_RemovesSettingsRowsAndAddsCollapsibleTuningSection()
    {
        var root = SolutionRoot();
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";

        var settingsDoc = XDocument.Load(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "SettingsWindow.xaml"));
        foreach (string removed in new[] { "PowerModeEco", "PowerModeQuiet", "PowerModeBalanced", "PowerModePerformance", "PowerModeTurbo" })
        {
            Assert.IsFalse(settingsDoc.Descendants().Any(e => (string?)e.Attribute(x + "Name") == removed),
                $"SettingsWindow.xaml should no longer contain {removed}.");
        }

        var tuningDoc = XDocument.Load(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "ModeSettingsWindow.xaml"));
        var panel = tuningDoc.Descendants().Single(e => (string?)e.Attribute(x + "Name") == "WindowsPowerModePanel");
        string? vis = (string?)panel.Attribute("Visibility");
        Assert.IsNotNull(vis);
        Assert.Contains("ElementName=SwitchApplyWindowsPowerMode", vis);
        Assert.Contains("BoolToVis", vis);

        Assert.IsTrue(tuningDoc.Descendants().Any(e => (string?)e.Attribute(x + "Name") == "DropdownWindowsPowerMode"));
    }

    [TestMethod]
    public void TuningEditorMode_PreservesSavedWindowsPowerModeAndApplyToggle()
    {
        var config = new PreySenseConfig();
        config.Tuning.Turbo.ApplyWindowsPowerMode = false;
        config.Tuning.Turbo.WindowsPowerMode = WindowsPowerMode.Balanced;

        var vm = (PreySense.Frontend.ViewModels.MainViewModel)System.Runtime.CompilerServices.RuntimeHelpers
            .GetUninitializedObject(typeof(PreySense.Frontend.ViewModels.MainViewModel));
        vm.TuningConfigurationReader = () => config;

        var draft = vm.TuningEditorMode(4); // Turbo
        Assert.IsFalse(draft.ApplyWindowsPowerMode);
        Assert.AreEqual(WindowsPowerMode.Balanced, draft.WindowsPowerMode);
    }
}
