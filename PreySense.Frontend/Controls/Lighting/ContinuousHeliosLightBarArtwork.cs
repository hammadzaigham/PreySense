// WPF renderer for Helios-Continuous-Dynamic-Bar.svg (revision 8).
// Preview artwork only. The caller owns the model selection, transform,
// frame resolution, dispatcher and LED hit testing.
using System;
using System.Windows;
using System.Windows.Media;

namespace PreySense.Frontend.Controls.Lighting;

internal sealed class ContinuousHeliosLightBarArtwork
{
    internal const double Width = 1200;
    internal const double Height = 88;
    internal const double LedLeft = 16;
    internal const double LedRight = 1184;

    private static readonly Color UnlitColor = Color.FromRgb(0x2B, 0x31, 0x3D);
    private static readonly SolidColorBrush HousingBrush = FrozenBrush(Color.FromRgb(0x27, 0x2C, 0x35));
    private static readonly SolidColorBrush DeckBrush = FrozenBrush(Color.FromRgb(0x15, 0x19, 0x20));
    private static readonly SolidColorBrush UnlitBrush = FrozenBrush(UnlitColor);
    private static readonly Pen DeckPen = FrozenPen(Color.FromRgb(0x3B, 0x42, 0x4C), 1.4);

    private static readonly Geometry Housing = FrozenGeometry("M0 5H1200V82H0Z");
    private static readonly Geometry Deck = FrozenGeometry("M8 9H1192V77H8Z");
    private static readonly Geometry[] Mirrors =
    [
        FrozenGeometry("M24 17H383L458 42H24Z"),
        FrozenGeometry("M1176 17H817L742 42H1176Z"),
    ];
    private static readonly Geometry Center = FrozenGeometry("M399 13H801L723 39H477Z");
    private static readonly Geometry Outline = FrozenGeometry("F0 M16 12H1184V49H747L717 39H483L453 49H16Z M24 17V42H458L383 17Z M1176 17V42H742L817 17Z M412 16H788L734 34H466Z");
    private static readonly Geometry[] Accents =
    [
        FrozenGeometry("M16 53H26L29 55.5H16Z"),
        FrozenGeometry("M16 57H38L41 59.5H16Z"),
        FrozenGeometry("M16 61H50L53 63.5H16Z"),
        FrozenGeometry("M16 65H358L374 62H391L382 67.5H16Z"),
        FrozenGeometry("M1184 53H1174L1171 55.5H1184Z"),
        FrozenGeometry("M1184 57H1162L1159 59.5H1184Z"),
        FrozenGeometry("M1184 61H1150L1147 63.5H1184Z"),
        FrozenGeometry("M1184 65H842L826 62H809L818 67.5H1184Z"),
    ];
    private static readonly Geometry[] Wordmark =
    [
        FrozenGeometry("M488 61H490.5V65H496V61H498.5V71H496V67.5H490.5V71H488Z", -12),
        FrozenGeometry("M530 61H540V63.2H532.5V65H539V67.2H532.5V68.8H540V71H530Z", -12),
        FrozenGeometry("M572 61H574.5V68.6H582V71H572Z", -12),
        FrozenGeometry("M614 61H624V63.2H620.3V68.8H624V71H614V68.8H617.7V63.2H614Z", -12),
        FrozenGeometry("F0 M656 61H664.5L666 62.5V69.5L664.5 71H656L654.5 69.5V62.5Z M657.3 63.3H663.2V68.7H657.3Z", -12),
        FrozenGeometry("M698 61H708V63.3H700.5V65H706.5L708 66.5V69.5L706.5 71H698V68.7H705.5V67.3H699.5L698 65.8Z", -12),
    ];

    // Geometry and these neutral mirror materials never change per frame.
    private static readonly LinearGradientBrush MirrorMaterial = FrozenMirrorMaterial();

    // These two brushes belong to the individual preview control/renderer.
    // Reuse their GradientStops; do not share mutable Freezables globally.
    private readonly LinearGradientBrush _core = HorizontalBrush();
    private readonly LinearGradientBrush _mirrorTint = HorizontalBrush();

    internal LinearGradientBrush CoreBrush => _core;
    internal LinearGradientBrush MirrorTintBrush => _mirrorTint;

    /// <summary>
    /// Draw in SVG coordinate space (1200 x 88). sampleAt takes a normalized
    /// horizontal position and returns the current LIGHTBAR color, before
    /// applying the separate [0,1] brightness level.
    /// Must be called on the owning WPF dispatcher.
    /// </summary>
    internal void Draw(DrawingContext dc, double level, int ledCount, Func<double, Color> sampleAt)
    {
        level = Math.Clamp(level, 0, 1);
        dc.DrawGeometry(HousingBrush, null, Housing);
        dc.DrawGeometry(DeckBrush, DeckPen, Deck);

        foreach (var mirror in Mirrors)
            dc.DrawGeometry(MirrorMaterial, null, mirror);

        Brush emission = UnlitBrush;
        if (level > 0.01)
        {
            UpdateColors(level, ledCount, sampleAt);
            // Same horizontal gradient for both mirrored panels, not a
            // per-wing average. Zero-light locations preserve the silver.
            foreach (var mirror in Mirrors)
                dc.DrawGeometry(_mirrorTint, null, mirror);

            emission = _core;
        }

        dc.PushOpacity(0.76);
        dc.DrawGeometry(emission, null, Center);
        dc.Pop();

        dc.DrawGeometry(emission, null, Outline);
        foreach (var accent in Accents)
            dc.DrawGeometry(emission, null, accent);
        foreach (var letter in Wordmark)
            dc.DrawGeometry(emission, null, letter);
    }

    private void UpdateColors(double level, int ledCount, Func<double, Color> sampleAt)
    {
        // Match SampleAt's piecewise-linear interpolation at LED positions.
        // No new brushes or geometry per tick; stops resize only if LED count changes.
        int count = Math.Max(2, ledCount);
        EnsureStops(_core, count);
        EnsureStops(_mirrorTint, count);
        for (int i = 0; i < count; i++)
        {
            double u = i / (double)(count - 1);
            Color c = sampleAt(u);

            // Emissive material smoothly transitions from its unlit finish.
            Color direct = Color.FromRgb(
                Mix(UnlitColor.R, c.R, level),
                Mix(UnlitColor.G, c.G, level),
                Mix(UnlitColor.B, c.B, level));

            // Reflection coverage depends on local emitted intensity, so a
            // black LED does NOT darken an otherwise neutral mirror.
            double intensity = Math.Max(c.R, Math.Max(c.G, c.B)) / 255.0;
            Color reflected = Color.FromArgb(
                (byte)Math.Round(255.0 * 0.46 * level * intensity),
                c.R, c.G, c.B);

            if (_core.GradientStops[i].Color != direct)
                _core.GradientStops[i].Color = direct;
            if (_mirrorTint.GradientStops[i].Color != reflected)
                _mirrorTint.GradientStops[i].Color = reflected;
        }
    }

    private static byte Mix(byte a, byte b, double t) =>
        (byte)Math.Clamp(Math.Round(a + (b - a) * t), 0, 255);

    private static void EnsureStops(LinearGradientBrush brush, int count)
    {
        if (brush.GradientStops.Count == count)
            return;

        brush.GradientStops.Clear();
        for (int i = 0; i < count; i++)
            brush.GradientStops.Add(new GradientStop(Colors.Transparent, i / (double)(count - 1)));
    }

    private static LinearGradientBrush HorizontalBrush() => new()
    {
        MappingMode = BrushMappingMode.Absolute,
        StartPoint = new Point(LedLeft, 0),
        EndPoint = new Point(LedRight, 0),
        GradientStops = new GradientStopCollection(),
        ColorInterpolationMode = ColorInterpolationMode.SRgbLinearInterpolation,
    };

    private static LinearGradientBrush FrozenMirrorMaterial()
    {
        var brush = new LinearGradientBrush
        {
            MappingMode = BrushMappingMode.Absolute,
            StartPoint = new Point(0, 17),
            EndPoint = new Point(0, 42),
            ColorInterpolationMode = ColorInterpolationMode.SRgbLinearInterpolation,
            GradientStops = new GradientStopCollection
            {
                new GradientStop(Color.FromRgb(0x65, 0x73, 0x7E), 0),
                new GradientStop(Color.FromRgb(0x86, 0x94, 0x9F), 0.46),
                new GradientStop(Color.FromRgb(0xA9, 0xB6, 0xBF), 0.82),
                new GradientStop(Color.FromRgb(0xC0, 0xCA, 0xD0), 1),
            }
        };
        brush.Freeze();
        return brush;
    }

    private static Geometry FrozenGeometry(string data, double translateY = 0)
    {
        var geometry = Geometry.Parse(data);
        if (translateY != 0)
        {
            // Parse may return a frozen geometry; clone before transforming.
            geometry = geometry.Clone();
            geometry.Transform = new TranslateTransform(0, translateY);
        }
        if (!geometry.IsFrozen)
            geometry.Freeze();
        return geometry;
    }

    private static SolidColorBrush FrozenBrush(Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        return brush;
    }

    private static Pen FrozenPen(Color color, double width)
    {
        var pen = new Pen(FrozenBrush(color), width);
        pen.Freeze();
        return pen;
    }
}
