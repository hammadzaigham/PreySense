using System;
using System.Collections.Generic;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace PreySense.Frontend.Controls.Lighting;

/// <summary>
/// Fast WPF WriteableBitmap mini-keyboard thumbnail for the Effect Gallery.
/// Shares a cached pixel-to-cell map across thumbnails and releases bitmaps when out of view.
/// </summary>
public sealed class EffectThumbnailControl : FrameworkElement
{
    private const int Gap = -1;
    private const int Outside = -2;
    private const uint PlateColor = 0xFF10121C;
    private const uint OffKeyColor = 0xFF232635;

    private static readonly Dictionary<(int W, int H), int[]> PixelMaps = [];
    private static readonly SolidColorBrush PlaceholderBrush = CreateFrozenBrush(Color.FromRgb(16, 18, 28));

    private readonly ILightingEditorHost _host;
    private readonly LightingEffectDescriptor _effect;
    private readonly LightingKeyboardTopology _topology;
    private readonly LightingRgb[] _frameBuffer = new LightingRgb[LightingCellGeometry.CellCount];
    private readonly LightingRgb[] _displayCells = new LightingRgb[LightingCellGeometry.CellCount];
    private readonly LightingRgb[] _lastRendered = new LightingRgb[LightingCellGeometry.CellCount];
    private readonly uint[] _palette = new uint[LightingCellGeometry.CellCount];
    private readonly object? _state;

    private WriteableBitmap? _bitmap;
    private int[]? _pixels;
    private bool _hasRenderedOnce;

    public EffectThumbnailControl(ILightingEditorHost host, LightingEffectDescriptor effect, LightingKeyboardTopology topology)
    {
        _host = host;
        _effect = effect;
        _topology = topology;
        _state = host.CreatePreviewState(effect.Id);
        Height = 72;
        SnapsToDevicePixels = true;
        UseLayoutRounding = true;
        RenderOptions.SetBitmapScalingMode(this, BitmapScalingMode.Linear);
    }

    public bool HoldsBitmap => _bitmap is not null;
    public double LastSeenSeconds { get; set; }

    public void Advance(double timeSeconds, double deltaSeconds, LightingStudioSettings settings, IReadOnlyList<int> presses)
    {
        _host.RenderEffectPreview(
            _effect.Id,
            timeSeconds,
            deltaSeconds,
            settings,
            demoAudio: true,
            presses,
            _frameBuffer,
            _state);

        if (_topology == LightingKeyboardTopology.ThreeZone)
        {
            Span<LightingRgb> zones = stackalloc LightingRgb[3];
            LightingCellGeometry.AverageIntoZones(_frameBuffer, zones);
            LightingCellGeometry.SpreadZones(zones, _displayCells);
        }
        else if (_topology == LightingKeyboardTopology.FourZone)
        {
            Span<LightingRgb> zones = stackalloc LightingRgb[4];
            LightingCellGeometry.AverageIntoZones(_frameBuffer, zones);
            LightingCellGeometry.SpreadZones(zones, _displayCells);
        }
        else
        {
            Array.Copy(_frameBuffer, _displayCells, LightingCellGeometry.CellCount);
        }

        if (_hasRenderedOnce && _bitmap is not null)
        {
            var dpi = VisualTreeHelper.GetDpi(this);
            double scaleX = dpi.DpiScaleX > 0 ? dpi.DpiScaleX : 1.0;
            double scaleY = dpi.DpiScaleY > 0 ? dpi.DpiScaleY : 1.0;
            int targetWidth = Math.Max(8, (int)Math.Round(ActualWidth * scaleX));
            int targetHeight = Math.Max(8, (int)Math.Round(ActualHeight * scaleY));
            if (_bitmap.PixelWidth == targetWidth && _bitmap.PixelHeight == targetHeight &&
                _displayCells.AsSpan().SequenceEqual(_lastRendered))
                return;
        }

        Array.Copy(_displayCells, _lastRendered, LightingCellGeometry.CellCount);
        Paint();
    }

    protected override void OnRenderSizeChanged(SizeChangedInfo sizeInfo)
    {
        base.OnRenderSizeChanged(sizeInfo);
        if (_bitmap is not null)
            _hasRenderedOnce = false;
    }

    public void Release()
    {
        _bitmap = null;
        _pixels = null;
        _hasRenderedOnce = false;
        Array.Clear(_lastRendered);
        InvalidateVisual();
    }

    private void Paint()
    {
        var dpi = VisualTreeHelper.GetDpi(this);
        double scaleX = dpi.DpiScaleX > 0 ? dpi.DpiScaleX : 1.0;
        double scaleY = dpi.DpiScaleY > 0 ? dpi.DpiScaleY : 1.0;
        int width = Math.Max(8, (int)Math.Round(ActualWidth * scaleX));
        int height = Math.Max(8, (int)Math.Round(ActualHeight * scaleY));
        if (ActualWidth < 8 || ActualHeight < 8)
            return;

        if (_bitmap is null || _bitmap.PixelWidth != width || _bitmap.PixelHeight != height)
        {
            _bitmap = new WriteableBitmap(width, height, dpi.PixelsPerInchX, dpi.PixelsPerInchY, PixelFormats.Bgra32, null);
            _pixels = new int[width * height];
        }

        var map = GetOrBuildMap(width, height);
        for (int c = 0; c < LightingCellGeometry.CellCount; c++)
        {
            var rgb = _displayCells[c];
            _palette[c] = rgb == LightingRgb.Black
                ? OffKeyColor
                : 0xFF000000u | ((uint)rgb.R << 16) | ((uint)rgb.G << 8) | rgb.B;
        }

        var target = _pixels!;
        for (int i = 0; i < target.Length; i++)
        {
            int key = map[i];
            target[i] = unchecked((int)(key >= 0 ? _palette[key] : key == Gap ? PlateColor : 0u));
        }

        _bitmap.WritePixels(new Int32Rect(0, 0, width, height), target, width * 4, 0);
        _hasRenderedOnce = true;
        InvalidateVisual();
    }

    protected override void OnRender(DrawingContext dc)
    {
        if (_bitmap is not null)
            dc.DrawImage(_bitmap, new Rect(0, 0, ActualWidth, ActualHeight));
        else
            dc.DrawRoundedRectangle(PlaceholderBrush, null, new Rect(0, 0, ActualWidth, ActualHeight), 6, 6);
    }

    private static int[] GetOrBuildMap(int width, int height)
    {
        if (PixelMaps.TryGetValue((width, height), out var existing))
            return existing;

        if (PixelMaps.Count > 12)
            PixelMaps.Clear();

        var map = new int[width * height];
        double padX = width * 0.03;
        double padY = height * 0.08;
        double scale = Math.Min((width - 2 * padX) / LightingCellGeometry.LayoutWidth, (height - 2 * padY) / LightingCellGeometry.LayoutHeight);
        double left = (width - LightingCellGeometry.LayoutWidth * scale) / 2.0;
        double top = (height - LightingCellGeometry.LayoutHeight * scale) / 2.0;
        double plateRadius = Math.Clamp(Math.Min(width, height) * (6.0 / 72.0), 4.0, 24.0);
        double keyRadius = 7.0 * scale;

        Array.Fill(map, Gap);
        for (int y = 0; y < height; y++)
            for (int x = 0; x < width; x++)
                if (!InsideRounded(x + 0.5, y + 0.5, 0, 0, width, height, plateRadius))
                    map[y * width + x] = Outside;

        foreach (var key in LightingCellGeometry.Keys)
        {
            double x0 = left + key.Bounds.X * scale;
            double y0 = top + key.Bounds.Y * scale;
            double w = key.Bounds.Width * scale;
            double h = key.Bounds.Height * scale;
            int minY = Math.Max(0, (int)y0);
            int maxY = Math.Min(height - 1, (int)(y0 + h));
            int minX = Math.Max(0, (int)x0);
            int maxX = Math.Min(width - 1, (int)(x0 + w));
            for (int y = minY; y <= maxY; y++)
                for (int x = minX; x <= maxX; x++)
                    if (InsideRounded(x + 0.5, y + 0.5, x0, y0, w, h, keyRadius))
                        map[y * width + x] = key.Cell;
        }

        PixelMaps[(width, height)] = map;
        return map;
    }

    private static bool InsideRounded(double px, double py, double x, double y, double w, double h, double radius)
    {
        if (px < x || py < y || px >= x + w || py >= y + h) return false;
        double dx = Math.Max(Math.Max(x + radius - px, px - (x + w - radius)), 0);
        double dy = Math.Max(Math.Max(y + radius - py, py - (y + h - radius)), 0);
        return dx * dx + dy * dy <= radius * radius;
    }

    private static SolidColorBrush CreateFrozenBrush(Color c)
    {
        var b = new SolidColorBrush(c);
        b.Freeze();
        return b;
    }
}
