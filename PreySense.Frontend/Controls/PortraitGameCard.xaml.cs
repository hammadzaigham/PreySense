using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;

namespace PreySense.Frontend.Controls;

public partial class PortraitGameCard : UserControl
{
    public static readonly DependencyProperty IsPreviewProperty = DependencyProperty.Register(
        nameof(IsPreview), typeof(bool), typeof(PortraitGameCard));

    public static readonly DependencyProperty AutomationPrefixProperty = DependencyProperty.Register(
        nameof(AutomationPrefix), typeof(string), typeof(PortraitGameCard));

    public bool IsPreview
    {
        get => (bool)GetValue(IsPreviewProperty);
        set => SetValue(IsPreviewProperty, value);
    }

    public string AutomationPrefix
    {
        get => (string)GetValue(AutomationPrefixProperty);
        set => SetValue(AutomationPrefixProperty, value);
    }

    public event RoutedEventHandler? LaunchRequested;
    public event RoutedEventHandler? ConfigureRequested;
    public event RoutedEventHandler? FavoriteRequested;

    public PortraitGameCard() => InitializeComponent();

    private void FrameSizeChanged(object sender, SizeChangedEventArgs e)
    {
        var frame = (GameArtworkFrame)sender;
        double radius = frame.CornerRadius.TopLeft;
        var clip = new RectangleGeometry(new Rect(e.NewSize), radius, radius);
        clip.Freeze();
        frame.Clip = clip;
    }

    private void CoverClicked(object sender, MouseButtonEventArgs e) => LaunchRequested?.Invoke(this, e);
    private void LaunchClicked(object sender, RoutedEventArgs e) => LaunchRequested?.Invoke(this, e);
    private void ConfigureClicked(object sender, RoutedEventArgs e) => ConfigureRequested?.Invoke(this, e);
    private void FavoriteClicked(object sender, RoutedEventArgs e) => FavoriteRequested?.Invoke(this, e);
}
