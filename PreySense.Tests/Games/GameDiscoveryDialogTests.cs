using System.Windows;
using System.Windows.Threading;
using PreySense.Core.Games;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;
using PreySense.Mode;

namespace PreySense.Tests.Games;

[TestClass]
public class GameDiscoveryDialogTests
{
    [TestMethod]
    public void StoreImportDialog_MaintainsExpectedWidthAndWorkAreaBounds() => WpfTestApplication.Invoke(() =>
    {
        var app = Application.Current!;
        var frontend = typeof(PreySense.Frontend.App).Assembly;
        var added = new List<ResourceDictionary>();
        foreach (string path in new[] { "Styles/Colors.xaml", "Styles/Typography.xaml", "Styles/Spacing.xaml", "Styles/LucideIcons.xaml", "Styles/Controls.xaml" })
        {
            var dict = (ResourceDictionary)Application.LoadComponent(
                new Uri($"/{frontend.GetName().Name};component/{path}", UriKind.Relative));
            app.Resources.MergedDictionaries.Add(dict);
            added.Add(dict);
        }

        try
        {
            PreySense.Frontend.Services.LocalizationService.SetLanguage("en-US", persist: false);
            using var vm = new MainViewModel(new MockHardwareService());
            double expectedMaxWidth = Math.Min(620d, Math.Max(200d, SystemParameters.WorkArea.Width - 16d));

            // 1. Populated store import with long game titles/paths and many items
            var manyProfiles = Enumerable.Range(1, 30)
                .Select(i => new GameProfile
                {
                    DisplayName = $"A Very Long Game Title #{i} That Should Not Expand The Dialog Beyond Its Fixed Width",
                    ExecutablePath = $@"C:\Program Files (x86)\Steam\steamapps\common\AVeryLongGameDirectoryName_{i}\Binaries\Win64\Game-Win64-Shipping.exe",
                    InstallDirectory = $@"C:\Program Files (x86)\Steam\steamapps\common\AVeryLongGameDirectoryName_{i}",
                    Store = i % 2 == 0 ? GameStorePlatform.Steam : GameStorePlatform.Epic
                })
                .ToArray();

            var discovery = new GameStoreDiscovery(new Dictionary<GameStorePlatform, Func<CancellationToken, Task<IReadOnlyList<GameProfile>>>>
            {
                [GameStorePlatform.Steam] = _ => Task.FromResult<IReadOnlyList<GameProfile>>(manyProfiles)
            });

            var dialog = new GameDiscoveryDialog(GameDiscoveryMode.StoreImport, vm, null, discovery)
            {
                ShowActivated = false
            };
            dialog.Show();
            try
            {
                PumpUntil(app.Dispatcher, () => ((FrameworkElement)dialog.FindName("ResultsPanel")).Visibility == Visibility.Visible);
                dialog.UpdateLayout();

                var resultsPanel = (FrameworkElement)dialog.FindName("ResultsPanel");
                Assert.AreEqual(Visibility.Visible, resultsPanel.Visibility);
                Assert.AreEqual(expectedMaxWidth, dialog.Width, 1.0);
                Assert.AreEqual(expectedMaxWidth, dialog.ActualWidth, 1.0);
                Assert.AreEqual(expectedMaxWidth, dialog.MaxWidth, 1.0);
                Assert.AreEqual(Math.Min(480d, expectedMaxWidth), dialog.MinWidth, 1.0);
                Assert.IsLessThanOrEqualTo(560d, dialog.MaxHeight);
                Assert.IsLessThanOrEqualTo(560d, dialog.ActualHeight);
            }
            finally { dialog.Close(); }

            // 2. Empty store import
            var emptyDiscovery = new GameStoreDiscovery(new Dictionary<GameStorePlatform, Func<CancellationToken, Task<IReadOnlyList<GameProfile>>>>());
            var emptyDialog = new GameDiscoveryDialog(GameDiscoveryMode.StoreImport, vm, null, emptyDiscovery)
            {
                ShowActivated = false
            };
            emptyDialog.Show();
            try
            {
                PumpUntil(app.Dispatcher, () => ((FrameworkElement)emptyDialog.FindName("EmptyPanel")).Visibility == Visibility.Visible);
                emptyDialog.UpdateLayout();

                Assert.AreEqual(expectedMaxWidth, emptyDialog.Width, 1.0);
                Assert.AreEqual(expectedMaxWidth, emptyDialog.ActualWidth, 1.0);
                Assert.AreEqual(expectedMaxWidth, emptyDialog.MaxWidth, 1.0);
                Assert.IsLessThanOrEqualTo(560d, emptyDialog.ActualHeight);
            }
            finally { emptyDialog.Close(); }

            // 3. Folder scan mode
            var folderDialog = new GameDiscoveryDialog(GameDiscoveryMode.FolderScan, vm)
            {
                ShowActivated = false
            };
            folderDialog.Show();
            try
            {
                folderDialog.UpdateLayout();
                Assert.AreEqual(expectedMaxWidth, folderDialog.Width, 1.0);
                Assert.AreEqual(expectedMaxWidth, folderDialog.ActualWidth, 1.0);
                Assert.AreEqual(expectedMaxWidth, folderDialog.MaxWidth, 1.0);
            }
            finally { folderDialog.Close(); }
        }
        finally
        {
            foreach (var dict in added)
                app.Resources.MergedDictionaries.Remove(dict);
        }
    });

    private static void PumpUntil(Dispatcher dispatcher, Func<bool> condition)
    {
        var deadline = DateTime.UtcNow + TimeSpan.FromSeconds(5);
        while (DateTime.UtcNow < deadline && !condition())
        {
            var frame = new DispatcherFrame();
            var timer = new DispatcherTimer(DispatcherPriority.Background, dispatcher)
            {
                Interval = TimeSpan.FromMilliseconds(20)
            };
            timer.Tick += (_, _) =>
            {
                timer.Stop();
                frame.Continue = false;
            };
            timer.Start();
            Dispatcher.PushFrame(frame);
        }
        Assert.IsTrue(condition(), "Timed out waiting for discovery dialog state.");
    }
}
