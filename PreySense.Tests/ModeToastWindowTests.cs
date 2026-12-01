using System.Windows;
using System.Windows.Threading;
using PreySense.Frontend.Views;

namespace PreySense.Tests;

[TestClass]
[TestCategory("UI")]
public class ModeToastWindowTests
{
    [TestMethod]
    public void FirstDisplayUsesTheSamePositionAsTheNextDisplay() => WpfTestApplication.Invoke(() =>
    {
        var app = Application.Current!;
        Window? previousMainWindow = app.MainWindow;
        var mainWindow = new Window { ShowActivated = false, ShowInTaskbar = false, Opacity = 0 };
        try
        {
            mainWindow.Show();
            app.MainWindow = mainWindow;

            ModeToastWindow.ShowConfirmedMode(0x01, "Balanced");
            app.Dispatcher.Invoke(() => { }, DispatcherPriority.Background);
            var toast = app.Windows.OfType<ModeToastWindow>().Single();
            double firstLeft = toast.Left;
            double firstTop = toast.Top;

            ModeToastWindow.ShowConfirmedMode(0x01, "Balanced");
            app.Dispatcher.Invoke(() => { }, DispatcherPriority.Background);

            Assert.AreEqual(toast.Left, firstLeft, 1.0, "First display should be horizontally centered.");
            Assert.AreEqual(toast.Top, firstTop, 1.0, "First display should have the same bottom offset.");
        }
        finally
        {
            ModeToastWindow.Shutdown();
            app.MainWindow = previousMainWindow;
            mainWindow.Close();
        }
    });
}
