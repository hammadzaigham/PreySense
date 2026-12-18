using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Controls.Lighting;

public partial class ColorEditorPanel : UserControl
{
    private const int MaxCustomSwatches = 16;

    private static readonly LightingRgb[] PresetSwatches =
    [
        LightingRgb.PredatorTeal,
        new(255, 0, 0),
        new(255, 100, 0),
        new(255, 220, 0),
        new(0, 255, 60),
        new(0, 90, 255),
        new(140, 0, 255),
        LightingRgb.SecondaryPink,
        LightingRgb.White
    ];

    private ILightingEditorHost? _host;
    private readonly List<LightingRgb> _customSwatches = [];
    private LightingRgb _color1 = LightingRgb.PredatorTeal;
    private LightingRgb _color2 = LightingRgb.SecondaryPink;
    private LightingRgb _color3 = new(140, 0, 255);
    private LightingRgb _color4 = new(0, 255, 60);
    private int _activeSlot;
    private bool _updatingUi;

    public event Action<int, LightingRgb>? ColorChanged;
    public event Action<int, LightingRgb>? DraftColorChanged;
    public event Action<bool>? AutoColorChanged;
    public event Action<bool>? EyedropperToggled;
    public event Action<LightingRgb>? FillAllRequested;
    public event Action? ClearAllRequested;

    public ColorEditorPanel()
    {
        InitializeComponent();
        RefreshSwatches();
        UpdateColorSlotVisibility();
    }

    public LightingRgb Color1 => _color1;
    public LightingRgb Color2 => _color2;
    public LightingRgb Color3 => _color3;
    public LightingRgb Color4 => _color4;
    public LightingRgb ActiveColor => _activeSlot switch
    {
        1 => _color2, 2 => _color3, 3 => _color4, _ => _color1
    };

    public static readonly DependencyProperty ColorSlotCountProperty = DependencyProperty.Register(
        nameof(ColorSlotCount), typeof(int), typeof(ColorEditorPanel),
        new PropertyMetadata(1, (d, _) => ((ColorEditorPanel)d).UpdateColorSlotVisibility()));

    public int ColorSlotCount
    {
        get => (int)GetValue(ColorSlotCountProperty);
        set => SetValue(ColorSlotCountProperty, value);
    }

    public static readonly DependencyProperty ShowPrimaryColorProperty = DependencyProperty.Register(
        nameof(ShowPrimaryColor), typeof(bool), typeof(ColorEditorPanel),
        new PropertyMetadata(true, (d, _) => ((ColorEditorPanel)d).UpdateColorSlotVisibility()));

    public static readonly DependencyProperty ShowSecondaryColorProperty = DependencyProperty.Register(
        nameof(ShowSecondaryColor), typeof(bool), typeof(ColorEditorPanel),
        new PropertyMetadata(false, (d, _) => ((ColorEditorPanel)d).UpdateColorSlotVisibility()));

    public bool ShowPrimaryColor
    {
        get => (bool)GetValue(ShowPrimaryColorProperty);
        set => SetValue(ShowPrimaryColorProperty, value);
    }

    public bool ShowSecondaryColor
    {
        get => (bool)GetValue(ShowSecondaryColorProperty);
        set => SetValue(ShowSecondaryColorProperty, value);
    }

    private void UpdateColorSlotVisibility()
    {
        if (GridColorInputs is null || ColorSlotSelector is null || PanelColorActions is null) return;
        bool hasColor = ShowPrimaryColor || ShowSecondaryColor || ColorSlotCount >= 2;
        int count = hasColor ? Math.Max(ColorSlotCount, (ShowPrimaryColor ? 1 : 0) + (ShowSecondaryColor ? 1 : 0)) : 0;
        GridColorInputs.Visibility = hasColor ? Visibility.Visible : Visibility.Collapsed;
        ColorInputsRow.Height = hasColor ? new GridLength(1, GridUnitType.Star) : GridLength.Auto;
        ColorSlotSelector.Visibility = count >= 2 ? Visibility.Visible : Visibility.Collapsed;
        PanelColorActions.Margin = hasColor ? new Thickness(0, 12, 0, 0) : new Thickness(0);
        PrimaryColorSlot.Visibility = count >= 2 ? Visibility.Visible : Visibility.Collapsed;
        SecondaryColorSlot.Visibility = count >= 2 ? Visibility.Visible : Visibility.Collapsed;
        ThirdColorSlot.Visibility = count >= 3 ? Visibility.Visible : Visibility.Collapsed;
        FourthColorSlot.Visibility = count >= 4 ? Visibility.Visible : Visibility.Collapsed;
        if (!hasColor) _activeSlot = 0;
        else if (count == 1 && ShowSecondaryColor && !ShowPrimaryColor) _activeSlot = 1;
        else if (count == 1) _activeSlot = 0;
        else if (_activeSlot >= count) _activeSlot = 0;
        SyncUiFromActiveColor();
    }

    private void ColorSlot_Checked(object sender, RoutedEventArgs e)
    {
        if (_updatingUi || Wheel is null) return;
        _activeSlot = ReferenceEquals(sender, SecondaryColorSlot) ? 1
            : ReferenceEquals(sender, ThirdColorSlot) ? 2
            : ReferenceEquals(sender, FourthColorSlot) ? 3 : 0;
        SyncUiFromActiveColor();
    }

    public static readonly DependencyProperty ShowAutoColorProperty = DependencyProperty.Register(
        nameof(ShowAutoColor), typeof(bool), typeof(ColorEditorPanel),
        new PropertyMetadata(true, (d, e) => ((ColorEditorPanel)d).SwitchAutoColor.Visibility = (bool)e.NewValue ? Visibility.Visible : Visibility.Collapsed));

    public static readonly DependencyProperty ShowEyedropperProperty = DependencyProperty.Register(
        nameof(ShowEyedropper), typeof(bool), typeof(ColorEditorPanel),
        new PropertyMetadata(true, (d, e) => ((ColorEditorPanel)d).BtnEyedropper.Visibility = (bool)e.NewValue ? Visibility.Visible : Visibility.Collapsed));

    public static readonly DependencyProperty ShowPaintActionsProperty = DependencyProperty.Register(
        nameof(ShowPaintActions), typeof(bool), typeof(ColorEditorPanel),
        new PropertyMetadata(true, (d, e) => ((ColorEditorPanel)d).GridPaintActions.Visibility = (bool)e.NewValue ? Visibility.Visible : Visibility.Collapsed));

    public bool ShowAutoColor
    {
        get => (bool)GetValue(ShowAutoColorProperty);
        set => SetValue(ShowAutoColorProperty, value);
    }

    public bool ShowEyedropper
    {
        get => (bool)GetValue(ShowEyedropperProperty);
        set => SetValue(ShowEyedropperProperty, value);
    }

    public bool ShowPaintActions
    {
        get => (bool)GetValue(ShowPaintActionsProperty);
        set => SetValue(ShowPaintActionsProperty, value);
    }

    public bool IsEyedropperActive
    {
        get => BtnEyedropper.IsChecked == true;
        set
        {
            if (BtnEyedropper.IsChecked == value) return;
            _updatingUi = true;
            BtnEyedropper.IsChecked = value;
            _updatingUi = false;
        }
    }

    public void AttachHost(ILightingEditorHost host)
    {
        _host = host;
        _customSwatches.Clear();
        _customSwatches.AddRange(host.LoadCustomSwatches());
        RefreshSwatches();
    }

    public void SetColors(LightingRgb color1, LightingRgb color2, bool autoColor)
    {
        _color1 = color1;
        _color2 = color2;
        _updatingUi = true;
        try
        {
            SwitchAutoColor.IsChecked = autoColor;
            SyncUiFromActiveColor();
        }
        finally
        {
            _updatingUi = false;
        }
    }

    public void SetExtendedColors(LightingRgb color3, LightingRgb color4)
    {
        bool was = _updatingUi;
        _updatingUi = true;
        try
        {
            _color3 = color3;
            _color4 = color4;
            UpdateColorSlotVisibility();
        }
        finally { _updatingUi = was; }
    }

    public void ApplyPickedColor(Color color)
    {
        IsEyedropperActive = false;
        SetActiveColor(LightingRgb.FromMediaColor(color), notify: true);
    }

    private void SetActiveColor(LightingRgb rgb, bool notify)
    {
        switch (_activeSlot)
        {
            case 1: _color2 = rgb; break;
            case 2: _color3 = rgb; break;
            case 3: _color4 = rgb; break;
            default: _color1 = rgb; break;
        }

        SyncUiFromActiveColor();
        if (notify)
            ColorChanged?.Invoke(_activeSlot, rgb);
    }

    private void SyncUiFromActiveColor()
    {
        bool was = _updatingUi;
        _updatingUi = true;
        try
        {
            PrimaryColorSlot.IsChecked = _activeSlot == 0;
            SecondaryColorSlot.IsChecked = _activeSlot == 1;
            ThirdColorSlot.IsChecked = _activeSlot == 2;
            FourthColorSlot.IsChecked = _activeSlot == 3;
            PrimarySlotSwatch.Background = CreateFrozenBrush(_color1.ToMediaColor());
            SecondarySlotSwatch.Background = CreateFrozenBrush(_color2.ToMediaColor());
            ThirdSlotSwatch.Background = CreateFrozenBrush(_color3.ToMediaColor());
            FourthSlotSwatch.Background = CreateFrozenBrush(_color4.ToMediaColor());
            var active = ActiveColor;
            var media = active.ToMediaColor();
            Wheel.SelectedColor = media;
            PreviewSwatch.Background = CreateFrozenBrush(media);
            if (!BoxHex.IsKeyboardFocused)
                BoxHex.Text = active.ToHex();
            if (!BoxRed.IsKeyboardFocused)
                BoxRed.Text = active.R.ToString(System.Globalization.CultureInfo.InvariantCulture);
            if (!BoxGreen.IsKeyboardFocused)
                BoxGreen.Text = active.G.ToString(System.Globalization.CultureInfo.InvariantCulture);
            if (!BoxBlue.IsKeyboardFocused)
                BoxBlue.Text = active.B.ToString(System.Globalization.CultureInfo.InvariantCulture);
        }
        finally
        {
            _updatingUi = was;
        }
    }

    private void Wheel_DraftColorChanged(object? sender, Color color)
    {
        if (_updatingUi) return;
        _updatingUi = true;
        var brush = CreateFrozenBrush(color);
        PreviewSwatch.Background = brush;
        var slotSwatch = _activeSlot switch
        {
            1 => SecondarySlotSwatch,
            2 => ThirdSlotSwatch,
            3 => FourthSlotSwatch,
            _ => PrimarySlotSwatch
        };
        slotSwatch.Background = brush;
        BoxHex.Text = $"#{color.R:X2}{color.G:X2}{color.B:X2}";
        BoxRed.Text = color.R.ToString(System.Globalization.CultureInfo.InvariantCulture);
        BoxGreen.Text = color.G.ToString(System.Globalization.CultureInfo.InvariantCulture);
        BoxBlue.Text = color.B.ToString(System.Globalization.CultureInfo.InvariantCulture);
        _updatingUi = false;
        DraftColorChanged?.Invoke(_activeSlot, LightingRgb.FromMediaColor(color));
    }

    private void Wheel_ColorChanged(object? sender, Color color)
    {
        if (_updatingUi) return;
        SetActiveColor(LightingRgb.FromMediaColor(color), notify: true);
    }

    private void BoxHex_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (_updatingUi) return;
        if (LightingRgb.TryParse(BoxHex.Text, out var rgb))
        {
            SetActiveColor(rgb, notify: true);
        }
    }

    private void BoxRgb_TextChanged(object sender, TextChangedEventArgs e)
    {
        if (_updatingUi) return;
        if (TryParseRgbBoxes(clamp: false, out var rgb))
            SetActiveColor(rgb, notify: true);
    }

    private void BoxRgb_LostFocus(object sender, RoutedEventArgs e)
    {
        if (_updatingUi) return;
        if (TryParseRgbBoxes(clamp: true, out var rgb))
        {
            SetActiveColor(rgb, notify: true);
            return;
        }
        bool was = _updatingUi;
        _updatingUi = true;
        try
        {
            var active = ActiveColor;
            BoxRed.Text = active.R.ToString(System.Globalization.CultureInfo.InvariantCulture);
            BoxGreen.Text = active.G.ToString(System.Globalization.CultureInfo.InvariantCulture);
            BoxBlue.Text = active.B.ToString(System.Globalization.CultureInfo.InvariantCulture);
        }
        finally { _updatingUi = was; }
    }

    private void BoxRgb_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key is Key.Up or Key.Down && sender is FrameworkElement { Tag: string channelText } && int.TryParse(channelText, out int channel))
        {
            StepChannel(channel, e.Key == Key.Up ? 1 : -1);
            e.Handled = true;
            return;
        }
        if (e.Key != Key.Enter) return;
        if (TryParseRgbBoxes(clamp: true, out var rgb))
            SetActiveColor(rgb, notify: true);
        e.Handled = true;
    }

    private void BtnRgbStep_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement { Tag: string tag }) return;
        int sep = tag.IndexOf(':');
        if (sep <= 0
            || !int.TryParse(tag[..sep], out int channel)
            || !int.TryParse(tag[(sep + 1)..], out int delta))
            return;
        StepChannel(channel, delta);
    }

    private void StepChannel(int channel, int delta)
    {
        var active = ActiveColor;
        var next = channel switch
        {
            0 => active with { R = (byte)Math.Clamp(active.R + delta, 0, 255) },
            1 => active with { G = (byte)Math.Clamp(active.G + delta, 0, 255) },
            2 => active with { B = (byte)Math.Clamp(active.B + delta, 0, 255) },
            _ => active
        };
        if (next != active)
            SetActiveColor(next, notify: true);
    }

    private bool TryParseRgbBoxes(bool clamp, out LightingRgb rgb)
    {
        rgb = default;
        if (!TryParseChannel(BoxRed.Text, clamp, out byte r)
            || !TryParseChannel(BoxGreen.Text, clamp, out byte g)
            || !TryParseChannel(BoxBlue.Text, clamp, out byte b))
            return false;
        rgb = new LightingRgb(r, g, b);
        return true;
    }

    private static bool TryParseChannel(string? text, bool clamp, out byte value)
    {
        value = 0;
        if (string.IsNullOrWhiteSpace(text)
            || !int.TryParse(text.Trim(), System.Globalization.NumberStyles.Integer, System.Globalization.CultureInfo.InvariantCulture, out int parsed))
            return false;
        if (!clamp && (parsed < 0 || parsed > 255))
            return false;
        value = (byte)Math.Clamp(parsed, 0, 255);
        return true;
    }

    private void BtnEyedropper_Changed(object sender, RoutedEventArgs e)
    {
        if (_updatingUi) return;
        EyedropperToggled?.Invoke(BtnEyedropper.IsChecked == true);
    }

    private void SwitchAutoColor_Changed(object sender, RoutedEventArgs e)
    {
        if (_updatingUi) return;
        AutoColorChanged?.Invoke(SwitchAutoColor.IsChecked == true);
    }

    private void BtnFillKeys_Click(object sender, RoutedEventArgs e) => FillAllRequested?.Invoke(ActiveColor);

    private void BtnClearKeys_Click(object sender, RoutedEventArgs e) => ClearAllRequested?.Invoke();

    private void RefreshSwatches()
    {
        PanelSwatches.Children.Clear();
        foreach (var preset in PresetSwatches)
            PanelSwatches.Children.Add(BuildSwatchButton(preset, removable: false));
        foreach (var custom in _customSwatches)
            PanelSwatches.Children.Add(BuildSwatchButton(custom, removable: true));

        var addBtn = new Button
        {
            Width = 22,
            Height = 22,
            Margin = new Thickness(0, 0, 4, 4),
            Padding = new Thickness(0),
            Cursor = Cursors.Hand,
            ToolTip = LocalizationService.Get("Lighting_Save_Swatch_Tooltip"),
            Style = (Style)FindResource("InlineResetButtonStyle"),
            Content = FindResource("Lucide.Plus")
        };
        addBtn.Click += (_, _) =>
        {
            var current = ActiveColor;
            if (PresetSwatches.Contains(current) || _customSwatches.Contains(current))
                return;
            _customSwatches.Add(current);
            if (_customSwatches.Count > MaxCustomSwatches)
                _customSwatches.RemoveAt(0);
            _host?.SaveCustomSwatches(_customSwatches);
            RefreshSwatches();
        };
        PanelSwatches.Children.Add(addBtn);
    }

    private Button BuildSwatchButton(LightingRgb rgb, bool removable)
    {
        var btn = new Button
        {
            Width = 22,
            Height = 22,
            Margin = new Thickness(0, 0, 4, 4),
            Padding = new Thickness(0),
            Cursor = Cursors.Hand,
            Background = CreateFrozenBrush(rgb.ToMediaColor()),
            BorderThickness = new Thickness(1),
            ToolTip = removable
                ? $"{rgb.ToHex()} ({LocalizationService.Get("Lighting_Right_Click_Remove")})"
                : rgb.ToHex()
        };
        btn.SetResourceReference(BorderBrushProperty, "BorderMainBrush");

        var template = new ControlTemplate(typeof(Button));
        var borderFactory = new FrameworkElementFactory(typeof(Border));
        borderFactory.SetValue(Border.CornerRadiusProperty, new CornerRadius(11));
        borderFactory.SetValue(Border.BackgroundProperty, new TemplateBindingExtension(BackgroundProperty));
        borderFactory.SetValue(Border.BorderBrushProperty, new TemplateBindingExtension(BorderBrushProperty));
        borderFactory.SetValue(Border.BorderThicknessProperty, new TemplateBindingExtension(BorderThicknessProperty));
        template.VisualTree = borderFactory;
        btn.Template = template;

        btn.Click += (_, _) => SetActiveColor(rgb, notify: true);
        if (removable)
        {
            btn.MouseRightButtonUp += (_, e) =>
            {
                _customSwatches.Remove(rgb);
                _host?.SaveCustomSwatches(_customSwatches);
                RefreshSwatches();
                e.Handled = true;
            };
        }
        return btn;
    }

    private static SolidColorBrush CreateFrozenBrush(Color c)
    {
        var b = new SolidColorBrush(c);
        b.Freeze();
        return b;
    }
}
