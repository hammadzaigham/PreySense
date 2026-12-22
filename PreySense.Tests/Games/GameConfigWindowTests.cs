using System.IO;
using System.Windows;
using System.Windows.Controls;
using PreySense.Core.Games;
using PreySense.Core.Configuration;
using PreySense.Frontend.Controls;
using PreySense.Core.Services;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;
using PreySense.Mode;

namespace PreySense.Tests.Games;

[TestClass]
[DoNotParallelize]
[TestCategory("UI")]
public class GameConfigWindowTests
{
    private static void RunWithResources(Action action) => WpfTestApplication.Invoke(() =>
    {
        var app = Application.Current!;
        var frontend = typeof(PreySense.Frontend.App).Assembly;
        var added = new List<ResourceDictionary>();
        foreach (string path in new[]
        {
            "Styles/Colors.xaml",
            "Styles/Typography.xaml",
            "Styles/Spacing.xaml",
            "Styles/LucideIcons.xaml",
            "Styles/Controls.xaml"
        })
        {
            var dict = (ResourceDictionary)Application.LoadComponent(
                new Uri($"/{frontend.GetName().Name};component/{path}", UriKind.Relative));
            app.Resources.MergedDictionaries.Add(dict);
            added.Add(dict);
        }

        string previousLang = LocalizationService.CurrentLanguage;
        try
        {
            LocalizationService.SetLanguage("en-US", persist: false);
            action();
        }
        finally
        {
            LocalizationService.SetLanguage(previousLang, persist: false);
            foreach (var dict in added)
                app.Resources.MergedDictionaries.Remove(dict);
        }
    });

    [TestMethod]
    public void GameImport_InheritsLiveDefaultsAndPublishesOnlySuccessfulBatches() => WpfTestApplication.Invoke(() =>
    {
        var service = ConfigurationService.Instance;
        var original = service.GetCurrent();
        try
        {
            var config = new PreySenseConfig();
            config.Tuning.Turbo = new() { ApplyCpuLimits = true, CpuPl1Watts = 65, CpuPl2Watts = 95, TauSeconds = 56, GpuPowerCapWatts = 150 };
            using var vm = new MainViewModel(new MockHardwareService()) { TuningConfigurationReader = () => config };
            vm.GameProfiles.Clear();
            int refreshes = 0;
            vm.GameProfiles.CollectionChanged += (_, _) => refreshes++;
            var first = new GameProfile { ExecutablePath = @"D:\Games\Alpha.exe" };
            var second = new GameProfile { ExecutablePath = @"D:\Games\Beta.exe", ApplyCpuLimits = true, CpuPl1Watts = 70 };
            Assert.AreEqual(2, vm.AddDiscoveredGameProfiles([first, first.Copy(), second]));
            Assert.AreEqual(1, refreshes);
            var saved = service.GetCurrent().Games.Profiles;
            Assert.HasCount(2, saved);
            Assert.IsNull(saved[0].CpuPl1Watts);
            Assert.IsNull(saved[0].GpuPowerCapWatts);
            Assert.AreEqual(70, saved[1].CpuPl1Watts);
            Assert.AreEqual(95, saved[1].CpuPl2Watts);
            Assert.IsNull(second.CpuPl2Watts);
            Assert.AreEqual(second.Id, vm.SelectedGameProfile?.Id);

            Assert.IsNull(vm.AddDiscoveredGameProfiles([new GameProfile { GpuPowerCapWatts = -1 }]));
            Assert.AreEqual(1, refreshes);
            Assert.HasCount(2, vm.GameProfiles);
            Assert.HasCount(2, service.GetCurrent().Games.Profiles);
            Assert.AreEqual(second.Id, vm.SelectedGameProfile?.Id);
        }
        finally { Assert.IsTrue(service.Save(original).Succeeded); }
    });

    [TestMethod]
    public void GameConfigWindow_OpeningAndCommittingKeepsSavedGpuOverride() => RunWithResources(() =>
    {
        using var vm = new MainViewModel(new MockHardwareService { SupportedPowerModes = ProfileManager.AllModes });
        typeof(MainViewModel).GetProperty(nameof(MainViewModel.GpuPowerCapState))!
            .SetValue(vm, new PreySense.Gpu.GpuPowerCapState("fixture", 200, null, null, false, 5));
        var game = new GameProfile { PowerMode = 5, ApplyGpuLimits = true, GpuPowerCapWatts = 175 };
        var window = new GameConfigWindow(vm, game);
        try
        {
            Assert.AreEqual(175d, ((SettingSliderRow)window.FindName("GpuPowerSlider")).Value);
            window.CommitControlsToDraft();
            var draft = (GameProfile)typeof(GameConfigWindow).GetField("_draft",
                System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)!.GetValue(window)!;
            Assert.AreEqual(175, draft.GpuPowerCapWatts);
        }
        finally { window.Close(); }
    });

    [TestMethod]
    public void GameConfigWindow_ModeChangesRefreshDefaultsAndPreserveEnabledOverrides() => RunWithResources(() =>
    {
        var config = new PreySenseConfig();
        config.Tuning.Performance = new() { ApplyCpuLimits = true, CpuPl1Watts = 40, CpuPl2Watts = 70, TauSeconds = 28, GpuPowerCapWatts = 180 };
        config.Tuning.Turbo = new() { ApplyCpuLimits = true, CpuPl1Watts = 65, CpuPl2Watts = 95, TauSeconds = 56, GpuPowerCapWatts = 155 };
        using var vm = new MainViewModel(new MockHardwareService { SupportedPowerModes = ProfileManager.AllModes })
        {
            TuningConfigurationReader = () => config
        };
        typeof(MainViewModel).GetField("_isHardwareTuningEnabled", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)!
            .SetValue(vm, true);
        typeof(MainViewModel).GetProperty(nameof(MainViewModel.GpuPowerCapState))!
            .SetValue(vm, new PreySense.Gpu.GpuPowerCapState("fixture", 200, null, null, false, 5));
        var game = new GameProfile { PowerMode = 5, CpuPl1Watts = 15, CpuPl2Watts = 25, GpuPowerCapWatts = 50 };
        var window = new GameConfigWindow(vm, game);
        try
        {
            var modes = (SettingDropdownRow)window.FindName("PerfModeDropdown");
            var cpu = (SettingSwitchRow)window.FindName("CpuLimitsSwitch");
            var gpu = (SettingSwitchRow)window.FindName("GpuLimitsSwitch");
            var pl1 = (CpuPowerLimitSliderRow)window.FindName("Pl1Row");
            var pl2 = (CpuPowerLimitSliderRow)window.FindName("Pl2Row");
            var cap = (SettingSliderRow)window.FindName("GpuPowerSlider");
            Assert.AreEqual(65, pl1.Watts);
            Assert.AreEqual(155d, cap.Value);
            Assert.AreEqual("Override CPU Power Limit", cpu.Title);
            Assert.AreEqual("Override GPU Power Limit", gpu.Title);
            modes.SelectedItem = "Performance";
            Assert.AreEqual(40, pl1.Watts);
            Assert.AreEqual(70, pl2.Watts);
            Assert.AreEqual(180d, cap.Value);
            cpu.IsChecked = gpu.IsChecked = true;
            pl1.Watts = 53;
            var decrease = (System.Windows.Controls.Primitives.RepeatButton)cap.FindName("BtnStepDown");
            decrease.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            modes.SelectedItem = "Turbo";
            Assert.AreEqual(53, pl1.Watts);
            Assert.AreEqual(175d, cap.Value);
            cpu.IsChecked = gpu.IsChecked = false;
            Assert.AreEqual(65, pl1.Watts);
            Assert.AreEqual(95, pl2.Watts);
            Assert.AreEqual(155d, cap.Value);
            Assert.AreEqual(50, game.GpuPowerCapWatts);
        }
        finally { window.Close(); }
    });

    [TestMethod]
    public void GameConfigWindow_UsesTwoTabsAndCollapsedLaunchDetectionExpander() => RunWithResources(() =>
    {
        using var vm = new MainViewModel(new MockHardwareService());
        var profile = new GameProfile
        {
            DisplayName = "Alpha",
            ExecutablePath = @"D:\Games\Alpha\Alpha.exe",
            InstallDirectory = @"D:\Games\Alpha"
        };

        var window = new GameConfigWindow(vm, profile)
        {
            ShowActivated = false,
            ShowInTaskbar = false
        };

        try
        {
            var tabGeneral = (RadioButton)window.FindName("TabGeneralRadio");
            var tabPerformance = (RadioButton)window.FindName("TabPerformanceRadio");
            var generalPanel = (FrameworkElement)window.FindName("TabGeneralPanel");
            var performancePanel = (FrameworkElement)window.FindName("TabPerformancePanel");
            var expander = (Expander)window.FindName("ExpanderLaunchDetection");
            var exeBox = (TextBox)window.FindName("ExecutablePathBox");

            Assert.IsNull(window.FindName("TabLaunchingRadio"));
            Assert.IsNull(window.FindName("TabLaunchingPanel"));
            Assert.IsTrue(tabGeneral.IsChecked);
            Assert.AreEqual(Visibility.Visible, generalPanel.Visibility);
            Assert.AreEqual(Visibility.Collapsed, performancePanel.Visibility);
            Assert.IsFalse(expander.IsExpanded);
            Assert.AreEqual(@"D:\Games\Alpha\Alpha.exe", exeBox.Text);

            tabPerformance.IsChecked = true;
            Assert.AreEqual(Visibility.Collapsed, generalPanel.Visibility);
            Assert.AreEqual(Visibility.Visible, performancePanel.Visibility);

            tabGeneral.IsChecked = true;
            Assert.AreEqual(Visibility.Visible, generalPanel.Visibility);
            Assert.AreEqual(Visibility.Collapsed, performancePanel.Visibility);
        }
        finally
        {
            window.Close();
        }
    });

    [TestMethod]
    public void GameConfigWindow_InstallDirectoryAndWorkingDirectoryRemainSeparate() => RunWithResources(() =>
    {
        string tempInstallDir = Path.Combine(Path.GetTempPath(), "PreySense_InstallDirTest_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tempInstallDir);
        try
        {
            using var vm = new MainViewModel(new MockHardwareService());
            var profile = new GameProfile
            {
                DisplayName = "Beta",
                ExecutablePath = Path.Combine(tempInstallDir, "bin", "Beta.exe"),
                InstallDirectory = tempInstallDir,
                WorkingDirectory = @"D:\Custom\WorkingDir"
            };

            var window = new GameConfigWindow(vm, profile)
            {
                ShowActivated = false,
                ShowInTaskbar = false
            };

            try
            {
                var installBox = (TextBox)window.FindName("InstallDirBox");
                var workingBox = (TextBox)window.FindName("WorkingDirBox");
                var openButton = (Button)window.FindName("OpenGameFolderButton");

                Assert.AreEqual(tempInstallDir, installBox.Text);
                Assert.AreEqual(@"D:\Custom\WorkingDir", workingBox.Text);
                Assert.IsTrue(openButton.IsEnabled);
                Assert.AreEqual(tempInstallDir, window.ResolveInstallDirectoryPath());

                // Clearing WorkingDirectory leaves InstallDirectory intact and auto-resolves on launch
                workingBox.Text = string.Empty;
                window.CommitControlsToDraft();
                Assert.AreEqual(tempInstallDir, installBox.Text);

                // Clearing or pointing InstallDirectory to a non-existent folder disables Open Folder
                installBox.Text = Path.Combine(tempInstallDir, "MissingSubdir");
                Assert.IsFalse(openButton.IsEnabled);
                Assert.IsNull(window.ResolveInstallDirectoryPath());

                installBox.Text = string.Empty;
                Assert.IsFalse(openButton.IsEnabled);
            }
            finally
            {
                window.Close();
            }
        }
        finally
        {
            if (Directory.Exists(tempInstallDir))
                Directory.Delete(tempInstallDir, recursive: true);
        }
    });

    [TestMethod]
    public void GameConfigWindow_SteamAndExecutableGames_PreserveLaunchTargetAndDeduplicateAdditionalExecutables() => RunWithResources(() =>
    {
        using var vm = new MainViewModel(new MockHardwareService());

        // 1. Ordinary executable-based game: LaunchTarget follows Game Executable without duplicating it
        var exeGame = new GameProfile
        {
            DisplayName = "ExeGame",
            ExecutablePath = @"D:\Games\ExeGame\bin\game.exe",
            RuntimeExecutables =
            [
                @"D:\Games\ExeGame\bin\game.exe",
                @"D:\Games\ExeGame\bin\game-shipping.exe",
                @"d:\games\exegame\bin\GAME-SHIPPING.EXE"
            ]
        };

        var exeWindow = new GameConfigWindow(vm, exeGame)
        {
            ShowActivated = false,
            ShowInTaskbar = false
        };
        try
        {
            var exeBox = (TextBox)exeWindow.FindName("ExecutablePathBox");
            var launchBox = (TextBox)exeWindow.FindName("LaunchTargetBox");
            var runtimeList = (ItemsControl)exeWindow.FindName("RuntimeExecutablesList");

            Assert.AreEqual(@"D:\Games\ExeGame\bin\game.exe", launchBox.Text);
            Assert.AreEqual(1, runtimeList.Items.Count);
            Assert.AreEqual(@"D:\Games\ExeGame\bin\game-shipping.exe", runtimeList.Items[0]);

            // Updating Game Executable updates LaunchTarget when following primary
            exeBox.Text = @"D:\Games\ExeGame\bin\game2.exe";
            Assert.AreEqual(@"D:\Games\ExeGame\bin\game2.exe", launchBox.Text);
            Assert.IsNull(GameConfigWindow.NormalizeLaunchTargetOverride(launchBox.Text, exeBox.Text));
        }
        finally
        {
            exeWindow.Close();
        }

        // 2. Steam URI game: preserves Steam launch target even when primary executable is set
        var steamGame = new GameProfile
        {
            DisplayName = "SteamGame",
            Store = GameStorePlatform.Steam,
            StoreId = "12345",
            ExecutablePath = @"D:\Steam\steamapps\common\SteamGame\game.exe",
            LaunchTarget = "steam://rungameid/12345"
        };

        var steamWindow = new GameConfigWindow(vm, steamGame)
        {
            ShowActivated = false,
            ShowInTaskbar = false
        };
        try
        {
            var exeBox = (TextBox)steamWindow.FindName("ExecutablePathBox");
            var launchBox = (TextBox)steamWindow.FindName("LaunchTargetBox");

            Assert.AreEqual("steam://rungameid/12345", launchBox.Text);
            exeBox.Text = @"D:\Steam\steamapps\common\SteamGame\bin\game_dx12.exe";
            Assert.AreEqual("steam://rungameid/12345", launchBox.Text);
            Assert.AreEqual("steam://rungameid/12345",
                GameConfigWindow.NormalizeLaunchTargetOverride(launchBox.Text, exeBox.Text));
        }
        finally
        {
            steamWindow.Close();
        }
    });
}
