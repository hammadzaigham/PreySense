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
using PreySense.Lighting;
using PreySense.Lighting.Audio;
using PreySense.Lighting.Engine;
using PreySense.Lighting.Layout;
using EngineFrame = PreySense.Lighting.Frame;
using EngineRgb = PreySense.Lighting.Rgb;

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
    private readonly ContinuousHeliosLightBarArtwork _continuousLightBarArtwork = new();
    private readonly EngineRgb[] _liveSyncedCells = new EngineRgb[EngineFrame.CellCount];
    private INotifyCollectionChanged? _subscribedCollection;
    private int _hoveredSegment = -1;
    private bool _hasLiveSyncedFrame;
    private string? _cachedEffectId;
    private IEffect? _cachedEffect;
    private EngineFrame? _previewFrame;
    private EngineRgb[]? _previewZones;
    private EngineRgb[]? _liveProjectedLeds;
    private DemoAudio? _previewAudio;
    private double _lastFrameTime;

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

    internal ContinuousHeliosLightBarArtwork ContinuousLightBarArtwork => _continuousLightBarArtwork;
    internal IReadOnlyList<Rect> SegmentHitRects => _segmentHitRects;

    public static readonly DependencyProperty IsNeoLogoProperty = DependencyProperty.Register(
        nameof(IsNeoLogo), typeof(bool), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty IsContinuousLightBarProperty = DependencyProperty.Register(
        nameof(IsContinuousLightBar), typeof(bool), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty SoftwareEffectIdProperty = DependencyProperty.Register(
        nameof(SoftwareEffectId), typeof(string), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender, (d, _) => ((SecondaryDevicePreview)d).OnSoftwareEffectChanged()));

    public static readonly DependencyProperty Color2HexProperty = DependencyProperty.Register(
        nameof(Color2Hex), typeof(string), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata("#FF0080", FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty Color3HexProperty = DependencyProperty.Register(
        nameof(Color3Hex), typeof(string), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata("#8C00FF", FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty Color4HexProperty = DependencyProperty.Register(
        nameof(Color4Hex), typeof(string), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata("#00FF3C", FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty AutoColorProperty = DependencyProperty.Register(
        nameof(AutoColor), typeof(bool), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty UsesColorProperty = DependencyProperty.Register(
        nameof(UsesColor), typeof(bool), typeof(SecondaryDevicePreview),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender));

    public bool IsNeoLogo
    {
        get => (bool)GetValue(IsNeoLogoProperty);
        set => SetValue(IsNeoLogoProperty, value);
    }

    public bool IsContinuousLightBar
    {
        get => (bool)GetValue(IsContinuousLightBarProperty);
        set => SetValue(IsContinuousLightBarProperty, value);
    }

    public string? SoftwareEffectId
    {
        get => (string?)GetValue(SoftwareEffectIdProperty);
        set => SetValue(SoftwareEffectIdProperty, value);
    }

    public string Color2Hex
    {
        get => (string)GetValue(Color2HexProperty);
        set => SetValue(Color2HexProperty, value);
    }

    public string Color3Hex
    {
        get => (string)GetValue(Color3HexProperty);
        set => SetValue(Color3HexProperty, value);
    }

    public string Color4Hex
    {
        get => (string)GetValue(Color4HexProperty);
        set => SetValue(Color4HexProperty, value);
    }

    public bool AutoColor
    {
        get => (bool)GetValue(AutoColorProperty);
        set => SetValue(AutoColorProperty, value);
    }

    public bool UsesColor
    {
        get => (bool)GetValue(UsesColorProperty);
        set => SetValue(UsesColorProperty, value);
    }

    private void OnSoftwareEffectChanged()
    {
        _cachedEffectId = null;
        _cachedEffect = null;
        UpdateTimerState();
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

    private Window? _ownerWindow;

    public SecondaryDevicePreview()
    {
        _animTimer = new DispatcherTimer(DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(33) };
        _animTimer.Tick += (_, _) => InvalidateVisual();
        IsVisibleChanged += (_, _) => UpdateTimerState();
        Loaded += (_, _) =>
        {
            AttachLedCollection(LedColors);
            HookOwnerWindow();
            UpdateTimerState();
        };
        Unloaded += (_, _) =>
        {
            _animTimer.Stop();
            DetachLedCollection();
            UnhookOwnerWindow();
        };
    }

    private void HookOwnerWindow()
    {
        UnhookOwnerWindow();
        _ownerWindow = Window.GetWindow(this);
        if (_ownerWindow is not null)
            _ownerWindow.StateChanged += OnOwnerWindowStateChanged;
    }

    private void UnhookOwnerWindow()
    {
        if (_ownerWindow is not null)
        {
            _ownerWindow.StateChanged -= OnOwnerWindowStateChanged;
            _ownerWindow = null;
        }
    }

    private void OnOwnerWindowStateChanged(object? sender, EventArgs e) => UpdateTimerState();

    private static void OnLedColorsChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        var self = (SecondaryDevicePreview)d;
        self.AttachLedCollection(e.NewValue as IEnumerable<LightingLedEditor>);
        self.InvalidateVisual();
    }

    private void AttachLedCollection(IEnumerable<LightingLedEditor>? items)
    {
        DetachLedCollection();
        if (items is INotifyCollectionChanged ncc)
        {
            _subscribedCollection = ncc;
            ncc.CollectionChanged += OnLedCollectionChanged;
        }
        AttachLedItems(items);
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

    internal void UpdateLiveSyncedFrame(ReadOnlySpan<LightingRgb> frameCells)
    {
        bool wasLive = _hasLiveSyncedFrame;
        int copyCount = Math.Min(frameCells.Length, EngineFrame.CellCount);
        for (int i = 0; i < copyCount; i++)
            _liveSyncedCells[i] = frameCells[i].ToEngineRgb();
        if (copyCount < EngineFrame.CellCount)
            Array.Clear(_liveSyncedCells, copyCount, EngineFrame.CellCount - copyCount);
        _hasLiveSyncedFrame = true;
        if (!wasLive)
            UpdateTimerState();
        InvalidateVisual();
    }

    internal void ClearLiveSyncedFrame()
    {
        if (!_hasLiveSyncedFrame)
            return;
        _hasLiveSyncedFrame = false;
        Array.Clear(_liveSyncedCells, 0, _liveSyncedCells.Length);
        UpdateTimerState();
        InvalidateVisual();
    }

    private void UpdateTimerState()
    {
        bool windowActive = _ownerWindow is null || _ownerWindow.WindowState != WindowState.Minimized;
        bool shouldAnimate = IsVisible
            && windowActive
            && Brightness > 0
            && !_hasLiveSyncedFrame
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
            case SecondaryDevicePreviewKind.BaseLogo:
                RenderBaseLogo(dc, w, h, color, level);
                break;
            default:
                RenderLightBar(dc, w, h, color, level);
                break;
        }
    }

    private (Color Color, double Level) ResolveDisplayColorAndLevel() =>
        ResolveDisplayColorAndLevelAt(_clock.Elapsed.TotalSeconds);

    internal (Color Color, double Level) ResolveDisplayColorAndLevelAt(double elapsedSeconds)
    {
        double bri = Math.Clamp(Brightness, 0, 100) / 100.0;
        if (EffectMode == SecondaryPreviewEffectKind.Off || bri <= 0.0)
            return (Colors.Black, 0.0);

        var parsed = LightingRgb.ParseOrDefault(ColorHex, LightingRgb.PredatorTeal);
        double t = Math.Max(0.0, elapsedSeconds) * Math.Clamp(Speed, 0.25, 3.0);

        return EffectMode switch
        {
            SecondaryPreviewEffectKind.Breathing when DeviceKind == SecondaryDevicePreviewKind.CoverLogo =>
                ResolveCyclingBreath(t, bri),
            SecondaryPreviewEffectKind.Breathing => (
                parsed.ToMediaColor(),
                bri * (0.14 + 0.86 * (0.5 - 0.5 * Math.Cos(t * 2.2)))),
            SecondaryPreviewEffectKind.Neon => (
                LightingRgb.FromHsv((t * 72.0) % 360.0).ToMediaColor(),
                bri),
            SecondaryPreviewEffectKind.Animated => ResolveAnimatedSingleLedColor(elapsedSeconds, t, parsed, bri),
            _ => (parsed.ToMediaColor(), bri)
        };
    }

    private (Color Color, double Level) ResolveAnimatedSingleLedColor(double elapsedSeconds, double t, LightingRgb parsed, double bri)
    {
        if (_hasLiveSyncedFrame)
        {
            var avg = FrameProjection.AverageActiveColor(_liveSyncedCells);
            return (Color.FromRgb(avg.R, avg.G, avg.B), bri);
        }

        if (!string.IsNullOrWhiteSpace(SoftwareEffectId) && TryRenderCachedSoftwareEffect(elapsedSeconds, zoneCount: 4))
        {
            var avg = FrameProjection.AverageActiveColor(_previewFrame!.Cells);
            return (Color.FromRgb(avg.R, avg.G, avg.B), bri);
        }

        if (UsesColor)
        {
            double wave = 0.25 + 0.75 * (0.5 - 0.5 * Math.Cos(t * 2.2));
            return (parsed.ToMediaColor(), bri * wave);
        }

        return (LightingRgb.FromHsv((t * 72.0) % 360.0).ToMediaColor(), bri);
    }

    private bool TryRenderCachedSoftwareEffect(double elapsedSeconds, int zoneCount)
    {
        if (string.IsNullOrWhiteSpace(SoftwareEffectId))
            return false;

        if (!string.Equals(_cachedEffectId, SoftwareEffectId, StringComparison.OrdinalIgnoreCase))
        {
            _cachedEffectId = SoftwareEffectId;
            var found = Effects.Find(SoftwareEffectId);
            _cachedEffect = found is null ? null : (Effects.CreateCopy(found) ?? found);
        }

        if (_cachedEffect is null)
            return false;

        int zones = Math.Clamp(zoneCount, 1, 16);
        _previewFrame ??= new EngineFrame();
        if (_previewZones is null || _previewZones.Length != zones)
            _previewZones = new EngineRgb[zones];

        double now = Math.Max(0.0, elapsedSeconds);
        double dt = Math.Clamp(now - _lastFrameTime, 0.0, 0.1);
        _lastFrameTime = now;
        double speed = Math.Clamp(Speed, 0.25, 3.0);
        var settings = new EffectSettings
        {
            Color = LightingRgb.ParseOrDefault(ColorHex, LightingRgb.PredatorTeal).ToEngineRgb(),
            Color2 = LightingRgb.ParseOrDefault(Color2Hex, new(255, 0, 128)).ToEngineRgb(),
            Color3 = LightingRgb.ParseOrDefault(Color3Hex, new(140, 0, 255)).ToEngineRgb(),
            Color4 = LightingRgb.ParseOrDefault(Color4Hex, new(0, 255, 60)).ToEngineRgb(),
            Speed = speed,
            AutoColor = AutoColor,
            ZoneCount = zones,
        };
        IAudioSpectrum? audio = null;
        if (_cachedEffect.UsesAudio)
        {
            _previewAudio ??= new DemoAudio();
            _previewAudio.Time = now;
            audio = _previewAudio;
        }
        _previewFrame.Fill(EngineRgb.Black);
        _cachedEffect.Render(_previewFrame, new EffectContext(now * speed, now, dt, settings, audio, Array.Empty<int>()));
        return true;
    }

    private static (Color Color, double Level) ResolveCyclingBreath(double t, double bri)
    {
        const double period = 3.0;
        int cycle = (int)Math.Floor(t / period);
        double phase = (t / period) - cycle;
        double wave = 0.5 - 0.5 * Math.Cos(phase * 2.0 * Math.PI);
        var color = LightingRgb.FromHsv((185.0 + cycle * 137.508) % 360.0).ToMediaColor();
        return (color, bri * wave);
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

        // Low-profile wide rectangular button matching the chassis Mode/Turbo key
        var keyRect = new Rect(cx - 67, cy - 14.5, 134, 29);
        var keyBrush = new LinearGradientBrush(
            Color.FromRgb(37, 42, 51), Color.FromRgb(23, 27, 34), new Point(0, 0), new Point(0, 1));
        dc.DrawRoundedRectangle(keyBrush, new Pen(new SolidColorBrush(Color.FromRgb(50, 56, 68)), 1.2), keyRect, 3.5, 3.5);

        // Subtle inner top bevel
        dc.DrawLine(new Pen(new SolidColorBrush(Color.FromArgb(26, 255, 255, 255)), 0.9),
            new Point(keyRect.Left + 5, keyRect.Top + 1.4),
            new Point(keyRect.Right - 5, keyRect.Top + 1.4));

        // Centered horizontal LED slit inside the keycap
        var ledRect = new Rect(cx - 32, cy - 2.2, 64, 4.4);
        bool isLit = level > 0.01 && (color.R > 0 || color.G > 0 || color.B > 0);
        if (isLit)
        {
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

        // All Helios / Predator cover logos use the 6-bar Predator lid emblem centered on the lid
        RenderEmblem(dc, RgbKeyboardLayout.PredatorNeoEmblemGeometry, new Point(cx, cy - 4), 62.0, color, level);
    }

    private static void RenderBaseLogo(DrawingContext dc, double w, double h, Color color, double level)
    {
        double targetSize = Math.Clamp(Math.Min(w, h) * 0.72, 48.0, 96.0);
        RenderEmblem(dc, RgbKeyboardLayout.PredatorEmblemGeometry, new Point(w * 0.5, h * 0.5), targetSize, color, level);
    }

    private static void RenderEmblem(
        DrawingContext dc,
        Geometry geom,
        Point emblemCenter,
        double targetSize,
        Color color,
        double level)
    {
        Rect bounds = geom.Bounds;
        double scale = targetSize / Math.Max(bounds.Width, bounds.Height);

        bool isLit = level > 0.01 && (color.R > 0 || color.G > 0 || color.B > 0);
        Color emblemFill = isLit
            ? Blend(Color.FromRgb(42, 47, 58), Brighten(color, level), Math.Clamp(0.28 + level * 0.72, 0, 1))
            : Color.FromRgb(46, 52, 63);
        Pen emblemPen = isLit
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

    private static readonly Geometry[] Ph1671HousingRecesses =
    [
        FreezeGeometry("M23 19H134L179 75H35Z"),
        FreezeGeometry("M152 19H312L357 75H197Z"),
        FreezeGeometry("M330 19H468L543 90H405Z"),
        FreezeGeometry("M1048 19H888L843 75H1003Z"),
        FreezeGeometry("M1177 19H1066L1021 75H1165Z"),
        FreezeGeometry("M870 19H732L657 90H795Z"),
        FreezeGeometry("M482 19H718L666 78H534Z"),
    ];

    private static readonly Geometry Ph1671OuterTrapezoid = FreezeGeometry("M0 5H1200L1180 93H20Z");
    private static readonly Geometry Ph1671BezelTrapezoid = FreezeGeometry("M9 10H1191L1175 85H25Z");
    private static readonly Geometry Ph1671InnerDeck = FreezeGeometry("M17 15H1183L1169 79H31Z");
    private static readonly Geometry Ph1671BottomLine = FreezeGeometry("M25 86H1175");
    private static readonly Geometry[] Ph1671HeliosMark =
    [
        FreezeGeometry("M577 58V65M583 58V65M577 61.5H583"),
        FreezeGeometry("M592 58H586V65H592M586 61.5H591"),
        FreezeGeometry("M595 58V65H601"),
        FreezeGeometry("M604.5 58V65"),
        FreezeGeometry("M610 58H614L615 59V64L614 65H610L609 64V59Z"),
        FreezeGeometry("M623 58H618V61.5H623V65H618"),
    ];

    private static readonly Geometry[] Ph1671Motifs =
    [
        // motif-left-outer
        FreezeGeometry("M34 23H44L76 57H139L151 69H44L43.4 66H69L35 27Z"),
        FreezeGeometry("M39 28H44L77 61H143L146 64H75Z"),
        FreezeGeometry("M36.6 35H49L52 38H37.3ZM38.3 43H57L60 46H39ZM40.1 51H65L68 54H40.7ZM41.8 59H71L74 62H42.5Z"),
        FreezeGeometry("M72 51H98L102 55H76Z"),
        FreezeGeometry("M111 47H127Q132 47 134 50Q136 53 130 53H113Q108 53 108 50Q108 47 111 47ZM113 49Q111 49 111 50Q111 51 114 51H130Q132 51 131 50Q130 49 127 49Z"),
        // motif-left-middle
        FreezeGeometry("M170 23H175L205 54H318L330 66H211L169 25Z"),
        FreezeGeometry("M178 23H181L211 51H315L317 53H209Z"),
        FreezeGeometry("M184 23H187L216 47H313L315 49H214Z"),
        FreezeGeometry("M215 44H248L253 48H219Z"),
        FreezeGeometry("M279 43H304Q309 43 310 46Q311 49 306 49H280Q275 49 275 46Q275 43 279 43ZM281 45Q278 45 278 46Q278 47 281 47H305Q308 47 307 46Q307 45 304 45Z"),
        // motif-left-inner
        FreezeGeometry("M343 23H348L378 54H479L515 85H502L474 66H383L343 25Z"),
        FreezeGeometry("M351 23H354L383 51H480L483 53H381Z"),
        FreezeGeometry("M357 23H360L388 47H476L479 49H386Z"),
        FreezeGeometry("M386 44H419L424 48H390Z"),
        FreezeGeometry("M443 43H469Q474 43 475 46Q476 49 471 49H444Q439 49 439 46Q439 43 443 43ZM445 45Q442 45 442 46Q442 47 445 47H470Q473 47 472 46Q472 45 469 45Z"),
        FreezeGeometry("M444 72H448L461 85H457ZM451 72H455L468 85H464ZM458 72H462L475 85H471ZM465 72H469L482 85H478ZM472 72H476L489 85H485ZM479 72H483L496 85H492Z"),
        // motif-center
        FreezeGeometry("M489 30H504L535 55H665L696 30H711L674 68H526Z"),
        FreezeGeometry("M539 49H661Q666 49 666 52Q666 54 661 54H539Q534 54 534 52Q534 49 539 49ZM539 51Q537 51 537 52H663Q663 51 661 51Z"),
        FreezeGeometry("M600 74L605 81H595Z"),
        // motif-right-inner
        FreezeGeometry("M857 23H852L822 54H721L685 85H698L726 66H817L857 25Z"),
        FreezeGeometry("M849 23H846L817 51H720L717 53H819Z"),
        FreezeGeometry("M843 23H840L812 47H724L721 49H814Z"),
        FreezeGeometry("M814 44H781L776 48H810Z"),
        FreezeGeometry("M757 43H731Q726 43 725 46Q724 49 729 49H756Q761 49 761 46Q761 43 757 43ZM755 45Q758 45 758 46Q758 47 755 47H730Q727 47 728 46Q728 45 731 45Z"),
        FreezeGeometry("M756 72H752L739 85H743ZM749 72H745L732 85H736ZM742 72H738L725 85H729ZM735 72H731L718 85H722ZM728 72H724L711 85H715ZM721 72H717L704 85H708Z"),
        // motif-right-middle
        FreezeGeometry("M1030 23H1025L995 54H882L870 66H989L1031 25Z"),
        FreezeGeometry("M1022 23H1019L989 51H885L883 53H991Z"),
        FreezeGeometry("M1016 23H1013L984 47H887L885 49H986Z"),
        FreezeGeometry("M985 44H952L947 48H981Z"),
        FreezeGeometry("M921 43H896Q891 43 890 46Q889 49 894 49H920Q925 49 925 46Q925 43 921 43ZM919 45Q922 45 922 46Q922 47 919 47H895Q892 47 893 46Q893 45 896 45Z"),
        // motif-right-outer
        FreezeGeometry("M1166 23H1156L1124 57H1061L1049 69H1156L1156.6 66H1131L1165 27Z"),
        FreezeGeometry("M1161 28H1156L1123 61H1057L1054 64H1125Z"),
        FreezeGeometry("M1163.4 35H1151L1148 38H1162.7ZM1161.7 43H1143L1140 46H1161ZM1159.9 51H1135L1132 54H1159.3ZM1158.2 59H1129L1126 62H1157.5Z"),
        FreezeGeometry("M1128 51H1102L1098 55H1124Z"),
        FreezeGeometry("M1089 47H1073Q1068 47 1066 50Q1064 53 1070 53H1087Q1092 53 1092 50Q1092 47 1089 47ZM1087 49Q1089 49 1089 50Q1089 51 1086 51H1070Q1068 51 1069 50Q1070 49 1073 49Z"),
    ];

    private static Geometry FreezeGeometry(string data)
    {
        var g = Geometry.Parse(data);
        if (g.CanFreeze) g.Freeze();
        return g;
    }

    private void RenderPh1671TopDownLightBar(
        DrawingContext dc,
        double w,
        double h,
        double level,
        int count,
        Color[] segColors,
        Func<double, Color> sampleAt)
    {
        const double svgW = 1200.0;
        const double svgH = 100.0;
        double targetW = Math.Min(560.0, w - 36.0);
        double scale = targetW / svgW;
        double drawW = svgW * scale;
        double drawH = svgH * scale;
        double originX = (w - drawW) * 0.5;
        double originY = (h - drawH) * 0.5 + 4.0;

        // Interactive LED hit-rects across the bar width
        double segW = drawW / count;
        for (int i = 0; i < count; i++)
            _segmentHitRects.Add(new Rect(originX + i * segW, originY, segW, drawH));

        dc.PushTransform(new TranslateTransform(originX, originY));
        dc.PushTransform(new ScaleTransform(scale, scale));

        // Housing layer from PH16-71-Dynamic-Bar.svg
        dc.DrawGeometry(new SolidColorBrush(Color.FromRgb(0x30, 0x35, 0x3E)), null, Ph1671OuterTrapezoid);
        dc.DrawGeometry(
            new SolidColorBrush(Color.FromRgb(0x20, 0x25, 0x2E)),
            new Pen(new SolidColorBrush(Color.FromRgb(0x43, 0x4A, 0x54)), 1.5),
            Ph1671BezelTrapezoid);
        dc.DrawGeometry(new SolidColorBrush(Color.FromRgb(0x18, 0x1C, 0x24)), null, Ph1671InnerDeck);

        var recessFill = new SolidColorBrush(Color.FromRgb(0x22, 0x28, 0x32));
        var recessPen = new Pen(new SolidColorBrush(Color.FromRgb(0x36, 0x3E, 0x49)), 1.5);
        foreach (var recess in Ph1671HousingRecesses)
            dc.DrawGeometry(recessFill, recessPen, recess);

        dc.DrawGeometry(null, new Pen(new SolidColorBrush(Color.FromRgb(0x46, 0x4E, 0x5A)), 1.5), Ph1671BottomLine);

        // Luminous motif layer driven by live segment colors (crisp SVG geometry, no blur)
        Brush motifBrush;
        if (level > 0.01)
        {
            var coreStops = new GradientStopCollection();
            int stopCount = Math.Max(8, count * 2);
            for (int s = 0; s <= stopCount; s++)
            {
                double u = s / (double)stopCount;
                Color c = sampleAt(u);
                Color core = Brighten(c, level);
                coreStops.Add(new GradientStop(core, u));
            }
            motifBrush = new LinearGradientBrush(coreStops, new Point(0, 0), new Point(svgW, 0))
            {
                MappingMode = BrushMappingMode.Absolute
            };
        }
        else
        {
            motifBrush = new SolidColorBrush(Color.FromRgb(0x2B, 0x31, 0x3D));
        }

        foreach (var motif in Ph1671Motifs)
            dc.DrawGeometry(motifBrush, null, motif);

        // Engraved HELIOS wordmark centered on the illuminated strip
        var heliosPen = new Pen(
            new SolidColorBrush(level > 0.01
                ? Color.FromArgb(0xA3, 0x07, 0x3D, 0x3B)
                : Color.FromArgb(0x88, 0x16, 0x1A, 0x22)),
            1.15)
        {
            StartLineCap = PenLineCap.Square,
            EndLineCap = PenLineCap.Square,
            LineJoin = PenLineJoin.Miter
        };
        foreach (var stroke in Ph1671HeliosMark)
            dc.DrawGeometry(null, heliosPen, stroke);

        dc.Pop();
        dc.Pop();
    }

    private static readonly Pen SelectedSegmentPen = CreateFrozenPen(Brushes.White, 1.8);
    private static readonly Pen HoveredSegmentPen = CreateFrozenPen(new SolidColorBrush(Color.FromArgb(180, 255, 255, 255)), 1.2);

    private static Pen CreateFrozenPen(Brush brush, double thickness)
    {
        if (brush.CanFreeze) brush.Freeze();
        var pen = new Pen(brush, thickness);
        pen.Freeze();
        return pen;
    }

    private void RenderContinuousHeliosLightBar(
        DrawingContext dc,
        double w,
        double h,
        double level,
        int count,
        IList<LightingLedEditor>? list,
        Func<double, Color> sampleAt)
    {
        const double svgW = ContinuousHeliosLightBarArtwork.Width;
        const double svgH = ContinuousHeliosLightBarArtwork.Height;
        double targetW = Math.Min(560.0, w - 36.0);
        double scale = targetW / svgW;
        double drawW = svgW * scale;
        double drawH = svgH * scale;
        double originX = (w - drawW) * 0.5;
        double originY = (h - drawH) * 0.5 + 4.0;

        double ledLeft = originX + ContinuousHeliosLightBarArtwork.LedLeft * scale;
        double ledWidth = (ContinuousHeliosLightBarArtwork.LedRight - ContinuousHeliosLightBarArtwork.LedLeft) * scale;
        double segW = ledWidth / count;
        for (int i = 0; i < count; i++)
            _segmentHitRects.Add(new Rect(ledLeft + i * segW, originY, segW, drawH));

        dc.PushTransform(new TranslateTransform(originX, originY));
        dc.PushTransform(new ScaleTransform(scale, scale));
        _continuousLightBarArtwork.Draw(dc, level, count, sampleAt);
        dc.Pop();
        dc.Pop();

        DrawInteractiveSegmentOutlines(dc, count, list);
    }

    private void DrawInteractiveSegmentOutlines(DrawingContext dc, int count, IList<LightingLedEditor>? list)
    {
        if (!ShowInteractiveLeds || list is not { Count: > 0 })
            return;

        for (int i = 0; i < count && i < list.Count && i < _segmentHitRects.Count; i++)
        {
            var segRect = _segmentHitRects[i];
            bool isSelected = ReferenceEquals(list[i], SelectedLed);
            bool isHovered = i == _hoveredSegment;
            if (isSelected)
                dc.DrawRoundedRectangle(null, SelectedSegmentPen, new Rect(segRect.Left + 1, segRect.Top + 1, segRect.Width - 2, segRect.Height - 2), 3, 3);
            else if (isHovered)
                dc.DrawRoundedRectangle(null, HoveredSegmentPen, new Rect(segRect.Left + 1, segRect.Top + 1, segRect.Width - 2, segRect.Height - 2), 3, 3);
        }
    }

    private void RenderLightBar(DrawingContext dc, double w, double h, Color color, double level)
    {
        double cx = w * 0.5;
        double cy = h * 0.5 + 10;
        double housingW = Math.Min(560, w - 44);
        double housingH = 54;
        var housingRect = new Rect(cx - housingW * 0.5, cy - housingH * 0.5, housingW, housingH);

        var list = LedColors as IList<LightingLedEditor> ?? LedColors?.ToList();
        int count = list is { Count: > 0 } ? list.Count : 8;
        double t = _clock.Elapsed.TotalSeconds * Math.Clamp(Speed, 0.25, 3.0);

        var segColors = new Color[count];
        bool renderedSoftware = false;
        if (level > 0.01 && EffectMode == SecondaryPreviewEffectKind.Animated)
        {
            if (_hasLiveSyncedFrame)
            {
                if (_liveProjectedLeds is null || _liveProjectedLeds.Length != count)
                    _liveProjectedLeds = new EngineRgb[count];
                FrameProjection.ProjectToLeds(_liveSyncedCells, LightingSinkKind.LightBar, _liveProjectedLeds);
                for (int i = 0; i < count; i++)
                {
                    var z = _liveProjectedLeds[i];
                    segColors[i] = Color.FromRgb(z.R, z.G, z.B);
                }
                renderedSoftware = true;
            }
            else if (TryRenderCachedSoftwareEffect(_clock.Elapsed.TotalSeconds, count))
            {
                ZoneLayout.Average(_previewFrame!.Cells, count, _previewZones!);
                for (int i = 0; i < count; i++)
                {
                    var z = _previewZones![i];
                    segColors[i] = Color.FromRgb(z.R, z.G, z.B);
                }
                renderedSoftware = true;
            }
        }

        if (!renderedSoftware)
        {
            var baseColor = LightingRgb.ParseOrDefault(ColorHex, LightingRgb.PredatorTeal).ToMediaColor();
            for (int i = 0; i < count; i++)
            {
                Color segColor = color;
                if (level > 0.01)
                {
                    if (EffectMode == SecondaryPreviewEffectKind.Animated)
                    {
                        if (UsesColor)
                        {
                            double phase = (t * 0.8 + i / (double)Math.Max(1, count)) % 1.0;
                            double wave = 0.25 + 0.75 * (0.5 - 0.5 * Math.Cos(phase * 2.0 * Math.PI));
                            segColor = Color.FromRgb(
                                (byte)Math.Clamp((int)Math.Round(baseColor.R * wave), 0, 255),
                                (byte)Math.Clamp((int)Math.Round(baseColor.G * wave), 0, 255),
                                (byte)Math.Clamp((int)Math.Round(baseColor.B * wave), 0, 255));
                        }
                        else
                        {
                            segColor = LightingRgb.FromHsv((t * 72.0 + (i / (double)Math.Max(1, count)) * 180.0) % 360.0).ToMediaColor();
                        }
                    }
                    else if (EffectMode == SecondaryPreviewEffectKind.Static && list is { Count: > 0 } && !SyncAllLeds)
                    {
                        segColor = LightingRgb.ParseOrDefault(list[i].ColorHex, LightingRgb.PredatorTeal).ToMediaColor();
                    }
                }
                segColors[i] = segColor;
            }
        }

        Color SampleAt(double u)
        {
            if (count <= 1) return segColors[0];
            double scaled = Math.Clamp(u, 0, 1) * (count - 1);
            int idx0 = (int)Math.Floor(scaled);
            int idx1 = Math.Min(count - 1, idx0 + 1);
            return Blend(segColors[idx0], segColors[idx1], scaled - idx0);
        }

        if (!IsNeoLogo && IsContinuousLightBar)
        {
            RenderContinuousHeliosLightBar(dc, w, h, level, count, list, SampleAt);
            return;
        }

        if (!IsNeoLogo)
        {
            RenderPh1671TopDownLightBar(dc, w, h, level, count, segColors, SampleAt);
            return;
        }

        // Subtle dark lid edge and hinges above the rear exhaust lightbar + upward light spill
        var lidBackdrop = new Rect(housingRect.Left + 18, housingRect.Top - 32, housingW - 36, 34);
        dc.DrawRoundedRectangle(
            new LinearGradientBrush(Color.FromArgb(0, 14, 17, 22), Color.FromRgb(17, 20, 26), new Point(0, 0), new Point(0, 1)),
            null, lidBackdrop, 4, 4);

        var hingeBrush = new SolidColorBrush(Color.FromRgb(26, 30, 38));
        var hingePen = new Pen(new SolidColorBrush(Color.FromRgb(44, 50, 62)), 0.8);
        dc.DrawRoundedRectangle(hingeBrush, hingePen, new Rect(housingRect.Left + 52, housingRect.Top - 7, 36, 7), 2, 2);
        dc.DrawRoundedRectangle(hingeBrush, hingePen, new Rect(housingRect.Right - 88, housingRect.Top - 7, 36, 7), 2, 2);

        if (level > 0.01)
        {
            double spillStep = (housingW - 40) / count;
            for (int i = 0; i < count; i++)
            {
                Color sc = segColors[i];
                byte spillAlpha = (byte)Math.Clamp(Math.Round(level * 62), 0, 75);
                var spillCenter = new Point(housingRect.Left + 20 + (i + 0.5) * spillStep, housingRect.Top - 2);
                dc.DrawEllipse(
                    new RadialGradientBrush(Color.FromArgb(spillAlpha, sc.R, sc.G, sc.B), Color.FromArgb(0, sc.R, sc.G, sc.B)),
                    null, spillCenter, spillStep * 0.95, 24);
            }
        }

        // Outer metallic rear exhaust housing
        dc.DrawRoundedRectangle(
            new LinearGradientBrush(Color.FromRgb(28, 32, 40), Color.FromRgb(14, 17, 22), new Point(0, 0), new Point(0, 1)),
            new Pen(new SolidColorBrush(Color.FromRgb(50, 56, 68)), 1.1),
            housingRect, 7, 7);

        // Inner recessed translucent acrylic bar window
        var glassRect = new Rect(housingRect.Left + 6, housingRect.Top + 6, housingW - 12, housingH - 12);
        dc.DrawRoundedRectangle(
            new LinearGradientBrush(Color.FromRgb(16, 19, 25), Color.FromRgb(11, 13, 18), new Point(0, 0), new Point(0, 1)),
            new Pen(new SolidColorBrush(Color.FromRgb(38, 44, 55)), 0.9),
            glassRect, 4, 4);

        dc.PushClip(new RectangleGeometry(glassRect, 4, 4));

        // Continuous multi-zone LED underglow inside the translucent bar
        double segW = glassRect.Width / count;
        for (int i = 0; i < count; i++)
        {
            var segRect = new Rect(glassRect.Left + i * segW, glassRect.Top, segW, glassRect.Height);
            _segmentHitRects.Add(segRect);

            if (level > 0.01)
            {
                Color sc = segColors[i];
                byte underAlpha = (byte)Math.Clamp(Math.Round(level * (IsNeoLogo ? 75 : 95)), 0, 110);
                var glowBrush = new RadialGradientBrush(
                    Color.FromArgb(underAlpha, sc.R, sc.G, sc.B),
                    Color.FromArgb(0, sc.R, sc.G, sc.B));
                dc.DrawEllipse(glowBrush, null,
                    new Point(segRect.Left + segRect.Width * 0.5, segRect.Top + segRect.Height * 0.5),
                    segW * 0.9, glassRect.Height * 0.78);
            }
        }

        double dpi = VisualTreeHelper.GetDpi(this).PixelsPerDip;
        var typeface = new Typeface(new FontFamily("Segoe UI"), FontStyles.Normal, FontWeights.SemiBold, FontStretches.Expanded);
        ReadOnlySpan<char> wordmark = "HELIOS".AsSpan();

        if (IsNeoLogo)
        {
            // Helios Neo rear lightbar: split horizontal tapered wing blades flanking centered HELIOS
            void DrawNeoWing(bool rightSide)
            {
                double X(double u) => rightSide ? glassRect.Right - u * glassRect.Width : glassRect.Left + u * glassRect.Width;
                double uMid = rightSide ? 0.80 : 0.20;
                Color c = SampleAt(uMid);
                Color core = level > 0.01 ? Blend(Brighten(c, level), Colors.White, 0.45 * level) : Color.FromRgb(44, 50, 62);
                byte haloAlpha = (byte)Math.Clamp(Math.Round(level * 120), 0, 140);
                var coreBrush = new SolidColorBrush(core);
                var haloBrush = level > 0.01 ? new SolidColorBrush(Color.FromArgb(haloAlpha, c.R, c.G, c.B)) : null;

                // Tapered upper blade: full outer rail tapering inward toward center notch
                var blade = new StreamGeometry();
                using (var ctx = blade.Open())
                {
                    ctx.BeginFigure(new Point(X(0.016), glassRect.Top + 6), true, true);
                    ctx.LineTo(new Point(X(0.325), glassRect.Top + 6), true, false);
                    ctx.LineTo(new Point(X(0.392), glassRect.Top + 17), true, false);
                    ctx.LineTo(new Point(X(0.285), glassRect.Top + 14), true, false);
                    ctx.LineTo(new Point(X(0.016), glassRect.Top + 13), true, false);
                }
                blade.Freeze();
                if (haloBrush != null)
                    dc.DrawGeometry(haloBrush, new Pen(haloBrush, 4.5) { LineJoin = PenLineJoin.Round }, blade);
                dc.DrawGeometry(coreBrush, null, blade);

                // Outer vertical edge cap connecting upper and lower rails
                var capRect = new Rect(
                    Math.Min(X(0.016), X(0.025)), glassRect.Top + 6,
                    Math.Abs(X(0.025) - X(0.016)), glassRect.Height - 13);
                dc.DrawRoundedRectangle(coreBrush, null, capRect, 1.2, 1.2);

                // Lower horizontal accent slit on outer wing
                double lx0 = X(0.022), lx1 = X(0.265);
                var lowerRect = new Rect(Math.Min(lx0, lx1), glassRect.Bottom - 10, Math.Abs(lx1 - lx0), 3.2);
                if (haloBrush != null)
                    dc.DrawRoundedRectangle(haloBrush, null, new Rect(lowerRect.Left - 1.5, lowerRect.Top - 1.5, lowerRect.Width + 3, lowerRect.Height + 3), 2, 2);
                dc.DrawRoundedRectangle(coreBrush, null, lowerRect, 1.6, 1.6);
            }

            DrawNeoWing(rightSide: false);
            DrawNeoWing(rightSide: true);

            for (int li = 0; li < wordmark.Length; li++)
            {
                double letterU = 0.415 + (li / (double)(wordmark.Length - 1)) * 0.17;
                Color c = SampleAt(letterU);
                Color fg = level > 0.01
                    ? Blend(Brighten(c, level), Colors.White, 0.52 * level)
                    : Color.FromRgb(56, 62, 74);
                var ft = new FormattedText(
                    wordmark[li].ToString(),
                    System.Globalization.CultureInfo.InvariantCulture,
                    FlowDirection.LeftToRight,
                    typeface,
                    8.5,
                    new SolidColorBrush(fg),
                    dpi);
                double lx = glassRect.Left + letterU * glassRect.Width - ft.Width * 0.5;
                double ly = cy - ft.Height * 0.5 + 3.0;
                dc.DrawText(ft, new Point(lx, ly));
            }
        }
        else
        {
            // Top-down Helios rear exhaust deck: angled side vent louvers + continuous rear Dynamic Bar strip
            var louverPen = new Pen(new SolidColorBrush(Color.FromArgb(40, 120, 132, 152)), 1.2)
            {
                StartLineCap = PenLineCap.Round,
                EndLineCap = PenLineCap.Round
            };
            double louverTop = glassRect.Top + 4;
            double louverBottom = glassRect.Top + 14;
            for (int k = 0; k < 6; k++)
            {
                double lx = glassRect.Left + 18 + k * 14;
                dc.DrawLine(louverPen, new Point(lx, louverTop), new Point(lx - 5, louverBottom));
                double rx = glassRect.Right - 18 - k * 14;
                dc.DrawLine(louverPen, new Point(rx, louverTop), new Point(rx + 5, louverBottom));
            }

            // Centered subtle PREDATOR/HELIOS deck badge above the rear light strip
            var badgeRect = new Rect(cx - 52, glassRect.Top + 4, 104, 11);
            dc.DrawRoundedRectangle(
                new SolidColorBrush(Color.FromArgb(140, 14, 17, 23)),
                new Pen(new SolidColorBrush(Color.FromArgb(65, 84, 94, 112)), 0.7),
                badgeRect, 2.5, 2.5);
            var badgeText = new FormattedText(
                "HELIOS",
                System.Globalization.CultureInfo.InvariantCulture,
                FlowDirection.LeftToRight,
                typeface,
                7.2,
                new SolidColorBrush(Color.FromRgb(118, 128, 146)),
                dpi);
            dc.DrawText(badgeText, new Point(cx - badgeText.Width * 0.5, badgeRect.Top + (badgeRect.Height - badgeText.Height) * 0.5));

            // Continuous rear-edge translucent Dynamic Bar strip (top-down view)
            double stripTop = glassRect.Bottom - 13;
            double stripH = 8.5;
            double stripLeft = glassRect.Left + 10;
            double stripW = glassRect.Width - 20;
            var stripRect = new Rect(stripLeft, stripTop, stripW, stripH);

            dc.DrawRoundedRectangle(
                new SolidColorBrush(Color.FromRgb(20, 24, 31)),
                new Pen(new SolidColorBrush(Color.FromRgb(48, 55, 68)), 0.8),
                stripRect, 4, 4);

            if (level > 0.01)
            {
                byte haloAlpha = (byte)Math.Clamp(Math.Round(level * 120), 0, 145);
                var haloStops = new GradientStopCollection();
                var coreStops = new GradientStopCollection();
                int stopCount = Math.Max(8, count * 2);
                for (int s = 0; s <= stopCount; s++)
                {
                    double u = s / (double)stopCount;
                    Color c = SampleAt(u);
                    Color core = Blend(Brighten(c, level), Colors.White, 0.38 * level);
                    haloStops.Add(new GradientStop(Color.FromArgb(haloAlpha, c.R, c.G, c.B), u));
                    coreStops.Add(new GradientStop(core, u));
                }
                var haloBrush = new LinearGradientBrush(haloStops, new Point(0, 0.5), new Point(1, 0.5));
                var coreBrush = new LinearGradientBrush(coreStops, new Point(0, 0.5), new Point(1, 0.5));

                dc.DrawRoundedRectangle(
                    haloBrush,
                    null,
                    new Rect(stripLeft - 2, stripTop - 3, stripW + 4, stripH + 6),
                    4.5, 4.5);
                dc.DrawRoundedRectangle(
                    coreBrush,
                    null,
                    new Rect(stripLeft + 1.5, stripTop + 1.2, stripW - 3, stripH - 2.4),
                    3.0, 3.0);
            }
            else
            {
                dc.DrawRoundedRectangle(
                    new SolidColorBrush(Color.FromRgb(38, 44, 55)),
                    null,
                    new Rect(stripLeft + 1.5, stripTop + 1.2, stripW - 3, stripH - 2.4),
                    3.0, 3.0);
            }
        }

        // Interactive segment selection/hover indicators
        DrawInteractiveSegmentOutlines(dc, count, list);

        dc.Pop();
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
