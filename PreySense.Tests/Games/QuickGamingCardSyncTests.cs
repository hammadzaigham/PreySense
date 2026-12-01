using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.ExceptionServices;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Xml.Linq;
using PreySense.Core.Games;
using PreySense.Core.Services;
using PreySense.Frontend.Controls;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;
using PreySense.Gpu;
using PreySense.Mode;

namespace PreySense.Tests.Games;

[TestClass]
[DoNotParallelize]
[TestCategory("UI")]
public class QuickGamingCardSyncTests
{
    private const string ChildEnvVar = "PREYSENSE_QUICKGAMING_SYNC_CHILD";

    private static readonly byte[] OneByOnePngA = Convert.FromBase64String(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2ZkAAAAASUVORK5CYII=");

    private static readonly byte[] TwoByTwoPngB = Convert.FromBase64String(
        "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR42mP8z8AARAwQCgAf/gP/7Z6GSwAAAABJRU5ErkJggg==");

    private static void RunIsolatedSta(string testMethodName, Action action)
    {
        if (Environment.GetEnvironmentVariable(ChildEnvVar) != "1")
        {
            var start = new ProcessStartInfo("dotnet")
            {
                UseShellExecute = false,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                CreateNoWindow = true
            };
            start.ArgumentList.Add("vstest");
            start.ArgumentList.Add(typeof(QuickGamingCardSyncTests).Assembly.Location);
            start.ArgumentList.Add("/TestCaseFilter:FullyQualifiedName=" +
                typeof(QuickGamingCardSyncTests).FullName + "." + testMethodName);
            start.Environment[ChildEnvVar] = "1";
            using var process = Process.Start(start)!;
            var output = process.StandardOutput.ReadToEndAsync();
            var error = process.StandardError.ReadToEndAsync();
            if (!process.WaitForExit(30000))
            {
                process.Kill(entireProcessTree: true);
                Assert.Fail($"Isolated test {testMethodName} timed out.");
            }
            string stdout = output.GetAwaiter().GetResult();
            string stderr = error.GetAwaiter().GetResult();
            Assert.AreEqual(0, process.ExitCode, $"Isolated test {testMethodName} failed.\n{stdout}\n{stderr}");
            return;
        }

        Exception? failure = null;
        var thread = new Thread(() =>
        {
            try
            {
                if (Application.Current is null)
                {
                    var app = new PreySense.Frontend.App();
                    app.InitializeComponent();
                    app.ShutdownMode = ShutdownMode.OnExplicitShutdown;
                }
                action();
            }
            catch (Exception ex)
            {
                failure = ex;
            }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();
        if (failure is not null)
            ExceptionDispatchInfo.Capture(failure).Throw();
    }

    [TestMethod]
    public void QuickGamingWindow_SyncsCardsOnLibraryAndFavoriteChanges()
    {
        RunIsolatedSta(nameof(QuickGamingWindow_SyncsCardsOnLibraryAndFavoriteChanges), () =>
        {
            using var vm = new MainViewModel(new MockHardwareService());
            var alpha = new GameProfile { Id = "g-alpha", DisplayName = "Alpha", ExecutablePath = @"C:\Games\alpha.exe" };
            var zulu = new GameProfile { Id = "g-zulu", DisplayName = "Zulu", ExecutablePath = @"C:\Games\zulu.exe" };
            vm.GameProfiles.Add(alpha);
            vm.GameProfiles.Add(zulu);

            var window = new QuickGamingWindow(vm, () => { }) { ShowActivated = false };
            try
            {
                var gameRows = (ListBox)window.FindName("GameRows")!;
                var initialOrder = gameRows.Items.Cast<GameCardItem[]>().SelectMany(r => r).Select(c => c.Profile.Id).ToArray();
                CollectionAssert.AreEqual(new[] { "g-alpha", "g-zulu" }, initialOrder);

                // Favorite Zulu -> GameFavoriteChanged moves it first immediately.
                zulu.IsFavorite = true;
                var onFavorite = typeof(QuickGamingWindow).GetMethod("OnGameFavoriteChanged", BindingFlags.Instance | BindingFlags.NonPublic)!;
                onFavorite.Invoke(window, [zulu]);

                var afterFavOrder = gameRows.Items.Cast<GameCardItem[]>().SelectMany(r => r).Select(c => c.Profile.Id).ToArray();
                CollectionAssert.AreEqual(new[] { "g-zulu", "g-alpha" }, afterFavOrder);

                // Adding a profile updates _allCards and GameRows immediately.
                var beta = new GameProfile { Id = "g-beta", DisplayName = "Beta", ExecutablePath = @"C:\Games\beta.exe" };
                vm.GameProfiles.Add(beta);
                var afterAddOrder = gameRows.Items.Cast<GameCardItem[]>().SelectMany(r => r).Select(c => c.Profile.Id).ToArray();
                CollectionAssert.AreEqual(new[] { "g-zulu", "g-alpha", "g-beta" }, afterAddOrder);
            }
            finally
            {
                window.Close();
            }
        });
    }

    [TestMethod]
    public void QuickGamingWindow_ArtworkCacheInvalidatesWhenSamePathChanges()
    {
        RunIsolatedSta(nameof(QuickGamingWindow_ArtworkCacheInvalidatesWhenSamePathChanges), () =>
        {
            string tempDir = Directory.CreateTempSubdirectory("preysense-qg-art-cache-").FullName;
            try
            {
                string artPath = Path.Combine(tempDir, "cover.png");
                File.WriteAllBytes(artPath, OneByOnePngA);
                File.SetLastWriteTimeUtc(artPath, new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc));

                using var vm = new MainViewModel(new MockHardwareService());
                var profile = new GameProfile
                {
                    Id = "g-art",
                    DisplayName = "Art Game",
                    ExecutablePath = @"C:\Games\art.exe",
                    CachedLandscapeArtworkPath = artPath
                };
                vm.GameProfiles.Add(profile);

                var window = new QuickGamingWindow(vm, () => { }) { ShowActivated = false };
                try
                {
                    var card = new GameCardItem(profile);
                    var image = new Image { DataContext = card };
                    var cacheField = typeof(QuickGamingWindow).GetField("_artworkCache",
                        BindingFlags.Instance | BindingFlags.NonPublic)!;
                    var cache = (System.Collections.IDictionary)cacheField.GetValue(window)!;

                    // Seed cache with stamp of OneByOnePngA (1x1).
                    var tryGetStamp = typeof(QuickGamingWindow).GetMethod("TryGetFileStamp",
                        BindingFlags.Static | BindingFlags.NonPublic)!;
                    var args = new object[] { artPath, default(DateTime), 0L };
                    Assert.IsTrue((bool)tryGetStamp.Invoke(null, args)!);
                    var bmpA = (BitmapSource)ArtworkDecodeHelper.LoadFrozenBitmap(artPath)!;
                    Assert.AreEqual(1, bmpA.PixelWidth);

                    var entryType = cacheField.FieldType.GetGenericArguments()[1];
                    object entryA = Activator.CreateInstance(entryType, (DateTime)args[1], (long)args[2], (ImageSource?)bmpA)!;
                    cache[artPath] = entryA;

                    // Verify cache hit returns bmpA when stamp matches.
                    var setCardArtwork = typeof(QuickGamingWindow).GetMethod("SetCardArtwork",
                        BindingFlags.Instance | BindingFlags.NonPublic)!;
                    setCardArtwork.Invoke(window, [image]);
                    Assert.AreSame(bmpA, image.Source);

                    // Overwrite the exact same file path with TwoByTwoPngB (2x2) and newer timestamp.
                    File.WriteAllBytes(artPath, TwoByTwoPngB);
                    File.SetLastWriteTimeUtc(artPath, new DateTime(2026, 1, 1, 0, 1, 0, DateTimeKind.Utc));

                    // Cache must treat this as stale (clears image.Source rather than serving stale bmpA).
                    setCardArtwork.Invoke(window, [image]);
                    Assert.IsNull(image.Source);
                }
                finally
                {
                    window.Close();
                }
            }
            finally
            {
                Directory.Delete(tempDir, recursive: true);
            }
        });
    }

    [TestMethod]
    public void QuickGamingWindow_LauncherCardHasPlayIconInsideSingleClickButton()
    {
        string root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        var document = XDocument.Load(Path.Combine(root, "PreySense.Frontend", "Views", "QuickGamingWindow.xaml"));
        var gameRows = document.Descendants().Single(e =>
            e.Name.LocalName == "ListBox" &&
            e.Attributes().Any(a => a.Name.LocalName == "Name" && a.Value == "GameRows"));

        var cardButtons = gameRows.Descendants().Where(e => e.Name.LocalName == "Button").ToArray();
        Assert.HasCount(3, cardButtons, "Each launcher card must keep only LaunchGame, ConfigureGame, and Favorite buttons.");
        var launchButton = cardButtons.Single(b => (string?)b.Attribute("Click") == "LaunchGame");
        Assert.IsTrue(launchButton.Descendants().Any(e =>
            e.Name.LocalName == "ThemedIcon" &&
            ((string?)e.Attribute("Data"))?.Contains("Lucide.Play", StringComparison.Ordinal) == true),
            "Launcher card must display Lucide.Play beside DisplayName inside the LaunchGame button.");
    }

    [TestMethod]
    public void QuickGamingWindow_GameTuningInitializesWithoutWritesAndAvoidsFiveWattGpuBug()
    {
        RunIsolatedSta(nameof(QuickGamingWindow_GameTuningInitializesWithoutWritesAndAvoidsFiveWattGpuBug), () =>
        {
            using var vm = new MainViewModel(new MockHardwareService());
            var modelType = typeof(MainViewModel);
            var flags = BindingFlags.Instance | BindingFlags.NonPublic;

            var config = new PreySense.Core.Configuration.PreySenseConfig();
            config.Tuning.GpuBasePowerWatts = 85;
            foreach (string mode in new[] { "Eco", "Quiet", "Balanced", "Performance", "Turbo" })
            {
                config.Tuning.FactoryDefaults[mode] = new()
                {
                    CpuPl1Watts = 45, CpuPl2Watts = 80, TauSeconds = 56, GpuWatts = 140
                };
            }
            config.Tuning.Turbo.GpuPowerCapWatts = 120;
            vm.TuningConfigurationReader = () => config;
            vm.GameModeSwitcher = mode =>
            {
                modelType.GetField("_activePowerMode", flags)!.SetValue(vm, mode);
                return Task.FromResult(true);
            };
            modelType.GetField("_isHardwareTuningEnabled", flags)!.SetValue(vm, true);
            modelType.GetField("_activePowerMode", flags)!.SetValue(vm, (byte)5);
            modelType.GetField("_showGameCpuPowerLimitControl", flags)!.SetValue(vm, true);
            modelType.GetField("_showGameCpuBoostControl", flags)!.SetValue(vm, true);
            modelType.GetField("_showGameGpuPowerLimitControl", flags)!.SetValue(vm, true);
            modelType.GetProperty("GpuPowerCapState")!.SetValue(vm,
                new GpuPowerCapState("fixture", 140, null, null, true, 5));

            var game = new GameProfile
            {
                Id = "g-tune-init",
                DisplayName = "Init Game",
                ExecutablePath = @"C:\Games\init.exe",
                PowerMode = 5,
                ApplyCpuBoost = false,
                ApplyCpuLimits = false,
                ApplyGpuLimits = false
            };
            vm.GameProfiles.Add(game);
            Assert.IsTrue(vm.TryCreateGameTuningPlan(game, out var plan, out _));
            modelType.GetField("_activeGameTuning", flags)!.SetValue(vm, plan);
            var session = (GameSessionCoordinator)modelType.GetField("_exclusiveGameSession", flags)!.GetValue(vm)!;
            var snapshot = new GlobalTuningSnapshot
            {
                PowerMode = 1,
                CpuBoostPolicy = new CpuBoostPolicySnapshot(Guid.NewGuid(), 1, 1)
            };
            Assert.IsTrue(session.TryBegin(game, (uint)Environment.ProcessId, null, null, snapshot));
            session.CompleteActivation();

            int hardwareWrites = 0;
            vm.DriverTuningExecutor = _ => { hardwareWrites++; return new(true, "ok"); };
            vm.CpuBoostWriter = _ => { hardwareWrites++; return true; };
            vm.GameModeSwitcher = _ => { hardwareWrites++; return Task.FromResult(true); };

            var window = new QuickGamingWindow(vm, () => { }) { ShowActivated = false };
            try
            {
                Assert.AreEqual(0, hardwareWrites, "Opening Game Tuning must not trigger hardware writes during initialization.");
                var cpuBoostSwitch = (SettingSwitchRow)window.FindName("CpuBoostSwitch")!;
                var cpuLimitsSwitch = (SettingSwitchRow)window.FindName("CpuLimitsSwitch")!;
                var gpuLimitsSwitch = (SettingSwitchRow)window.FindName("GpuLimitsSwitch")!;
                var gpuRow = (SettingSliderRow)window.FindName("GpuRow")!;

                Assert.AreNotEqual(true, cpuBoostSwitch.IsChecked);
                Assert.AreNotEqual(true, cpuLimitsSwitch.IsChecked);
                Assert.AreNotEqual(true, gpuLimitsSwitch.IsChecked);
                Assert.AreEqual(120d, gpuRow.Value, "GPU Power Limit must inherit saved mode profile (120 W), never 5 W.");
                Assert.AreEqual("120 W", gpuRow.ValueText);
            }
            finally
            {
                window.Close();
                session.RestoreAsync(() => Task.FromResult(true), endSession: true).GetAwaiter().GetResult();
            }
        });
    }

    [TestMethod]
    public void QuickGamingWindow_EmptyStateShowsAddAndImportWithoutOpenGamesAndDisablesSearch()
    {
        RunIsolatedSta(nameof(QuickGamingWindow_EmptyStateShowsAddAndImportWithoutOpenGamesAndDisablesSearch), () =>
        {
            using var vm = new MainViewModel(new MockHardwareService());
            vm.GameProfiles.Clear();

            var window = new QuickGamingWindow(vm) { ShowActivated = false };
            try
            {
                window.Show();
                window.UpdateLayout();

                Assert.IsNull(window.FindName("OpenGamesButton"), "OpenGamesButton must be removed from QuickGamingWindow.");

                var emptyPanel = (StackPanel)window.FindName("EmptyLibraryPanel")!;
                var emptyText = (TextBlock)window.FindName("EmptyText")!;
                var addGameButton = (Button)window.FindName("AddGameButton")!;
                var importButton = (Button)window.FindName("ImportButton")!;
                var searchBox = (TextBox)window.FindName("SearchBox")!;

                Assert.AreEqual(Visibility.Visible, emptyPanel.Visibility);
                Assert.AreEqual(Visibility.Collapsed, emptyText.Visibility);
                Assert.IsTrue(addGameButton.IsVisible);
                Assert.IsTrue(importButton.IsVisible);
                Assert.IsFalse(searchBox.IsEnabled, "SearchBox must be disabled when the library is empty.");

                // Adding a game enables SearchBox and hides EmptyLibraryPanel.
                vm.GameProfiles.Add(new GameProfile
                {
                    Id = "g-added",
                    DisplayName = "Added Game",
                    ExecutablePath = @"C:\Games\added.exe"
                });
                window.UpdateLayout();

                Assert.AreEqual(Visibility.Collapsed, emptyPanel.Visibility);
                Assert.AreEqual(Visibility.Collapsed, emptyText.Visibility);
                Assert.IsTrue(searchBox.IsEnabled, "SearchBox must be enabled once the library has games.");

                // Non-matching search shows EmptyText without showing EmptyLibraryPanel.
                searchBox.Text = "nonexistent-title";
                window.UpdateLayout();

                Assert.AreEqual(Visibility.Collapsed, emptyPanel.Visibility);
                Assert.AreEqual(Visibility.Visible, emptyText.Visibility);
                Assert.IsTrue(searchBox.IsEnabled);
            }
            finally
            {
                window.Close();
            }
        });
    }
}
