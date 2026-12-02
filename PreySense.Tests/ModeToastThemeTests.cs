using System.Windows.Controls;
using System.Windows.Media;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;
using PreySense.Frontend.Views;

namespace PreySense.Tests;

[TestClass]
[TestCategory("UI")]
[DoNotParallelize]
public class ModeToastThemeTests
{
    [TestMethod]
    public void ExistingToastFollowsApplicationTheme()
    {
        WpfTestApplication.Invoke(() =>
        {
            var previous = ThemeManager.CurrentTheme;
            var toast = new ModeToastWindow();
            try
            {
                foreach (var theme in Enum.GetValues<ApplicationTheme>())
                {
                    ThemeManager.Apply(theme, persist: false);
                    var palette = ThemePalettes.Application(theme);
                    var surface = (Border)toast.FindName("ToastBorder");
                    var label = (TextBlock)toast.FindName("ModeLabel");
                    var icon = (System.Windows.Shapes.Path)toast.FindName("IconPathShape");
                    string expectedSurface = theme switch
                    {
                        ApplicationTheme.Light => "#F4FFFFFF",
                        ApplicationTheme.Glass when ThemeManager.IsGlassSupported => "#E00A0C10",
                        _ => palette.Surface
                    };
                    string expectedText = ThemeManager.IsGlassTheme ? "#F5F6FA" : palette.Text;
                    string expectedIcon = theme switch
                    {
                        ApplicationTheme.Dark or ApplicationTheme.Glass => "#E8ECF2",
                        ApplicationTheme.Light => "#1F242D",
                        _ => palette.Text
                    };

                    Assert.AreEqual(ColorConverter.ConvertFromString(expectedSurface), ((SolidColorBrush)surface.Background).Color, theme.ToString());
                    Assert.AreEqual(ColorConverter.ConvertFromString(expectedText), ((SolidColorBrush)label.Foreground).Color, theme.ToString());
                    Assert.AreEqual(ColorConverter.ConvertFromString(expectedIcon), ((SolidColorBrush)icon.Stroke).Color, theme.ToString());
                }
            }
            finally
            {
                toast.Close();
                ThemeManager.Apply(previous, persist: false);
            }
        });
    }
}
