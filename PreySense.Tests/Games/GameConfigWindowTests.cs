using System.IO;
using System.Windows;
using System.Windows.Controls;
using PreySense.Core.Games;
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
