using System.Reflection;
using System.Runtime.CompilerServices;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;

namespace PreySense.Tests;

[TestClass]
public class CpuBoostTuningSwitchTests
{
    [TestMethod]
    [DataRow(true, true, 0)]
    [DataRow(true, false, 0)]
    [DataRow(false, true, 0)]
    [DataRow(true, true, 4)]
    [DataRow(true, false, 6)]
    public async Task SaveBoostIndependentlyOfEveryOtherApplySwitch(bool enabled, bool active, int boost)
    {
        string folder = Path.Combine(Path.GetTempPath(), "PreySenseBoost-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(folder);
        try
        {
            var store = new ConfigurationService(Path.Combine(folder, "preysense.json"));
            store.Update(config => { config.Tuning.Turbo.CpuBoostMode = 1; config.Tuning.Turbo.CpuBoost = true; });
            var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
            void Set(string field, object value) => typeof(MainViewModel)
                .GetField(field, BindingFlags.Instance | BindingFlags.NonPublic)!.SetValue(vm, value);
            var hardware = new MockHardwareService();
            hardware.SetPowerMode(active ? (byte)5 : (byte)1);
            Set("_hw", hardware);
            Set("_modeSwitchGate", new SemaphoreSlim(1, 1));
            Set("_modeSwitchLock", new object());
            Set("_isHardwareTuningEnabled", true);
            vm.TuningConfigurationStore = store;
            vm.SetCpuBoostForModeIndex(4, boost);
            int writes = 0;
            vm.CpuBoostWriter = value => { writes++; Assert.AreEqual(boost, value); return true; };
            vm.DriverTuningExecutor = _ => throw new AssertFailedException("Boost-only save must skip CPU/GPU driver writes.");
            Assert.IsTrue(await vm.ApplyTuningProfileAsync(5, 0, 0, 0, persist: true,
                applyCpuLimits: false, applyCpuBoost: enabled), vm.DiagnosticMessage);
            var saved = new ConfigurationService(Path.Combine(folder, "preysense.json")).GetCurrent().Tuning.Turbo;
            Assert.AreEqual(enabled, saved.ApplyCpuBoost);
            Assert.AreEqual(enabled ? boost : 1, saved.CpuBoostMode);
            Assert.AreEqual(!enabled || boost > 0, saved.CpuBoost);
            Assert.AreEqual(enabled && active ? 1 : 0, writes);
            Assert.IsFalse(saved.ApplyCpuLimits);
            Assert.AreEqual(active ? (byte)5 : (byte)1, hardware.CurrentPowerMode);
        }
        finally { Directory.Delete(folder, true); }
    }

    [TestMethod]
    [DataRow(0)] [DataRow(1)] [DataRow(2)] [DataRow(3)] [DataRow(4)] [DataRow(5)] [DataRow(6)]
    public void ModeBoostRequiresPerModeSwitch(int boost)
    {
        var cfg = new PreySenseConfig();
        foreach (var profile in new[] { cfg.Tuning.Eco, cfg.Tuning.Quiet, cfg.Tuning.Balanced, cfg.Tuning.Performance, cfg.Tuning.Turbo })
            profile.ApplyCpuBoost = true;
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        vm.TuningConfigurationReader = () => cfg;
        int writes = 0;
        vm.CpuBoostWriter = value => { writes++; Assert.AreEqual(boost, value); return true; };
        for (int index = 0; index < 5; index++)
        {
            vm.SetCpuBoostForModeIndex(index, boost);
            byte mode = MainViewModel.ModeIndexToByte(index);
            Assert.IsTrue(vm.ApplyCpuBoostForMode(mode));
            Assert.IsTrue(vm.ApplyCpuBoostForMode(mode), "Matching policy values must still be written.");
        }
        Assert.AreEqual(10, writes);
        cfg.Tuning.Turbo.ApplyCpuBoost = false;
        Assert.IsTrue(vm.ApplyCpuBoostForMode(5));
        Assert.AreEqual(10, writes, "Per-mode off switch skips boost write.");
    }

    [TestMethod]
    public void BoostControlsLiveInModeSettingsWithoutGlobalVisibilityToggles()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PreySense.slnx"))) root = root.Parent;
        Assert.IsNotNull(root);
        string settings = File.ReadAllText(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "TuningSettingsWindow.xaml"));
        string modes = File.ReadAllText(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "ModeSettingsWindow.xaml"));
        Assert.DoesNotContain("EnableCpuBoostTuningControl", settings);
        Assert.DoesNotContain("EnableCpuPowerLimitControl", settings);
        Assert.DoesNotContain("EnableGpuPowerLimitControl", settings);
        Assert.Contains("SwitchApplyCpuBoost", modes);
        Assert.Contains("DropdownCpuBoost", modes);
    }

}
