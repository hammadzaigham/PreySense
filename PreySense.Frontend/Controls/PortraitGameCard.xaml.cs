using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Controls;

public partial class PortraitGameCard : UserControl
{
    private bool _isPressed;

    public static readonly DependencyProperty IsPreviewProperty = DependencyProperty.Register(
        nameof(IsPreview), typeof(bool), typeof(PortraitGameCard));

    public static readonly DependencyProperty AutomationPrefixProperty = DependencyProperty.Register(
        nameof(AutomationPrefix), typeof(string), typeof(PortraitGameCard));

    public static readonly DependencyProperty IsCardHoveredProperty = DependencyProperty.Register(
        nameof(IsCardHovered), typeof(bool), typeof(PortraitGameCard),
        new PropertyMetadata(false, (sender, args) =>
        {
            var card = (PortraitGameCard)sender;
            if (!(bool)args.NewValue) card._isPressed = false;
            card.UpdateCardScale();
        }));

    public static readonly DependencyProperty IsCardNavigationFocusedProperty = DependencyProperty.Register(
        nameof(IsCardNavigationFocused), typeof(bool), typeof(PortraitGameCard));

    public bool IsCardHovered
    {
        get => (bool)GetValue(IsCardHoveredProperty);
        set => SetValue(IsCardHoveredProperty, value);
    }
    public bool IsCardNavigationFocused
    {
        get => (bool)GetValue(IsCardNavigationFocusedProperty);
        set => SetValue(IsCardNavigationFocusedProperty, value);
    }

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

    public PortraitGameCard()
    {
        InitializeComponent();
        PreviewMouseLeftButtonDown += (_, _) => { if (IsCardHovered) { _isPressed = true; UpdateCardScale(); } };
        PreviewMouseLeftButtonUp += (_, _) => { if (_isPressed) { _isPressed = false; UpdateCardScale(); } };
        LostMouseCapture += (_, _) => { if (_isPressed) { _isPressed = false; UpdateCardScale(); } };
        Loaded += (_, _) => UpdateCardScale(immediate: true);
        DataContextChanged += (_, _) => ResetCardScale();
        Unloaded += (_, _) => ResetCardScale(isUnloading: true);
    }

    private void ResetCardScale(bool isUnloading = false)
    {
        _isPressed = false;
        UpdateCardScale(immediate: true, isUnloading: isUnloading);
    }

    private void UpdateCardScale(bool immediate = false, bool isUnloading = false)
    {
        if (ArtworkScaleTransform is null) return;
        bool isWindowActive = Window.GetWindow(this)?.IsActive == true;
        bool hovered = !isUnloading && IsLoaded && IsCardHovered && isWindowActive;
        double target = hovered ? (_isPressed ? 0.98 : 1.025) : 1.0;
        if (immediate || !isWindowActive || !Motion.IsAllowed(this))
        {
            ArtworkScaleTransform.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            ArtworkScaleTransform.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            ArtworkScaleTransform.ScaleX = target;
            ArtworkScaleTransform.ScaleY = target;
            return;
        }
        var animation = new DoubleAnimation(target, _isPressed ? Motion.Press : Motion.Hover) { EasingFunction = Motion.EaseOut };
        ArtworkScaleTransform.BeginAnimation(ScaleTransform.ScaleXProperty, animation, HandoffBehavior.SnapshotAndReplace);
        ArtworkScaleTransform.BeginAnimation(ScaleTransform.ScaleYProperty, animation, HandoffBehavior.SnapshotAndReplace);
    }

    private void CoverToolTipOpening(object sender, ToolTipEventArgs e)
    {
        if (CardTitle.ActualWidth <= 0 || string.IsNullOrEmpty(CardTitle.Text))
        {
            e.Handled = true;
            return;
        }

        var title = new FormattedText(CardTitle.Text, CultureInfo.CurrentUICulture, CardTitle.FlowDirection,
            new Typeface(CardTitle.FontFamily, CardTitle.FontStyle, CardTitle.FontWeight, CardTitle.FontStretch),
            CardTitle.FontSize, Brushes.White, null, TextOptions.GetTextFormattingMode(CardTitle),
            VisualTreeHelper.GetDpi(CardTitle).PixelsPerDip)
        {
            MaxTextWidth = CardTitle.ActualWidth,
            LineHeight = CardTitle.LineHeight,
            Trimming = TextTrimming.None
        };
        e.Handled = title.Height <= CardTitle.MaxHeight;
    }

    private void FrameSizeChanged(object sender, SizeChangedEventArgs e)
    {
        var frame = (GameArtworkFrame)sender;
        double radius = frame.CornerRadius.TopLeft;
        var clip = new RectangleGeometry(new Rect(e.NewSize), radius, radius);
        clip.Freeze();
        frame.Clip = clip;
    }

    protected override void OnPreviewKeyDown(KeyEventArgs e)
    {
        base.OnPreviewKeyDown(e);
        if (IsPreview || e.Handled)
            return;

        if (e.Key is Key.Enter or Key.Space &&
            e.OriginalSource is not Button)
        {
            e.Handled = true;
            LaunchRequested?.Invoke(this, new RoutedEventArgs(Button.ClickEvent, this));
        }
    }

    protected override void OnPreviewMouseUp(MouseButtonEventArgs e)
    {
        base.OnPreviewMouseUp(e);
        if (!IsPreview && !e.Handled && e.ChangedButton == MouseButton.Right)
            ConfigureClicked(this, e);
    }

    private void LaunchClicked(object sender, RoutedEventArgs e) => LaunchRequested?.Invoke(this, e);
    private void ConfigureClicked(object sender, RoutedEventArgs e)
    {
        e.Handled = true;
        ConfigureRequested?.Invoke(this, e);
    }
    private void FavoriteClicked(object sender, RoutedEventArgs e)
    {
        e.Handled = true;
        FavoriteRequested?.Invoke(this, e);
    }
}
