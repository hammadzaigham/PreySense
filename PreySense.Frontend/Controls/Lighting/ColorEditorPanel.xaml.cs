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
        SyncUiFromActiveColor();
    }

    public LightingRgb Color1 => _color1;
    public LightingRgb Color2 => _color2;
    public LightingRgb ActiveColor => _activeSlot == 1 ? _color2 : _color1;

    public static readonly DependencyProperty ShowColor2Property = DependencyProperty.Register(
        nameof(ShowColor2), typeof(bool), typeof(ColorEditorPanel),
        new PropertyMetadata(true, (d, e) => ((ColorEditorPanel)d).OnShowColor2Changed((bool)e.NewValue)));

    public static readonly DependencyProperty ShowAutoColorProperty = DependencyProperty.Register(
        nameof(ShowAutoColor), typeof(bool), typeof(ColorEditorPanel),
        new PropertyMetadata(true, (d, e) => ((ColorEditorPanel)d).SwitchAutoColor.Visibility = (bool)e.NewValue ? Visibility.Visible : Visibility.Collapsed));

    public static readonly DependencyProperty ShowEyedropperProperty = DependencyProperty.Register(
        nameof(ShowEyedropper), typeof(bool), typeof(ColorEditorPanel),
        new PropertyMetadata(true, (d, e) => ((ColorEditorPanel)d).BtnEyedropper.Visibility = (bool)e.NewValue ? Visibility.Visible : Visibility.Collapsed));

    public static readonly DependencyProperty ShowPaintActionsProperty = DependencyProperty.Register(
        nameof(ShowPaintActions), typeof(bool), typeof(ColorEditorPanel),
        new PropertyMetadata(true, (d, e) => ((ColorEditorPanel)d).GridPaintActions.Visibility = (bool)e.NewValue ? Visibility.Visible : Visibility.Collapsed));

    public bool ShowColor2
    {
        get => (bool)GetValue(ShowColor2Property);
        set => SetValue(ShowColor2Property, value);
    }

    private void OnShowColor2Changed(bool value)
    {
        RadioColor2.Visibility = value ? Visibility.Visible : Visibility.Collapsed;
        PanelColorSlots.Visibility = value ? Visibility.Visible : Visibility.Collapsed;
        if (!value && _activeSlot == 1)
        {
            _activeSlot = 0;
            RadioColor1.IsChecked = true;
            SyncUiFromActiveColor();
        }
    }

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

    public void ApplyPickedColor(Color color)
    {
        IsEyedropperActive = false;
        SetActiveColor(LightingRgb.FromMediaColor(color), notify: true);
    }

    private void SetActiveColor(LightingRgb rgb, bool notify)
    {
        if (_activeSlot == 1) _color2 = rgb;
        else _color1 = rgb;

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
            SwatchColor1.Background = CreateFrozenBrush(_color1.ToMediaColor());
            SwatchColor2.Background = CreateFrozenBrush(_color2.ToMediaColor());
            var active = ActiveColor;
            var media = active.ToMediaColor();
            Wheel.SelectedColor = media;
            PreviewSwatch.Background = CreateFrozenBrush(media);
            BoxHex.Text = active.ToHex();
        }
        finally
        {
            _updatingUi = was;
        }
    }

    private void ColorSlot_Checked(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded) return;
        _activeSlot = ReferenceEquals(sender, RadioColor2) ? 1 : 0;
        SyncUiFromActiveColor();
    }

    private void Wheel_DraftColorChanged(object? sender, Color color)
    {
        if (_updatingUi) return;
        _updatingUi = true;
        PreviewSwatch.Background = CreateFrozenBrush(color);
        BoxHex.Text = $"#{color.R:X2}{color.G:X2}{color.B:X2}";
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
