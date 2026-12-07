using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media.Animation;

namespace PreySense.Frontend.Controls;

public partial class SettingProgressIndicator : UserControl
{
    public static readonly DependencyProperty StatusTextProperty = DependencyProperty.Register(
        nameof(StatusText), typeof(string), typeof(SettingProgressIndicator), new PropertyMetadata(string.Empty));

    public static readonly DependencyProperty IsActiveProperty = DependencyProperty.Register(
        nameof(IsActive), typeof(bool), typeof(SettingProgressIndicator), new PropertyMetadata(false, OnIsActiveChanged));

    public string StatusText
    {
        get => (string)GetValue(StatusTextProperty);
        set => SetValue(StatusTextProperty, value);
    }

    public bool IsActive
    {
        get => (bool)GetValue(IsActiveProperty);
        set => SetValue(IsActiveProperty, value);
    }

    public SettingProgressIndicator()
    {
        InitializeComponent();
        IsVisibleChanged += (_, _) => UpdateAnimation();
    }

    private static void OnIsActiveChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is SettingProgressIndicator indicator)
            indicator.UpdateAnimation();
    }

    private void TrackBorder_SizeChanged(object sender, SizeChangedEventArgs e) => UpdateAnimation();

    private void UpdateAnimation()
    {
        SegmentTransform.BeginAnimation(System.Windows.Media.TranslateTransform.XProperty, null);

        if (!IsActive || !IsVisible)
            return;

        double trackWidth = TrackBorder.ActualWidth;
        if (trackWidth <= 0)
            return;

        if (!SystemParameters.ClientAreaAnimation)
        {
            IndeterminateSegment.Width = trackWidth;
            SegmentTransform.X = 0;
            return;
        }

        double segmentWidth = Math.Clamp(trackWidth * 0.28, 64, 140);
        IndeterminateSegment.Width = segmentWidth;

        var animation = new DoubleAnimation
        {
            From = -segmentWidth,
            To = trackWidth,
            Duration = TimeSpan.FromMilliseconds(1250),
            RepeatBehavior = RepeatBehavior.Forever
        };

        SegmentTransform.BeginAnimation(System.Windows.Media.TranslateTransform.XProperty, animation);
    }
}
