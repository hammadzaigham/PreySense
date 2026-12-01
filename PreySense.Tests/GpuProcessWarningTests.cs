using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;

namespace PreySense.Tests;

[TestClass]
public sealed class GpuProcessWarningTests
{
    [TestMethod]
    public void ResolveFriendlyApplicationName_PrefersMetadataAndStripsRawPaths()
    {
        Assert.AreEqual(
            "Blender",
            MainViewModel.ResolveFriendlyApplicationName("Blender", "Blender 4.2", @"C:\Program Files\Blender\blender.exe"));

        Assert.AreEqual(
            "Google Chrome",
            MainViewModel.ResolveFriendlyApplicationName("  ", "Google Chrome", @"C:\Program Files\Google\Chrome\Application\chrome.exe"));

        Assert.AreEqual(
            "Cyberpunk2077",
            MainViewModel.ResolveFriendlyApplicationName(null, null, @"C:\Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe"));

        Assert.AreEqual(
            "obs64",
            MainViewModel.ResolveFriendlyApplicationName(null, null, "obs64.exe"));
    }

    [TestMethod]
    public void DetectActiveNvidiaGpuProcessesCore_DeduplicatesAndFiltersSystemAndSelfProcesses()
    {
        var candidates = new List<MainViewModel.GpuProcessCandidate>
        {
            new(100, 1, "PreySense", "PreySense", "PreySense", @"C:\Apps\PreySense.exe"),
            new(101, 0, "nvcontainer", "NVIDIA Container", "NVIDIA Container", @"C:\Windows\System32\nvcontainer.exe"),
            new(102, 1, "dwm", "Desktop Window Manager", "Windows", @"C:\Windows\System32\dwm.exe"),
            new(201, 1, "chrome", "Google Chrome", "Google Chrome", @"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            new(202, 1, "chrome", "google chrome", "Google Chrome", @"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            new(203, 1, "blender", null, null, @"C:\Program Files\Blender\blender.exe")
        };

        var snapshot = MainViewModel.DetectActiveNvidiaGpuProcessesCore(
            readDisplayPowerState: () => 1,
            queryActiveProcesses: () => candidates,
            currentProcessId: 100);

        Assert.IsTrue(snapshot.IsAvailable);
        CollectionAssert.AreEqual(new[] { "Google Chrome", "blender" }, snapshot.Applications.ToArray());
    }

    [TestMethod]
    public void DetectActiveNvidiaGpuProcessesCore_DoesNotWakeSleepingDgpu()
    {
        bool queriedNvapi = false;

        var asleepSnapshot = MainViewModel.DetectActiveNvidiaGpuProcessesCore(
            readDisplayPowerState: () => 4,
            queryActiveProcesses: () =>
            {
                queriedNvapi = true;
                return Array.Empty<MainViewModel.GpuProcessCandidate>();
            });

        Assert.IsFalse(queriedNvapi, "NVAPI must not be queried when the dGPU is asleep (D3Cold).");
        Assert.IsTrue(asleepSnapshot.IsAvailable);
        Assert.IsEmpty(asleepSnapshot.Applications);

        var unavailableSnapshot = MainViewModel.DetectActiveNvidiaGpuProcessesCore(
            readDisplayPowerState: () => null,
            queryActiveProcesses: () =>
            {
                queriedNvapi = true;
                return Array.Empty<MainViewModel.GpuProcessCandidate>();
            });

        Assert.IsFalse(queriedNvapi, "NVAPI must not be queried when dGPU power state is unreadable.");
        Assert.IsFalse(unavailableSnapshot.IsAvailable);
        Assert.IsEmpty(unavailableSnapshot.Applications);
    }

    private sealed class IgpuReadyMockHardwareService : MockHardwareService, IHardwareService
    {
        bool? IHardwareService.ReadNvidiaDisplayDisabled() => false;
    }

    [TestMethod]
    public async Task ApplyIgpuOnlyAsync_FormatsConfirmationForDetectedEmptyAndUnavailableStates()
    {
        var hw = new IgpuReadyMockHardwareService();
        using var vm = new MainViewModel(hw);
        await vm.RefreshGpuCapabilitiesAsync();

        MainViewModel.GpuChangeConfirmationRequest? captured = null;
        vm.GpuChangeRequestConfirmer = req =>
        {
            captured = req;
            return false;
        };

        // 1. Detected active applications
        vm.GpuProcessDetector = () => new MainViewModel.GpuProcessSnapshot(true, new[] { "Blender", "Google Chrome" });
        await vm.SetGpuMuxModeAsync("igpu");

        Assert.IsNotNull(captured);
        Assert.IsTrue(captured.IsProcessDetectionAvailable);
        Assert.Contains("Switching to iGPU Only disables the NVIDIA GPU", captured.Message);
        Assert.Contains("Select Auto to re-enable it", captured.Message);
        CollectionAssert.AreEqual(new[] { "Blender", "Google Chrome" }, captured.WarningItems.ToArray());

        // 2. Empty active applications
        captured = null;
        vm.GpuProcessDetector = () => new MainViewModel.GpuProcessSnapshot(true, Array.Empty<string>());
        await vm.SetGpuMuxModeAsync("igpu");

        Assert.IsNotNull(captured);
        Assert.IsTrue(captured.IsProcessDetectionAvailable);
        Assert.Contains("Switching to iGPU Only disables the NVIDIA GPU", captured.Message);
        Assert.IsEmpty(captured.WarningItems);

        // 3. Unavailable process detection — retains generic warning without claiming 0 apps affected
        captured = null;
        vm.GpuProcessDetector = () => new MainViewModel.GpuProcessSnapshot(false, Array.Empty<string>());
        await vm.SetGpuMuxModeAsync("igpu");

        Assert.IsNotNull(captured);
        Assert.IsFalse(captured.IsProcessDetectionAvailable);
        Assert.Contains("Switching to iGPU Only disables the NVIDIA GPU", captured.Message);
        Assert.IsEmpty(captured.WarningItems);
        Assert.IsFalse(captured.Message.Contains("no applications", StringComparison.OrdinalIgnoreCase));
    }

    [TestMethod]
    [TestCategory("UI")]
    public void CustomModalDialog_TogglesWarningPanelVisibilityAndDeduplicatesItems()
    {
        WpfTestApplication.Invoke(() =>
        {
            var dialog = new CustomModalDialog();
            try
            {
                var panel = (Border)dialog.FindName("WarningPanel");
                var itemsList = (ItemsControl)dialog.FindName("WarningItemsList");

                Assert.AreEqual(Visibility.Collapsed, panel.Visibility);

                dialog.WarningItems = new[] { "Blender", "blender", " ", "OBS Studio" };
                Assert.AreEqual(Visibility.Visible, panel.Visibility);
                var items = itemsList.ItemsSource.Cast<string>().ToArray();
                CollectionAssert.AreEqual(new[] { "Blender", "OBS Studio" }, items);

                dialog.WarningItems = Array.Empty<string>();
                Assert.AreEqual(Visibility.Collapsed, panel.Visibility);
            }
            finally
            {
                dialog.Close();
            }
        });
    }
}
