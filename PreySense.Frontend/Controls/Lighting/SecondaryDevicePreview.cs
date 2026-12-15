using System;
using System.Collections.Generic;
using System.Collections.Specialized;
using System.ComponentModel;
using System.Diagnostics;
using System.Linq;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Controls.Lighting;

/// <summary>
/// Shared compact hardware preview for secondary lighting devices:
/// Turbo / Mode Key physical button, Cover Logo on a minimal laptop lid illustration,
/// and multi-segment Dynamic Light Bar.
/// </summary>
public sealed class SecondaryDevicePreview : FrameworkElement
{
    private readonly DispatcherTimer _animTimer;
    private readonly Stopwatch _clock = Stopwatch.StartNew();
    private readonly List<Rect> _segmentHitRects = [];
    private INotifyCollectionChanged? _subscribedCollection;
    private int _hoveredSegment = -1;

    public static readonly DependencyProperty DeviceKindProperty = DependencyProperty.Register(
        nameof(DeviceKind), typeof(SecondaryDevicePreviewKind), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(SecondaryDevicePreviewKind.CoverLogo, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty ColorHexProperty = DependencyProperty.Register(
        nameof(ColorHex), typeof(string), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata("#00AEC7", FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty BrightnessProperty = DependencyProperty.Register(
        nameof(Brightness), typeof(int), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(100, FrameworkPropertyMetadataOptions.AffectsRender, (d, _) => ((SecondaryDevicePreview)d).UpdateTimerState()));

    public static readonly DependencyProperty EffectModeProperty = DependencyProperty.Register(
        nameof(EffectMode), typeof(SecondaryPreviewEffectKind), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(SecondaryPreviewEffectKind.Static, FrameworkPropertyMetadataOptions.AffectsRender, (d, _) => ((SecondaryDevicePreview)d).UpdateTimerState()));

    public static readonly DependencyProperty SpeedProperty = DependencyProperty.Register(
        nameof(Speed), typeof(double), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(1.0, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty LedColorsProperty = DependencyProperty.Register(
        nameof(LedColors), typeof(IEnumerable<LightingLedEditor>), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender, OnLedColorsChanged));

    public static readonly DependencyProperty SelectedLedProperty = DependencyProperty.Register(
        nameof(SelectedLed), typeof(LightingLedEditor), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.BindsTwoWayByDefault | FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty SyncAllLedsProperty = DependencyProperty.Register(
        nameof(SyncAllLeds), typeof(bool), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty ShowInteractiveLedsProperty = DependencyProperty.Register(
        nameof(ShowInteractiveLeds), typeof(bool), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender, (d, _) => ((SecondaryDevicePreview)d).UpdateCursor()));

    public static readonly DependencyProperty IsNeoLogoProperty = DependencyProperty.Register(
        nameof(IsNeoLogo), typeof(bool), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender));

    public bool IsNeoLogo
    {
        get => (bool)GetValue(IsNeoLogoProperty);
        set => SetValue(IsNeoLogoProperty, value);
    }

    public SecondaryDevicePreviewKind DeviceKind
    {
        get => (SecondaryDevicePreviewKind)GetValue(DeviceKindProperty);
        set => SetValue(DeviceKindProperty, value);
    }

    public string ColorHex
    {
        get => (string)GetValue(ColorHexProperty);
        set => SetValue(ColorHexProperty, value);
    }

    public int Brightness
    {
        get => (int)GetValue(BrightnessProperty);
        set => SetValue(BrightnessProperty, value);
    }

    public SecondaryPreviewEffectKind EffectMode
    {
        get => (SecondaryPreviewEffectKind)GetValue(EffectModeProperty);
        set => SetValue(EffectModeProperty, value);
    }

    public double Speed
    {
        get => (double)GetValue(SpeedProperty);
        set => SetValue(SpeedProperty, value);
    }

    public IEnumerable<LightingLedEditor>? LedColors
    {
        get => (IEnumerable<LightingLedEditor>?)GetValue(LedColorsProperty);
        set => SetValue(LedColorsProperty, value);
    }

    public LightingLedEditor? SelectedLed
    {
        get => (LightingLedEditor?)GetValue(SelectedLedProperty);
        set => SetValue(SelectedLedProperty, value);
    }

    public bool SyncAllLeds
    {
        get => (bool)GetValue(SyncAllLedsProperty);
        set => SetValue(SyncAllLedsProperty, value);
    }

    public bool ShowInteractiveLeds
    {
        get => (bool)GetValue(ShowInteractiveLedsProperty);
        set => SetValue(ShowInteractiveLedsProperty, value);
    }

    public SecondaryDevicePreview()
    {
        _animTimer = new DispatcherTimer(DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(33) };
        _animTimer.Tick += (_, _) => InvalidateVisual();
        IsVisibleChanged += (_, _) => UpdateTimerState();
        Unloaded += (_, _) =>
        {
            _animTimer.Stop();
            DetachLedCollection();
        };
    }

    private static void OnLedColorsChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var self = (SecondaryDevicePreview)d;
        self.DetachLedCollection();
        if (e.NewValue is INotifyCollectionChanged ncc)
        {
            self._subscribedCollection = ncc;
            ncc.CollectionChanged += self.OnLedCollectionChanged;
        }
        self.AttachLedItems(e.NewValue as IEnumerable<LightingLedEditor>);
        self.InvalidateVisual();
    }

    private void OnLedCollectionChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        AttachLedItems(LedColors);
        InvalidateVisual();
    }

    private void AttachLedItems(IEnumerable<LightingLedEditor>? items)
    {
        if (items is null) return;
        foreach (var item in items)
        {
            item.PropertyChanged -= OnLedItemPropertyChanged;
            item.PropertyChanged += OnLedItemPropertyChanged;
        }
    }

    private void DetachLedCollection()
    {
        if (_subscribedCollection is not null)
        {
            _subscribedCollection.CollectionChanged -= OnLedCollectionChanged;
            _subscribedCollection = null;
        }
        if (LedColors is not null)
        {
            foreach (var item in LedColors)
                item.PropertyChanged -= OnLedItemPropertyChanged;
        }
    }

    private void OnLedItemPropertyChanged(object? sender, PropertyChangedEventArgs e) => InvalidateVisual();

    private void UpdateCursor() => Cursor = ShowInteractiveLeds ? Cursors.Hand : Cursors.Arrow;

    private void UpdateTimerState()
    {
        bool shouldAnimate = IsVisible
            && Brightness > 0
            && EffectMode is SecondaryPreviewEffectKind.Breathing or SecondaryPreviewEffectKind.Neon or SecondaryPreviewEffectKind.Animated;
        if (shouldAnimate)
        {
            if (!_animTimer.IsEnabled)
                _animTimer.Start();
        }
        else
        {
            _animTimer.Stop();
            InvalidateVisual();
        }
    }

    protected override Size MeasureOverride(Size availableSize)
    {
        double w = double.IsInfinity(availableSize.Width) ? 600 : Math.Max(320, availableSize.Width);
        return new Size(w, 168);
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        base.OnMouseMove(e);
        if (!ShowInteractiveLeds || DeviceKind != SecondaryDevicePreviewKind.LightBar)
            return;
        Point pos = e.GetPosition(this);
        int hovered = HitSegment(pos);
        if (hovered != _hoveredSegment)
        {
            _hoveredSegment = hovered;
            InvalidateVisual();
        }
    }

    protected override void OnMouseLeave(MouseEventArgs e)
    {
        base.OnMouseLeave(e);
        if (_hoveredSegment != -1)
        {
            _hoveredSegment = -1;
            InvalidateVisual();
        }
    }

    protected override void OnMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonDown(e);
        if (!ShowInteractiveLeds || DeviceKind != SecondaryDevicePreviewKind.LightBar || LedColors is null)
            return;
        int idx = HitSegment(e.GetPosition(this));
        if (idx < 0) return;
        var list = LedColors as IList<LightingLedEditor> ?? LedColors.ToList();
        if (idx < list.Count)
        {
            SelectedLed = list[idx];
            InvalidateVisual();
            e.Handled = true;
        }
    }

    private int HitSegment(Point pos)
    {
        for (int i = 0; i < _segmentHitRects.Count; i++)
        {
            if (_segmentHitRects[i].Contains(pos))
                return i;
        }
        return -1;
    }

    protected override void OnRender(DrawingContext dc)
    {
        base.OnRender(dc);
        _segmentHitRects.Clear();

        double w = ActualWidth > 0 ? ActualWidth : 600;
        double h = ActualHeight > 0 ? ActualHeight : 168;
        dc.DrawRectangle(Brushes.Transparent, null, new Rect(0, 0, w, h));

        var (color, level) = ResolveDisplayColorAndLevel();

        switch (DeviceKind)
        {
            case SecondaryDevicePreviewKind.TurboKey:
                RenderTurboKey(dc, w, h, color, level);
                break;
            case SecondaryDevicePreviewKind.CoverLogo:
                RenderCoverLogo(dc, w, h, color, level);
                break;
            default:
                RenderLightBar(dc, w, h, color, level);
                break;
        }
    }

    private (Color Color, double Level) ResolveDisplayColorAndLevel()
    {
        double bri = Math.Clamp(Brightness, 0, 100) / 100.0;
        if (EffectMode == SecondaryPreviewEffectKind.Off || bri <= 0.0)
            return (Colors.Black, 0.0);

        var parsed = LightingRgb.ParseOrDefault(ColorHex, LightingRgb.PredatorTeal);
        double t = _clock.Elapsed.TotalSeconds * Math.Clamp(Speed, 0.25, 3.0);

        return EffectMode switch
        {
            SecondaryPreviewEffectKind.Breathing => (
                parsed.ToMediaColor(),
                bri * (0.14 + 0.86 * (0.5 - 0.5 * Math.Cos(t * 2.2)))),
            SecondaryPreviewEffectKind.Neon or SecondaryPreviewEffectKind.Animated => (
                LightingRgb.FromHsv((t * 72.0) % 360.0).ToMediaColor(),
                bri),
            _ => (parsed.ToMediaColor(), bri)
        };
    }

    private void RenderTurboKey(DrawingContext dc, double w, double h, Color color, double level)
    {
        double cx = w * 0.5;
        double cy = h * 0.5;

        // Brushed perforated top deck surrounding the physical Mode / Turbo bar button
        var deckRect = new Rect(cx - 170, cy - 48, 340, 96);
        var deckBrush = new LinearGradientBrush(
            Color.FromRgb(26, 30, 38), Color.FromRgb(18, 21, 27), new Point(0, 0), new Point(0, 1));
        dc.DrawRoundedRectangle(deckBrush, new Pen(new SolidColorBrush(Color.FromRgb(40, 45, 56)), 1.0), deckRect, 10, 10);

        // Micro-perforated grill vents flanking left and right of the button
        var ventBrush = new SolidColorBrush(Color.FromRgb(11, 13, 17));
        for (int row = 0; row < 4; row++)
        {
            double dy = cy - 16.5 + row * 11.0;
            for (int col = 0; col < 7; col++)
            {
                double dxLeft = cx - 150 + col * 10.0;
                double dxRight = cx + 90 + col * 10.0;
                dc.DrawEllipse(ventBrush, null, new Point(dxLeft, dy), 1.25, 1.25);
                dc.DrawEllipse(ventBrush, null, new Point(dxRight, dy), 1.25, 1.25);
            }
        }

        // Recessed rectangular key well
        var wellRect = new Rect(cx - 72, cy - 19, 144, 38);
        dc.DrawRoundedRectangle(new SolidColorBrush(Color.FromRgb(9, 11, 15)),
            new Pen(new SolidColorBrush(Color.FromRgb(36, 41, 51)), 1.1), wellRect, 5, 5);

        // Ambient glow around the keycap when lit
        if (level > 0.01)
        {
            byte glowAlpha = (byte)Math.Clamp(Math.Round(level * 90), 0, 105);
            var radial = new RadialGradientBrush(
                Color.FromArgb(glowAlpha, color.R, color.G, color.B),
                Color.FromArgb(0, color.R, color.G, color.B));
            dc.DrawEllipse(radial, null, new Point(cx, cy), 92, 34);
        }

        // Low-profile wide rectangular button matching the chassis Mode/Turbo key
        var keyRect = new Rect(cx - 67, cy - 14.5, 134, 29);
        var keyBrush = new LinearGradientBrush(
            Color.FromRgb(37, 42, 51), Color.FromRgb(23, 27, 34), new Point(0, 0), new Point(0, 1));
        Color rimColor = level > 0.01
            ? Blend(Color.FromRgb(56, 63, 76), color, level * 0.42)
            : Color.FromRgb(50, 56, 68);
        dc.DrawRoundedRectangle(keyBrush, new Pen(new SolidColorBrush(rimColor), 1.2), keyRect, 3.5, 3.5);

        // Subtle inner top bevel
        dc.DrawLine(new Pen(new SolidColorBrush(Color.FromArgb(26, 255, 255, 255)), 0.9),
            new Point(keyRect.Left + 5, keyRect.Top + 1.4),
            new Point(keyRect.Right - 5, keyRect.Top + 1.4));

        // Centered horizontal LED slit inside the keycap
        var ledRect = new Rect(cx - 32, cy - 2.2, 64, 4.4);
        if (level > 0.01)
        {
            var barGlow = new RadialGradientBrush(
                Color.FromArgb((byte)Math.Clamp(Math.Round(level * 175), 0, 205), color.R, color.G, color.B),
                Color.FromArgb(0, color.R, color.G, color.B));
            dc.DrawEllipse(barGlow, null, new Point(cx, cy), 52, 16);

            Color ledFill = Blend(Color.FromRgb(28, 32, 40), Brighten(color, level), Math.Clamp(0.28 + level * 0.72, 0, 1));
            dc.DrawRoundedRectangle(new SolidColorBrush(ledFill), null, ledRect, 2.2, 2.2);

            var coreRect = new Rect(ledRect.Left + 5, cy - 1.0, ledRect.Width - 10, 2.0);
            Color coreColor = Blend(ledFill, Colors.White, 0.35 * level);
            dc.DrawRoundedRectangle(new SolidColorBrush(coreColor), null, coreRect, 1.0, 1.0);
        }
        else
        {
            dc.DrawRoundedRectangle(new SolidColorBrush(Color.FromRgb(42, 47, 57)), null, ledRect, 2.2, 2.2);
        }
    }

    private void RenderCoverLogo(DrawingContext dc, double w, double h, Color color, double level)
    {
        double cx = w * 0.5;
        double cy = h * 0.5;

        // Minimal laptop lid silhouette
        double lidW = 248;
        double lidH = 142;
        var lidRect = new Rect(cx - lidW * 0.5, cy - lidH * 0.5, lidW, lidH);

        var lidBrush = new LinearGradientBrush(
            Color.FromRgb(30, 34, 42), Color.FromRgb(18, 21, 27), new Point(0.2, 0), new Point(0.8, 1));
        var lidPen = new Pen(new SolidColorBrush(Color.FromRgb(49, 55, 68)), 1.2);
        dc.DrawRoundedRectangle(lidBrush, lidPen, lidRect, 10, 10);

        // Subtle inner lid chamfer bevel
        var innerRect = new Rect(lidRect.Left + 3, lidRect.Top + 3, lidRect.Width - 6, lidRect.Height - 6);
        dc.DrawRoundedRectangle(null, new Pen(new SolidColorBrush(Color.FromArgb(20, 255, 255, 255)), 0.8), innerRect, 8, 8);

        // Subtle hinge bar at the bottom of the lid
        var hingeRect = new Rect(cx - 56, lidRect.Bottom - 5, 112, 5);
        dc.DrawRoundedRectangle(new SolidColorBrush(Color.FromRgb(13, 15, 20)),
            new Pen(new SolidColorBrush(Color.FromRgb(40, 45, 56)), 0.8), hingeRect, 2, 2);

        // Soft glow behind the Predator emblem when lit
        Point emblemCenter = new(cx, cy - 4);
        if (level > 0.01)
        {
            byte outerAlpha = (byte)Math.Clamp(Math.Round(level * 80), 0, 95);
            byte innerAlpha = (byte)Math.Clamp(Math.Round(level * 130), 0, 150);
            dc.DrawEllipse(new RadialGradientBrush(
                Color.FromArgb(outerAlpha, color.R, color.G, color.B),
                Color.FromArgb(0, color.R, color.G, color.B)), null, emblemCenter, 62, 52);
            dc.DrawEllipse(new RadialGradientBrush(
                Color.FromArgb(innerAlpha, color.R, color.G, color.B),
                Color.FromArgb(0, color.R, color.G, color.B)), null, emblemCenter, 32, 30);
        }

        // Reuse the model-appropriate Predator cover logo emblem centered on the laptop lid
        var geom = IsNeoLogo ? RgbKeyboardLayout.PredatorNeoEmblemGeometry : RgbKeyboardLayout.PredatorEmblemGeometry;
        Rect bounds = geom.Bounds;
        double targetSize = 62.0;
        double scale = targetSize / Math.Max(bounds.Width, bounds.Height);

        Color emblemFill = level > 0.01
            ? Blend(Color.FromRgb(42, 47, 58), Brighten(color, level), Math.Clamp(0.28 + level * 0.72, 0, 1))
            : Color.FromRgb(46, 52, 63);
        Pen? emblemPen = level > 0.01
            ? new Pen(new SolidColorBrush(Blend(emblemFill, Colors.White, 0.25 * level)), 0.5)
            : new Pen(new SolidColorBrush(Color.FromRgb(64, 71, 84)), 0.5);

        dc.PushTransform(new TranslateTransform(
            emblemCenter.X - (bounds.Left + bounds.Width * 0.5) * scale,
            emblemCenter.Y - (bounds.Top + bounds.Height * 0.5) * scale));
        dc.PushTransform(new ScaleTransform(scale, scale));
        dc.DrawGeometry(new SolidColorBrush(emblemFill), emblemPen, geom);
        dc.Pop();
        dc.Pop();
    }

    private void RenderLightBar(DrawingContext dc, double w, double h, Color color, double level)
    {
        double cx = w * 0.5;
        double cy = h * 0.5;
        double housingW = Math.Min(560, w - 48);
        double housingH = 54;
        var housingRect = new Rect(cx - housingW * 0.5, cy - housingH * 0.5, housingW, housingH);

        dc.DrawRoundedRectangle(
            new LinearGradientBrush(Color.FromRgb(23, 27, 34), Color.FromRgb(16, 19, 25), new Point(0, 0), new Point(0, 1)),
            new Pen(new SolidColorBrush(Color.FromRgb(40, 45, 56)), 1.0),
            housingRect, 10, 10);

        var list = LedColors as IList<LightingLedEditor> ?? LedColors?.ToList();
        int count = list is { Count: > 0 } ? list.Count : 8;

        double barPadX = 16;
        double innerW = housingW - barPadX * 2;
        double gap = count > 1 ? Math.Min(6, innerW * 0.012) : 0;
        double segW = Math.Max(8, (innerW - gap * (count - 1)) / count);
        double segH = 22;
        double startX = housingRect.Left + barPadX;
        double segY = cy - segH * 0.5;
        double t = _clock.Elapsed.TotalSeconds * Math.Clamp(Speed, 0.25, 3.0);

        for (int i = 0; i < count; i++)
        {
            var segRect = new Rect(startX + i * (segW + gap), segY, segW, segH);
            _segmentHitRects.Add(segRect);

            Color segColor = color;
            double segLevel = level;
            if (level > 0.01)
            {
                if (EffectMode == SecondaryPreviewEffectKind.Animated)
                {
                    segColor = LightingRgb.FromHsv((t * 72.0 + (i / (double)Math.Max(1, count)) * 180.0) % 360.0).ToMediaColor();
                }
                else if (EffectMode == SecondaryPreviewEffectKind.Static && list is { Count: > 0 } && !SyncAllLeds)
                {
                    var itemColor = LightingRgb.ParseOrDefault(list[i].ColorHex, LightingRgb.PredatorTeal);
                    segColor = itemColor.ToMediaColor();
                }
            }

            if (segLevel > 0.01)
            {
                byte glowAlpha = (byte)Math.Clamp(Math.Round(segLevel * 120), 0, 145);
                dc.DrawEllipse(new RadialGradientBrush(
                    Color.FromArgb(glowAlpha, segColor.R, segColor.G, segColor.B),
                    Color.FromArgb(0, segColor.R, segColor.G, segColor.B)),
                    null,
                    new Point(segRect.Left + segRect.Width * 0.5, segRect.Top + segRect.Height * 0.5),
                    segW * 0.85, segH * 1.15);

                Color fill = Blend(Color.FromRgb(28, 32, 40), Brighten(segColor, segLevel), Math.Clamp(0.25 + segLevel * 0.75, 0, 1));
                dc.DrawRoundedRectangle(new SolidColorBrush(fill), null, segRect, 4, 4);
            }
            else
            {
                dc.DrawRoundedRectangle(new SolidColorBrush(Color.FromRgb(34, 38, 47)), null, segRect, 4, 4);
            }

            if (ShowInteractiveLeds && list is { Count: > 0 } && i < list.Count)
            {
                bool isSelected = ReferenceEquals(list[i], SelectedLed);
                bool isHovered = i == _hoveredSegment;
                if (isSelected)
                    dc.DrawRoundedRectangle(null, new Pen(Brushes.White, 1.8), segRect, 4, 4);
                else if (isHovered)
                    dc.DrawRoundedRectangle(null, new Pen(new SolidColorBrush(Color.FromArgb(180, 255, 255, 255)), 1.2), segRect, 4, 4);
            }
        }
    }

    private static Color Brighten(Color c, double level)
    {
        double f = Math.Clamp(0.35 + level * 0.65, 0.0, 1.0);
        return Color.FromRgb(
            (byte)Math.Clamp(Math.Round(c.R * f), 0, 255),
            (byte)Math.Clamp(Math.Round(c.G * f), 0, 255),
            (byte)Math.Clamp(Math.Round(c.B * f), 0, 255));
    }

    private static Color Blend(Color a, Color b, double t)
    {
        t = Math.Clamp(t, 0.0, 1.0);
        return Color.FromRgb(
            (byte)Math.Clamp(Math.Round(a.R + (b.R - a.R) * t), 0, 255),
            (byte)Math.Clamp(Math.Round(a.G + (b.G - a.G) * t), 0, 255),
            (byte)Math.Clamp(Math.Round(a.B + (b.B - a.B) * t), 0, 255));
    }
}
