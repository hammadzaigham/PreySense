using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.ExceptionServices;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Xml.Linq;
using PreySense.Core.Games;
using PreySense.Core.Services;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;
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

    private static readonly byte[] PortraitPngA = Convert.FromBase64String(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAACCAIAAAAW4yFwAAAADklEQVR4nGMwSJjAAMQACEgCQStAOpQAAAAASUVORK5CYII=");

    private static readonly byte[] PortraitPngB = Convert.FromBase64String(
        "iVBORw0KGgoAAAANSUhEUgAAAAIAAAADCAIAAAA2iEnWAAAAEElEQVR4nGMwSJgARAwoFABEtQbBljSA5QAAAABJRU5ErkJggg==");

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
                    var app = new PreySense.Frontend.App { SuppressStartupForTests = true };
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
    public void ClosingUnshownGamesWindowPreservesSavedArtworkKey()
    {
        RunIsolatedSta(nameof(ClosingUnshownGamesWindowPreservesSavedArtworkKey), () =>
        {
            var service = PreySense.Core.Configuration.ConfigurationService.Instance;
            string? original = service.GetCurrent().Games.SteamGridDbApiKey;
            try
            {
                service.SetSteamGridDbApiKey("test-artwork-key");
                var games = new GamesWindow();
                games.Close();
                Assert.AreEqual("test-artwork-key", service.GetCurrent().Games.SteamGridDbApiKey);
            }
            finally { service.SetSteamGridDbApiKey(original); }
        });
    }

    [TestMethod]
    public void LastPlayedAndFavoriteUpdatesPreserveFocusedLauncherCard()
    {
        RunIsolatedSta(nameof(LastPlayedAndFavoriteUpdatesPreserveFocusedLauncherCard), () =>
        {
            using var vm = new MainViewModel(new MockHardwareService());
            vm.GameProfiles.Clear();
            var game = new GameProfile { Id = "focus-update-fixture", DisplayName = "Focus fixture" };
            vm.GameProfiles.Add(game);
            var window = new QuickGamingWindow(vm, () => { });
            try
            {
                window.Show();
                window.UpdateLayout();
                var card = VisibleCards(window).Single();
                if (!card.Focus() || !card.IsKeyboardFocused)
                    Assert.Inconclusive("The desktop did not give the launcher keyboard focus.");

                game.LastPlayedUtc = DateTime.UtcNow;
                var changed = typeof(MainViewModel).GetField("GameLastPlayedChanged", BindingFlags.NonPublic | BindingFlags.Instance)!;
                ((Action)changed.GetValue(vm)!).Invoke();
                window.UpdateLayout();
                Assert.IsTrue(card.IsLoaded && card.IsKeyboardFocused);

                game.IsFavorite = true;
                var favoriteChanged = typeof(MainViewModel).GetField("GameFavoriteChanged", BindingFlags.NonPublic | BindingFlags.Instance)!;
                ((Action<GameProfile>)favoriteChanged.GetValue(vm)!).Invoke(game);
                window.UpdateLayout();
                Assert.IsTrue(card.IsLoaded && card.IsKeyboardFocused);
            }
            finally { window.CloseImmediately(); }
        });
    }

    [TestMethod]
    public void DeletedWarmArtworkIsEvicted()
    {
        RunIsolatedSta(nameof(DeletedWarmArtworkIsEvicted), () =>
        {
            string path = Path.Combine(Path.GetTempPath(), $"{Guid.NewGuid():N}.png");
            var profile = new GameProfile { Id = "deleted-artwork", CustomArtworkPath = path };
            using var resolver = new GameArtworkService();
            try
            {
                File.WriteAllBytes(path, PortraitPngA);
                var warmed = GameArtworkBitmapCache.LoadLocal(resolver, profile, null, 165, 44);
                Assert.IsNotNull(warmed);
                Assert.IsNotNull(GameArtworkBitmapCache.RevalidateWarmArtwork(warmed));
                File.Delete(path);
                Assert.IsNull(GameArtworkBitmapCache.RevalidateWarmArtwork(warmed));
                Assert.IsNull(GameArtworkBitmapCache.TryGet(profile, null, 165, 44));
            }
            finally
            {
                GameArtworkBitmapCache.Invalidate(path);
                File.Delete(path);
            }
        });
    }

    [TestMethod]
    public void StartupLoadsSavedLibraryForGameDetection()
    {
        RunIsolatedSta(nameof(StartupLoadsSavedLibraryForGameDetection), () =>
        {
            var config = PreySense.Core.Configuration.ConfigurationService.Instance;
            var original = config.GetCurrent();
            try
            {
                config.Update(c => c.Games.Profiles =
                    [new GameProfile { Id = "saved", ExecutablePath = @"C:\Games\saved.exe", Enabled = false }]);
                using var vm = new MainViewModel(new MockHardwareService());
                Assert.AreEqual("saved", vm.GameProfiles.Single().Id);
            }
            finally { config.Save(original); }
        });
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

                // Favorites update the bound card in place, without resetting focus or reloading covers.
                var initialRows = gameRows.ItemsSource;
                var zuluCard = ((GameCardItem[])gameRows.Items[0])[1];
                bool favoriteUpdated = false;
                zuluCard.PropertyChanged += (_, e) => favoriteUpdated |= e.PropertyName == nameof(GameCardItem.IsFavorite);
                zulu.IsFavorite = true;
                var onFavorite = typeof(QuickGamingWindow).GetMethod("OnGameFavoriteChanged", BindingFlags.Instance | BindingFlags.NonPublic)!;
                onFavorite.Invoke(window, [zulu]);

                Assert.IsTrue(favoriteUpdated && zuluCard.IsFavorite);
                Assert.AreSame(initialRows, gameRows.ItemsSource);
                var afterFavOrder = gameRows.Items.Cast<GameCardItem[]>().SelectMany(r => r).Select(c => c.Profile.Id).ToArray();
                CollectionAssert.AreEqual(new[] { "g-alpha", "g-zulu" }, afterFavOrder);

                var config = PreySense.Core.Configuration.ConfigurationService.Instance;
                var original = config.GetCurrent();
                try
                {
                    config.Update(c => c.Games.Profiles = [zulu.Copy()]);
                    vm.NotifyGameLaunchedAsync(zulu, new GameLaunchResult(false)).GetAwaiter().GetResult();
                    Assert.IsNull(zulu.LastPlayedUtc);
                    vm.NotifyGameLaunchedAsync(zulu, new GameLaunchResult(true)).GetAwaiter().GetResult();
                    Assert.IsNotNull(zulu.LastPlayedUtc);
                    Assert.AreEqual(zulu.LastPlayedUtc, config.Reload().Games.Profiles.Single().LastPlayedUtc);
                    var search = (TextBox)window.FindName("SearchBox")!;
                    search.Text = "l";
                    CollectionAssert.AreEqual(new[] { "g-zulu", "g-alpha" },
                        gameRows.Items.Cast<GameCardItem[]>().SelectMany(r => r).Select(c => c.Profile.Id).ToArray());
                    search.Clear();
                }
                finally { config.Save(original); }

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
    public void GameSearchKeepsRealizedCardsUntilMatchesChange()
    {
        RunIsolatedSta(nameof(GameSearchKeepsRealizedCardsUntilMatchesChange), () =>
        {
            using var vm = new MainViewModel(new MockHardwareService());
            vm.GameProfiles.Clear();
            vm.GameProfiles.Add(new GameProfile { Id = "alpha", DisplayName = "Alpha" });
            vm.GameProfiles.Add(new GameProfile { Id = "beta", DisplayName = "Beta" });
            var games = new GamesWindow { DataContext = vm, ShowActivated = false, ShowInTaskbar = false };
            var launcher = new QuickGamingWindow(vm) { ShowActivated = false };
            try
            {
                CheckSearch(games, "GameRowsControl");
                CheckSearch(launcher, "GameRows");
            }
            finally
            {
                launcher.CloseImmediately();
                games.Close();
            }

            static void CheckSearch(Window window, string rowsName)
            {
                window.Show();
                var search = (TextBox)window.FindName("SearchBox");
                var rows = (ItemsControl)window.FindName(rowsName);
                search.Text = "Al";
                window.UpdateLayout();
                var row = rows.Items[0];
                var card = VisibleCards(rows).Single();
                Assert.AreEqual("Alpha", ((GameCardItem)card.DataContext).DisplayName);

                search.Text = "Alp";
                search.Text = "Alpha";
                window.UpdateLayout();
                Assert.AreSame(row, rows.Items[0], rowsName);
                Assert.AreSame(card, VisibleCards(rows).Single(), rowsName);

                search.Text = "Beta";
                window.UpdateLayout();
                Assert.AreEqual("Beta", ((GameCardItem)VisibleCards(rows).Single().DataContext).DisplayName);
            }
        });
    }

    [TestMethod]
    public void ArtworkDecodeBoundsTallCoverAtTheRequestedSize()
    {
        RunIsolatedSta(nameof(ArtworkDecodeBoundsTallCoverAtTheRequestedSize), () =>
        {
            const int width = 128;
            const int height = 4096;
            string file = Path.GetTempFileName();
            try
            {
                var source = BitmapSource.Create(width, height, 96, 96, PixelFormats.Gray8, null,
                    new byte[width * height], width);
                var encoder = new PngBitmapEncoder();
                encoder.Frames.Add(BitmapFrame.Create(source));
                using (var output = File.Create(file))
                    encoder.Save(output);

                var decoded = ArtworkDecodeHelper.LoadFrozenBitmap(file, 165, requirePortrait: true) as BitmapSource;
                Assert.IsNotNull(decoded);
                Assert.IsTrue(decoded.IsFrozen);
                Assert.IsLessThanOrEqualTo(495, decoded.PixelHeight);
                Assert.IsLessThanOrEqualTo(165, decoded.PixelWidth);
                Assert.AreEqual((double)width / height, (double)decoded.PixelWidth / decoded.PixelHeight, 0.003);
            }
            finally { File.Delete(file); }
        });
    }

    [TestMethod]
    public void GameArtworkBitmapCache_ReusesFrozenImagesAndInvalidatesOnlyChangedPath()
    {
        RunIsolatedSta(nameof(GameArtworkBitmapCache_ReusesFrozenImagesAndInvalidatesOnlyChangedPath), () =>
        {
            string file = Path.GetTempFileName();
            string otherFile = Path.GetTempFileName();
            try
            {
                File.WriteAllBytes(file, PortraitPngA);
                File.WriteAllBytes(otherFile, PortraitPngA);
                File.SetLastWriteTimeUtc(file, new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc));
                var profile = new GameProfile { Id = "fixture", CustomArtworkPath = file };
                using var resolver = new GameArtworkService();
                var warmed = GameArtworkBitmapCache.LoadLocal(resolver, profile, null, 165, 44);
                Assert.IsNotNull(warmed);
                Assert.IsTrue(warmed.Value.Bitmap.IsFrozen);
                Assert.AreSame(warmed.Value.Bitmap, GameArtworkBitmapCache.TryGet(profile, null, 88, 44)?.Bitmap);
                var other = GameArtworkBitmapCache.Load(otherFile, 165);

                File.WriteAllBytes(file, PortraitPngB);
                File.SetLastWriteTimeUtc(file, new DateTime(2026, 1, 1, 0, 1, 0, DateTimeKind.Utc));
                Assert.AreSame(warmed.Value.Bitmap, GameArtworkBitmapCache.TryGet(profile, null, 165, 44)?.Bitmap);
                var refreshed = GameArtworkBitmapCache.LoadLocal(resolver, profile, null, 165, 44);
                Assert.IsNotNull(refreshed);
                Assert.AreNotSame(warmed.Value.Bitmap, refreshed.Value.Bitmap);
                Assert.AreEqual(2, refreshed.Value.Bitmap.PixelWidth);
                Assert.AreSame(other, GameArtworkBitmapCache.Load(otherFile, 165));
            }
            finally
            {
                File.Delete(file);
                File.Delete(otherFile);
            }
        });
    }

    [TestMethod]
    public void GameSurfaces_RenderConsistentCardSizesWithShortAndFullRows()
    {
        RunIsolatedSta(nameof(GameSurfaces_RenderConsistentCardSizesWithShortAndFullRows), () =>
        {
            using var vm = new MainViewModel(new MockHardwareService());
            using var fixture = new MemoryStream(PortraitPngB);
            string artPath = Path.GetTempFileName();
            try
            {
                using (var target = File.OpenWrite(artPath))
                    fixture.CopyTo(target);
                vm.GameProfiles.Clear();
                vm.GameProfiles.Add(new GameProfile { Id = "one", DisplayName = "First game with a long name", CustomArtworkPath = artPath });

                using var resolver = new GameArtworkService();
                var warmed = GameArtworkBitmapCache.LoadLocal(resolver, vm.GameProfiles[0], null, 330, 88);
                Assert.IsNotNull(warmed);
                var games = new GamesWindow { DataContext = vm, ShowActivated = false, ShowInTaskbar = false };
                var launcher = new QuickGamingWindow(vm) { ShowActivated = false };
                try
                {
                    var openClock = Stopwatch.StartNew();
                    games.Show();
                    games.UpdateLayout();
                    double gamesOpenMilliseconds = openClock.Elapsed.TotalMilliseconds;
                    openClock.Restart();
                    launcher.Show();
                    launcher.UpdateLayout();
                    double launcherOpenMilliseconds = openClock.Elapsed.TotalMilliseconds;
                    var firstGamesCard = VisibleCards(games).Single();
                    var firstLauncherCard = VisibleCards(launcher).Single();
                    Assert.AreSame(warmed.Value.Bitmap, (firstGamesCard.DataContext as GameCardItem)?.Artwork);
                    Assert.AreSame(warmed.Value.Bitmap, (firstLauncherCard.DataContext as GameCardItem)?.Artwork);
                    if (Environment.GetEnvironmentVariable("PREYSENSE_ARTWORK_TIMING_OUTPUT") is { Length: > 0 } timingPath)
                    {
                        File.WriteAllText(timingPath, FormattableString.Invariant(
                            $"Games Show+layout with warm artwork: {gamesOpenMilliseconds:F1} ms\nGame Launcher Show+layout with warm artwork: {launcherOpenMilliseconds:F1} ms\n"));
                    }
                    double singleWidth = firstLauncherCard.ActualWidth;
                    Assert.AreEqual(165d, singleWidth, 4);
                    Assert.AreEqual(singleWidth, firstGamesCard.ActualWidth, 4);
                    double cardCenter = firstLauncherCard.TranslatePoint(new Point(singleWidth / 2, 0), launcher).X;
                    Assert.AreEqual(launcher.ActualWidth / 2, cardCenter, 8);
                    Assert.AreEqual(singleWidth * 1.5, firstLauncherCard.ActualHeight, 2);
                    Assert.AreEqual("First game with a long name",
                        System.Windows.Automation.AutomationProperties.GetName(firstLauncherCard));
                    WaitForArtwork(firstLauncherCard);
                    Capture(launcher, "LauncherOne");

                    for (int i = 2; i <= 5; i++)
                        vm.GameProfiles.Add(new GameProfile { Id = $"game-{i}", DisplayName = $"Game {i}", CustomArtworkPath = artPath });
                    games.UpdateLayout();
                    launcher.UpdateLayout();
                    var gamesCards = VisibleCards(games).ToArray();
                    Assert.HasCount(5, gamesCards);
                    Assert.HasCount(1, gamesCards.Select(card => card.TranslatePoint(new Point(), games).Y).Distinct());
                    Assert.AreEqual(singleWidth, VisibleCards(launcher).First().ActualWidth, 2);
                    WaitForArtwork(gamesCards[0]);
                    WaitForArtwork(VisibleCards(launcher).First());
                    Capture(games, "Games");
                    Capture(launcher, "Launcher");
                    var configuration = new GameConfigWindow(vm, vm.GameProfiles[0])
                    {
                        ShowActivated = false,
                        ShowInTaskbar = false
                    };
                    try
                    {
                        configuration.Show();
                        configuration.UpdateLayout();
                        var preview = VisibleCards(configuration).Single();
                        Assert.IsTrue(preview.IsPreview);
                        Assert.AreEqual(88d, preview.ActualWidth, 1);
                        Assert.AreEqual(132d, preview.ActualHeight, 1);
                        WaitForArtwork(preview);
                        Capture(configuration, "Configuration");
                    }
                    finally { configuration.Close(); }
                }
                finally
                {
                    launcher.Close();
                    games.Close();
                }
            }
            finally { File.Delete(artPath); }
        });
    }

    private static IEnumerable<PortraitGameCard> VisibleCards(DependencyObject element)
    {
        if (element is PortraitGameCard { IsVisible: true } card)
            yield return card;
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(element); i++)
        {
            foreach (var child in VisibleCards(VisualTreeHelper.GetChild(element, i)))
                yield return child;
        }
    }

    private static void AssertWheelMovesOneRow(ScrollViewer viewer)
    {
        var presenter = (ScrollContentPresenter)viewer.Template.FindName("PART_ScrollContentPresenter", viewer);
        var rows = (ItemsPresenter)presenter.Content;
        var translation = (TranslateTransform)rows.RenderTransform;
        viewer.ScrollToVerticalOffset(1);
        viewer.UpdateLayout();
        Assert.AreEqual(1d, viewer.VerticalOffset);
        Assert.IsFalse(translation.HasAnimatedProperties, "Programmatic row changes should not animate.");
        viewer.ScrollToTop();
        viewer.UpdateLayout();

        foreach (int offset in new[] { 1, 0 })
        {
            viewer.RaiseEvent(new System.Windows.Input.MouseWheelEventArgs(
                System.Windows.Input.Mouse.PrimaryDevice, 0, offset == 1 ? -120 : 120)
            {
                RoutedEvent = System.Windows.Input.Mouse.MouseWheelEvent
            });
            viewer.UpdateLayout();
            Assert.AreEqual((double)offset, viewer.VerticalOffset);
            Assert.AreEqual(Motion.IsAllowed(viewer), translation.HasAnimatedProperties);
        }

        var scrollbar = (System.Windows.Controls.Primitives.ScrollBar)viewer.Template.FindName("PART_VerticalScrollBar", viewer);
        scrollbar.RaiseEvent(new System.Windows.Controls.Primitives.ScrollEventArgs(
            System.Windows.Controls.Primitives.ScrollEventType.ThumbTrack, 1d)
        {
            RoutedEvent = System.Windows.Controls.Primitives.ScrollBar.ScrollEvent
        });
        viewer.ScrollToVerticalOffset(1);
        viewer.UpdateLayout();
        Assert.AreEqual(Motion.IsAllowed(viewer), translation.HasAnimatedProperties);
        viewer.ScrollToTop();
        viewer.UpdateLayout();
    }

    private static void WaitForArtwork(PortraitGameCard card)
    {
        if (card.DataContext is GameCardItem { HasArtwork: true })
            return;

        var frame = new System.Windows.Threading.DispatcherFrame();
        var timer = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromMilliseconds(16) };
        var deadline = Stopwatch.StartNew();
        timer.Tick += (_, _) =>
            frame.Continue = card.DataContext is not GameCardItem { HasArtwork: true } &&
                deadline.Elapsed < TimeSpan.FromSeconds(3);
        timer.Start();
        try { System.Windows.Threading.Dispatcher.PushFrame(frame); }
        finally { timer.Stop(); }
        Assert.IsTrue(card.DataContext is GameCardItem { HasArtwork: true }, "The portrait fixture should render.");
    }

    private static void Capture(Window window, string name)
    {
        string? directory = Environment.GetEnvironmentVariable("PREYSENSE_GAME_CARD_CAPTURE_DIRECTORY");
        if (string.IsNullOrWhiteSpace(directory))
            return;
        var content = (FrameworkElement)window.Content;
        var bitmap = new RenderTargetBitmap((int)content.ActualWidth, (int)content.ActualHeight, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(content);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using var output = File.Create(Path.Combine(directory, name + ".png"));
        encoder.Save(output);
    }

    [TestMethod]
    public void GameSurfacesUseTheSameArtworkOnlyPortraitCard()
    {
        string root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        string frontend = Path.Combine(root, "PreySense.Frontend");
        foreach (string view in new[] { "GamesWindow", "QuickGamingWindow", "GameConfigWindow" })
        {
            var document = XDocument.Load(Path.Combine(frontend, "Views", view + ".xaml"));
            var cards = document.Descendants().Where(e => e.Name.LocalName == "PortraitGameCard").ToArray();
            Assert.IsNotEmpty(cards, view);
            Assert.IsFalse(cards.Any(card => card.Attribute("ContextMenu") is not null ||
                card.Elements().Any(e => e.Name.LocalName == "PortraitGameCard.ContextMenu")), view);
            if (view != "GameConfigWindow")
            {
                XNamespace xaml = "http://schemas.microsoft.com/winfx/2006/xaml";
                Assert.IsTrue(document.Descendants().Any(e => e.Name.LocalName == "ContextMenu" &&
                    (string?)e.Attribute(xaml + "Key") == "LibraryImportMenu"), view);
            }
        }

        var shared = XDocument.Load(Path.Combine(frontend, "Controls", "PortraitGameCard.xaml"));
        foreach (string state in new[] { "IsCardHovered", "IsCardNavigationFocused" })
        {
            var trigger = shared.Descendants().Single(e => e.Name.LocalName == "MultiDataTrigger" &&
                e.Elements().Any(setter => (string?)setter.Attribute("Property") == "controls:PortraitGameCard." + state));
            var conditions = trigger.Descendants().Where(e => e.Name.LocalName == "Condition")
                .Select(e => (string?)e.Attribute("Binding") ?? string.Empty).ToArray();
            Assert.IsTrue(conditions.Any(binding => binding.Contains("IsActive") && binding.Contains("AncestorType=Window")), state);
            if (state == "IsCardNavigationFocused")
                Assert.IsTrue(conditions.Any(binding => binding.Contains("DashboardNavigationFocus.IsKeyboardNavigationActive")), state);
        }

        var frame = shared.Descendants().Single(e => e.Name.LocalName == "GameArtworkFrame");
        Assert.AreEqual("True", (string?)frame.Attribute("IsPortrait"));
        Assert.AreEqual("165", (string?)shared.Root!.Attribute("MaxWidth"));
        var titleBlock = frame.Descendants().Single(e => e.Name.LocalName == "TextBlock");
        Assert.AreEqual("{Binding DisplayName}", (string?)titleBlock.Attribute("Text"));
        Assert.IsFalse(frame.Descendants().Any(e => (string?)e.Attribute("Click") == "LaunchClicked" && e.Attribute("Width") is not null));
        Assert.IsFalse(frame.Descendants().Any(e => (string?)e.Attribute("Property") == "services:Motion.SlideUpVisible"));
        Assert.IsTrue(frame.Descendants().Any(e => (string?)e.Attribute(XName.Get("Name", "http://schemas.microsoft.com/winfx/2006/xaml")) == "ConfigureButton"));
    }

    [TestMethod]
    public void PortraitGameCard_ConfigureAndFavoriteDoNotTriggerLaunch()
    {
        RunIsolatedSta(nameof(PortraitGameCard_ConfigureAndFavoriteDoNotTriggerLaunch), () =>
        {
            var card = new PortraitGameCard
            {
                AutomationPrefix = "Games",
                DataContext = new GameCardItem(new GameProfile { Id = "cover", DisplayName = "A full game title" })
            };
            int launches = 0, configures = 0, favorites = 0;
            card.LaunchRequested += (_, _) => launches++;
            card.ConfigureRequested += (sender, _) =>
            {
                Assert.AreSame(card, sender);
                configures++;
            };
            card.FavoriteRequested += (_, _) => favorites++;

            var configureBtn = (Button)card.FindName("ConfigureButton");
            var favoriteBtn = (Button)card.FindName("FavoriteButton");
            var coverBtn = (Button)card.FindName("CoverButton");
            Assert.IsNull(configureBtn.ToolTip);
            Assert.IsNotNull(System.Windows.Data.BindingOperations.GetMultiBindingExpression(
                configureBtn, System.Windows.Automation.AutomationProperties.AutomationIdProperty));
            Assert.IsNotNull(coverBtn.GetBindingExpression(FrameworkElement.ToolTipProperty));

            foreach (var size in new[] { new Size(120, 180), new Size(160, 240), new Size(165, 248) })
            {
                card.Measure(size);
                card.Arrange(new Rect(size));
                card.UpdateLayout();
                card.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.DataBind);
                Assert.AreEqual(card.ActualWidth, coverBtn.ActualWidth, 0.5,
                    $"Launch hit target must span the full card width at {size.Width}x{size.Height}.");
                Assert.AreEqual(card.ActualHeight, coverBtn.ActualHeight, 0.5,
                    $"Launch hit target must span the full card height at {size.Width}x{size.Height} (not the 34px action-button default).");
                var coverOrigin = coverBtn.TranslatePoint(new Point(), card);
                Assert.AreEqual(0d, coverOrigin.X, 0.5, $"Cover must start at the left edge for {size.Width}x{size.Height}.");
                Assert.AreEqual(0d, coverOrigin.Y, 0.5, $"Cover must start at the top edge for {size.Width}x{size.Height}.");
                Assert.AreEqual(card.ActualWidth, coverOrigin.X + coverBtn.ActualWidth, 0.5,
                    $"Cover must reach the right edge for {size.Width}x{size.Height}.");
                Assert.AreEqual(card.ActualHeight, coverOrigin.Y + coverBtn.ActualHeight, 0.5,
                    $"Cover must reach the bottom edge for {size.Width}x{size.Height}.");
            }

            Assert.AreEqual(0d, favoriteBtn.Opacity);
            Assert.IsFalse(favoriteBtn.IsHitTestVisible);
            var game = (GameCardItem)card.DataContext;
            game.Profile.IsFavorite = true;
            game.RefreshFavorite();
            Assert.AreEqual(1d, favoriteBtn.Opacity);
            Assert.IsTrue(favoriteBtn.IsHitTestVisible);
            game.Profile.IsFavorite = false;
            game.RefreshFavorite();
            Assert.AreEqual(0d, favoriteBtn.Opacity);
            Assert.IsFalse(favoriteBtn.IsHitTestVisible);

            configureBtn.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent, configureBtn));
            Assert.AreEqual(1, configures);
            Assert.AreEqual(0, launches);

            favoriteBtn.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent, favoriteBtn));
            Assert.AreEqual(1, favorites);
            Assert.AreEqual(0, launches);

            coverBtn.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent, coverBtn));
            Assert.AreEqual(1, launches);
            coverBtn.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent, coverBtn));
            Assert.AreEqual(2, launches, "Each cover activation must request launch exactly once.");

            var rightClick = new MouseButtonEventArgs(Mouse.PrimaryDevice, 0, MouseButton.Right)
            {
                RoutedEvent = Mouse.PreviewMouseUpEvent
            };
            coverBtn.RaiseEvent(rightClick);
            Assert.IsTrue(rightClick.Handled);
            Assert.AreEqual(2, configures, "Right-clicking the cover must configure the game exactly once.");
            Assert.AreEqual(2, launches, "Right-click must not launch the game.");
            Assert.AreEqual(1, favorites);

            card.IsPreview = true;
            card.RaiseEvent(new MouseButtonEventArgs(Mouse.PrimaryDevice, 0, MouseButton.Right)
            {
                RoutedEvent = Mouse.PreviewMouseUpEvent
            });
            Assert.AreEqual(2, configures, "Preview cards must not open configuration.");
            Assert.AreEqual(2, launches);
        });
    }

    [TestMethod]
    public void QuickGamingWindow_GameTuningUsesFourSeparateSectionCards()
    {
        string root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        var xaml = XDocument.Load(Path.Combine(root, "PreySense.Frontend", "Views", "QuickGamingWindow.xaml"));
        var tuningPanel = xaml.Descendants().Single(e => (string?)e.Attribute(XName.Get("Name", "http://schemas.microsoft.com/winfx/2006/xaml")) == "TuningControls");
        Assert.AreEqual("StackPanel", tuningPanel.Name.LocalName);
        var cards = tuningPanel.Elements().Where(e => e.Name.LocalName == "Border").ToList();
        Assert.HasCount(4, cards);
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
            modelType.GetField("_showGameGpuPowerLimitControl", flags)!.SetValue(vm, true);
            modelType.GetProperty("GpuPowerCapState")!.SetValue(vm,
                new GpuPowerCapState("fixture", 140, null, null, true, 5));

            var game = new GameProfile
            {
                Id = "g-tune-init",
                DisplayName = "Init Game",
                ExecutablePath = @"C:\Games\init.exe",
                PowerMode = 5,
                ApplyCpuProcessorPolicy = false,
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
                var cpuPolicySwitch = (SettingSwitchRow)window.FindName("CpuProcessorPolicySwitch")!;
                var cpuLimitsSwitch = (SettingSwitchRow)window.FindName("CpuLimitsSwitch")!;
                var gpuLimitsSwitch = (SettingSwitchRow)window.FindName("GpuLimitsSwitch")!;
                var gpuRow = (SettingSliderRow)window.FindName("GpuRow")!;

                Assert.AreNotEqual(true, cpuPolicySwitch.IsChecked);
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

    [TestMethod]
    public void QuickGamingWindow_CentersAfterSizingToContent()
    {
        RunIsolatedSta(nameof(QuickGamingWindow_CentersAfterSizingToContent), () =>
        {
            using var vm = new MainViewModel(new MockHardwareService());
            vm.GameProfiles.Clear();
            foreach (int count in new[] { 0, 1, 4 })
            {
                while (vm.GameProfiles.Count < count)
                {
                    int index = vm.GameProfiles.Count + 1;
                    vm.GameProfiles.Add(new GameProfile
                    {
                        Id = $"game-{index}",
                        DisplayName = $"Game {index}",
                        ExecutablePath = $@"C:\Games\game{index}.exe"
                    });
                }

                var launcher = new QuickGamingWindow(vm) { ShowActivated = false };
                try
                {
                    new System.Windows.Interop.WindowInteropHelper(launcher).EnsureHandle();
                    Rect work = SystemParameters.WorkArea;
                    var dpi = VisualTreeHelper.GetDpi(launcher);
                    work.Scale(dpi.DpiScaleX, dpi.DpiScaleY);
                    PreySense.Frontend.MainWindow.ShowQuickGamingCentered(launcher, work);

                    var center = launcher.PointToScreen(new Point(launcher.ActualWidth / 2, launcher.ActualHeight / 2));
                    Assert.AreEqual(work.Left + work.Width / 2, center.X, 2, $"Horizontal center at {count} games.");
                    Assert.AreEqual(work.Top + work.Height / 2, center.Y, 2, $"Vertical center at {count} games.");
                }
                finally
                {
                    launcher.Close();
                }
            }
        });
    }

    [TestMethod]
    public void QuickGamingWindow_ScrollbarAndCardWidth_AcrossCountsAndFilter()
    {
        RunIsolatedSta(nameof(QuickGamingWindow_ScrollbarAndCardWidth_AcrossCountsAndFilter), () =>
        {
            using var vm = new MainViewModel(new MockHardwareService());
            vm.GameProfiles.Clear();
            var launcher = new QuickGamingWindow(vm) { ShowActivated = false };
            try
            {
                launcher.Show();
                launcher.UpdateLayout();
                var gameRows = (ListBox)launcher.FindName("GameRows");
                var searchBox = (TextBox)launcher.FindName("SearchBox");

                void AddGamesUpTo(int target)
                {
                    while (vm.GameProfiles.Count < target)
                    {
                        int i = vm.GameProfiles.Count + 1;
                        vm.GameProfiles.Add(new GameProfile
                        {
                            Id = $"game-{i}",
                            DisplayName = $"Game {i}",
                            ExecutablePath = $@"C:\Games\game{i}.exe"
                        });
                    }
                    launcher.UpdateLayout();
                }

                ScrollViewer GetScrollViewer() =>
                    FindVisualDescendants<ScrollViewer>(gameRows).First();

                double emptyHeight = launcher.ActualHeight;
                var empty = (FrameworkElement)launcher.FindName("EmptyLibraryPanel");
                Assert.AreEqual(Visibility.Visible, empty.Visibility);
                Assert.IsTrue(((Button)launcher.FindName("AddGameButton")).IsEnabled);
                double oneRowHeight = 0;
                double twoRowHeight = 0;
                foreach (int count in new[] { 1, 2, 3, 4, 6 })
                {
                    AddGamesUpTo(count);
                    if (count == 1) oneRowHeight = launcher.ActualHeight;
                    if (count == 4) twoRowHeight = launcher.ActualHeight;
                    Assert.AreEqual(count <= 3 ? oneRowHeight : twoRowHeight, launcher.ActualHeight, 3,
                        $"Unexpected launcher height at {count} games.");
                    if (count > 0)
                    {
                        Assert.AreEqual(Visibility.Collapsed, GetScrollViewer().ComputedVerticalScrollBarVisibility,
                            $"Scrollbar must be collapsed for {count} games.");
                        var cards = VisibleCards(launcher).ToArray();
                        Assert.HasCount(count, cards);
                        Assert.AreEqual(165d, cards[0].ActualWidth, 2, $"Card width shifted at {count} games.");
                    }
                }

                Assert.IsGreaterThan(240d, twoRowHeight - oneRowHeight);
                foreach (int count in new[] { 7, 12, 16 })
                {
                    AddGamesUpTo(count);
                    Assert.AreEqual(twoRowHeight, launcher.ActualHeight, 3,
                        $"Launcher height changed at {count} games.");
                    Assert.AreEqual(Visibility.Visible, GetScrollViewer().ComputedVerticalScrollBarVisibility,
                        $"Scrollbar must be visible for {count} games.");
                    var firstCard = VisibleCards(launcher).First();
                    if (count == 7)
                    {
                        int launches = 0;
                        RoutedEventHandler recordLaunch = (_, e) => { launches++; e.Handled = true; };
                        firstCard.LaunchRequested += recordLaunch;
                        var cover = (Button)firstCard.FindName("CoverButton");
                        cover.RaiseEvent(new System.Windows.Input.MouseButtonEventArgs(
                            System.Windows.Input.Mouse.PrimaryDevice, 0, System.Windows.Input.MouseButton.Left)
                        {
                            RoutedEvent = UIElement.MouseLeftButtonUpEvent
                        });
                        Assert.AreEqual(0, launches, "A stray release from a dismissed picker must not request launch.");
                        firstCard.LaunchRequested -= recordLaunch;
                    }
                    Assert.AreEqual(165d, firstCard.ActualWidth, 2, $"Card width shifted when scrollbar appeared at {count} games.");
                    var presenter = FindVisualDescendants<ScrollContentPresenter>(GetScrollViewer()).First();
                    foreach (var card in VisibleCards(launcher).Take(6))
                    {
                        var bounds = card.TransformToAncestor(presenter)
                            .TransformBounds(new Rect(new Point(), card.RenderSize));
                        Assert.IsTrue(bounds.Top >= -1 && bounds.Bottom <= presenter.ActualHeight + 1,
                            $"A card in the first two rows was clipped at {count} games.");
                    }
                    foreach (var card in VisibleCards(launcher).Skip(6))
                    {
                        var origin = card.TranslatePoint(new Point(), presenter);
                        Assert.IsGreaterThanOrEqualTo(presenter.ActualHeight - 1, origin.Y,
                            $"A third row was partially visible at {count} games.");
                    }
                }

                AssertWheelMovesOneRow(GetScrollViewer());
                searchBox.Text = "Game 12";
                launcher.UpdateLayout();
                Assert.AreEqual(oneRowHeight, launcher.ActualHeight, 3);
                Assert.AreEqual(Visibility.Collapsed, GetScrollViewer().ComputedVerticalScrollBarVisibility,
                    "Scrollbar must collapse when filtered results fit within 6 cards.");
                var filteredCards = VisibleCards(launcher).ToArray();
                Assert.HasCount(1, filteredCards);
                Assert.AreEqual(165d, filteredCards[0].ActualWidth, 2);
                searchBox.Clear();
                double originalMaxHeight = launcher.MaxHeight;
                launcher.MaxHeight = (oneRowHeight + twoRowHeight) / 2;
                launcher.UpdateLayout();
                Assert.AreEqual(oneRowHeight, launcher.ActualHeight, 3);
                Assert.AreEqual(Visibility.Visible, GetScrollViewer().ComputedVerticalScrollBarVisibility);
                launcher.MaxHeight = originalMaxHeight;
                while (vm.GameProfiles.Count > 3)
                    vm.GameProfiles.RemoveAt(vm.GameProfiles.Count - 1);
                launcher.UpdateLayout();
                Assert.AreEqual(oneRowHeight, launcher.ActualHeight, 3);
                vm.GameProfiles.Clear();
                launcher.UpdateLayout();
                Assert.AreEqual(emptyHeight, launcher.ActualHeight, 3);
                Assert.AreEqual(Visibility.Visible, empty.Visibility);
            }
            finally
            {
                launcher.Close();
            }

            // Verify GamesWindow content height fits whole portrait rows (prefer 3) with no partial next row.
            vm.GameProfiles.Clear();
            var gamesWin = new GamesWindow { DataContext = vm, ShowActivated = false, ShowInTaskbar = false };
            try
            {
                gamesWin.Show();
                gamesWin.UpdateLayout();
                var rowsControl = (ItemsControl)gamesWin.FindName("GameRowsControl");
                var libraryViewport = (GamesLibraryViewport)gamesWin.FindName("LibraryViewport");
                var gamesScroll = FindVisualDescendants<ScrollViewer>(rowsControl).First();
                var gamesSearch = (TextBox)gamesWin.FindName("SearchBox");
                Assert.IsGreaterThan(0, libraryViewport.ActualHeight, "Library viewport must measure after Show.");
                int fittedRows = GamesLibraryViewport.FitVisibleRows(libraryViewport.ActualHeight, libraryViewport.RowHeight);
                Assert.IsInRange(1, GamesLibraryViewport.PreferredVisibleRows, fittedRows);
                double expectedViewport = fittedRows * libraryViewport.RowHeight;
                Assert.AreEqual(expectedViewport, libraryViewport.ActualHeight, 2,
                    "Library viewport must size to a whole number of portrait rows.");
                double expectedGamesHeight = gamesWin.ActualHeight;
                string[] covers = Environment.GetEnvironmentVariable("PREYSENSE_GAME_CARD_COVER_DIRECTORY") is { } coversDirectory
                    ? Directory.GetFiles(coversDirectory, "*.jpg", SearchOption.AllDirectories)
                    : [];

                foreach (int count in new[] { 0, 1, 6, 12, 15, 16, 23 })
                {
                    while (vm.GameProfiles.Count < count)
                    {
                        int i = vm.GameProfiles.Count + 1;
                        vm.GameProfiles.Add(new GameProfile
                        {
                            Id = $"g-win-{i}",
                            DisplayName = $"Game {i}",
                            ExecutablePath = $@"C:\Games\game{i}.exe",
                            CustomArtworkPath = covers.Length > 0 ? covers[(i - 1) % covers.Length] : null
                        });
                    }
                    gamesWin.UpdateLayout();
                    Assert.AreEqual(expectedGamesHeight, gamesWin.ActualHeight, 2,
                        $"GamesWindow height changed at {count} games.");
                    Assert.AreEqual(expectedViewport, libraryViewport.ActualHeight, 1.5,
                        $"Library viewport drifted at {count} games.");
                    gamesWin.UpdateLayout();
                    int capacity = fittedRows * 5;
                    bool needsScroll = count > capacity;
                    Assert.AreEqual(needsScroll ? Visibility.Visible : Visibility.Collapsed,
                        gamesScroll.ComputedVerticalScrollBarVisibility,
                        $"GamesWindow scrollbar mismatch at {count} games (fittedRows={fittedRows}, capacity={capacity}).");

                    AssertCompleteGameRows(gamesScroll, rowsControl, Math.Min(count, capacity));
                    if (count == 23 && Environment.GetEnvironmentVariable("PREYSENSE_GAME_CARD_CAPTURE_DIRECTORY") is { Length: > 0 })
                    {
                        if (covers.Length > 0)
                            foreach (var card in VisibleCards(gamesWin)) WaitForArtwork(card);
                        Capture(gamesWin, "Games-Scrollbar");
                    }
                }

                var settings = (System.Windows.Controls.Primitives.Popup)gamesWin.FindName("LibrarySettingsPopup");
                var gear = (Button)gamesWin.FindName("BtnLibrarySettings");
                Assert.AreSame(gear, settings.PlacementTarget);
                for (int toggle = 0; toggle < 4; toggle++)
                {
                    gear.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                    gamesWin.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                    gamesWin.UpdateLayout();
                    Assert.AreEqual(toggle % 2 == 0, settings.IsOpen);
                    Assert.AreEqual(expectedGamesHeight, gamesWin.ActualHeight, 2);
                    Assert.AreEqual(expectedViewport, libraryViewport.ActualHeight, 1.5);
                    Assert.AreEqual(fittedRows, GamesLibraryViewport.FitVisibleRows(libraryViewport.ActualHeight, libraryViewport.RowHeight));
                    Assert.IsLessThanOrEqualTo(gamesWin.MaxHeight, gamesWin.ActualHeight);
                }
                AssertCompleteGameRows(gamesScroll, rowsControl, fittedRows * 5);
                AssertWheelMovesOneRow(gamesScroll);

                gamesSearch.Text = "Game 16";
                gamesWin.UpdateLayout();
                Assert.AreEqual(expectedGamesHeight, gamesWin.ActualHeight, 2);
                Assert.AreEqual(Visibility.Collapsed, gamesScroll.ComputedVerticalScrollBarVisibility);
            }
            finally
            {
                gamesWin.Close();
            }
        });
    }

    [TestMethod]
    [DataRow(1.0)]
    [DataRow(1.25)]
    [DataRow(1.5)]
    [DataRow(2.0)]
    public void GamesViewportFitsWholePixelAlignedRows(double scale)
    {
        double row = GamesLibraryViewport.RowHeightForDpi(scale);
        Assert.AreEqual(Math.Ceiling(row * scale - 0.0001), row * scale, 0.0001);
        Assert.AreEqual(3, GamesLibraryViewport.FitVisibleRows(3 * row, row));
        Assert.AreEqual(2, GamesLibraryViewport.FitVisibleRows(3 * row - 1 / scale, row));
        Assert.AreEqual(1, GamesLibraryViewport.FitVisibleRows(2 * row - 1 / scale, row));
        Assert.AreEqual(0, GamesLibraryViewport.FitVisibleRows(row - 1 / scale, row));
    }

    private static void AssertCompleteGameRows(ScrollViewer scroll, ItemsControl rows, int expectedCards)
    {
        var presenter = FindVisualDescendants<ScrollContentPresenter>(scroll).First();
        var visibleBounds = VisibleCards(rows)
            .Select(card => card.TransformToAncestor(presenter).TransformBounds(new Rect(new Point(), card.RenderSize)))
            .Where(bounds => bounds.Bottom > 0.5 && bounds.Top < presenter.ActualHeight - 0.5)
            .ToArray();
        Assert.HasCount(expectedCards, visibleBounds);
        foreach (var bounds in visibleBounds)
            Assert.IsTrue(bounds.Top >= -0.5 && bounds.Bottom <= presenter.ActualHeight + 0.5,
                "All visible covers must fit without clipping.");
    }

    private static IEnumerable<T> FindVisualDescendants<T>(DependencyObject root) where T : DependencyObject
    {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is T match)
                yield return match;
            foreach (var nested in FindVisualDescendants<T>(child))
                yield return nested;
        }
    }
}
