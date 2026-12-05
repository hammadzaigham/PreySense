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
[DoNotParallelize]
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
    [TestCategory("UI")]
    public async Task ApplyIgpuOnlyAsync_FormatsConfirmationForDetectedEmptyAndUnavailableStates()
    {
        var dispatcher = WpfTestApplication.Ensure().Dispatcher;
        await dispatcher.InvokeAsync(VerifyIgpuConfirmationAsync).Task.Unwrap();
    }

    private static async Task VerifyIgpuConfirmationAsync()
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

        const string expectedBody =
            "Switching to iGPU Only disables the NVIDIA GPU to reduce power consumption.\n\nYou can re-enable it at any time by selecting Auto. No restart is required.";

        // 1. Detected active applications
        vm.GpuProcessDetector = () => new MainViewModel.GpuProcessSnapshot(true, new[] { "Blender", "Google Chrome" });
        await vm.SetGpuMuxModeAsync("igpu");

        Assert.IsNotNull(captured);
        Assert.IsTrue(captured.IsProcessDetectionAvailable);
        Assert.AreEqual("PreySense • Switch to iGPU Only?", captured.Title);
        Assert.AreEqual(" • Switch to iGPU Only?", captured.Subtitle);
        Assert.AreEqual("Switch", captured.ConfirmText);
        Assert.AreEqual(expectedBody, captured.Message.Replace("\r\n", "\n"));
        Assert.IsFalse(captured.Message.Contains("interrupted", StringComparison.OrdinalIgnoreCase));
        Assert.AreEqual("Active NVIDIA GPU Applications", captured.WarningTitle);
        Assert.AreEqual("The following applications may be interrupted:", captured.WarningMessage);
        CollectionAssert.AreEqual(new[] { "Blender", "Google Chrome" }, captured.WarningItems.ToArray());

        // 2. Empty active applications
        captured = null;
        vm.GpuProcessDetector = () => new MainViewModel.GpuProcessSnapshot(true, Array.Empty<string>());
        await vm.SetGpuMuxModeAsync("igpu");

        Assert.IsNotNull(captured);
        Assert.IsTrue(captured.IsProcessDetectionAvailable);
        Assert.AreEqual(expectedBody, captured.Message.Replace("\r\n", "\n"));
        Assert.AreEqual(string.Empty, captured.WarningTitle);
        Assert.AreEqual(string.Empty, captured.WarningMessage);
        Assert.IsEmpty(captured.WarningItems);

        // 3. Unavailable process detection — retains generic body without claiming 0 apps affected
        captured = null;
        vm.GpuProcessDetector = () => new MainViewModel.GpuProcessSnapshot(false, Array.Empty<string>());
        await vm.SetGpuMuxModeAsync("igpu");

        Assert.IsNotNull(captured);
        Assert.IsFalse(captured.IsProcessDetectionAvailable);
        Assert.AreEqual(expectedBody, captured.Message.Replace("\r\n", "\n"));
        Assert.AreEqual(string.Empty, captured.WarningTitle);
        Assert.AreEqual(string.Empty, captured.WarningMessage);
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
                var warningTitle = (TextBlock)dialog.FindName("WarningTitleText");
                var warningMessage = (TextBlock)dialog.FindName("WarningMessageText");
                var itemsList = (ItemsControl)dialog.FindName("WarningItemsList");
                var cancelButton = (Button)dialog.FindName("CancelButton");
                var confirmButton = (Button)dialog.FindName("ConfirmButton");

                Assert.AreEqual(Visibility.Collapsed, panel.Visibility);
                Assert.AreEqual(Visibility.Collapsed, warningMessage.Visibility);

                dialog.Title = "PreySense • Switch to iGPU Only?";
                dialog.HeaderSubtitle = " • Switch to iGPU Only?";
                dialog.Message = "Switching to iGPU Only disables the NVIDIA GPU to reduce power consumption.\n\nYou can re-enable it at any time by selecting Auto. No restart is required.";
                dialog.WarningTitle = "Active NVIDIA GPU Applications";
                dialog.WarningMessage = "The following applications may be interrupted:";
                dialog.WarningItems = new[] { "Blender", "blender", " ", "OBS Studio" };
                dialog.ConfirmText = "Switch";

                Assert.AreEqual(Visibility.Visible, panel.Visibility);
                Assert.AreEqual("Active NVIDIA GPU Applications", warningTitle.Text);
                Assert.AreEqual(Visibility.Visible, warningMessage.Visibility);
                Assert.AreEqual("The following applications may be interrupted:", warningMessage.Text);
                Assert.AreEqual("Cancel", cancelButton.Content?.ToString());
                Assert.AreEqual("Switch", confirmButton.Content?.ToString());
                var items = itemsList.ItemsSource.Cast<string>().ToArray();
                CollectionAssert.AreEqual(new[] { "Blender", "OBS Studio" }, items);

                dialog.WarningMessage = string.Empty;
                dialog.WarningItems = Array.Empty<string>();
                Assert.AreEqual(Visibility.Collapsed, panel.Visibility);
                Assert.AreEqual(Visibility.Collapsed, warningMessage.Visibility);
            }
            finally
            {
                dialog.Close();
            }
        });
    }
}
