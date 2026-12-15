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
    public event Action<bool>? FourColorsChanged;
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

    public static readonly DependencyProperty ShowFourColorOptionProperty = DependencyProperty.Register(
        nameof(ShowFourColorOption), typeof(bool), typeof(ColorEditorPanel),
        new PropertyMetadata(false, (d, _) => ((ColorEditorPanel)d).UpdateColorSlotVisibility()));

    public bool ShowFourColorOption
    {
        get => (bool)GetValue(ShowFourColorOptionProperty);
        set => SetValue(ShowFourColorOptionProperty, value);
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
        if (GridColorInputs is null || ColorSlotSelector is null || PanelColorActions is null || SwitchFourColors is null) return;
        bool hasColor = ShowPrimaryColor || ShowSecondaryColor;
        GridColorInputs.Visibility = hasColor ? Visibility.Visible : Visibility.Collapsed;
        ColorSlotSelector.Visibility = ShowPrimaryColor && ShowSecondaryColor ? Visibility.Visible : Visibility.Collapsed;
        PanelColorActions.Margin = hasColor ? new Thickness(0, 12, 0, 0) : new Thickness(0);
        SwitchFourColors.Visibility = ShowFourColorOption ? Visibility.Visible : Visibility.Collapsed;
        bool showExtra = ShowFourColorOption && SwitchFourColors.IsChecked == true;
        ThirdColorSlot.Visibility = FourthColorSlot.Visibility = showExtra ? Visibility.Visible : Visibility.Collapsed;
        if (!ShowSecondaryColor) _activeSlot = 0;
        else if (!ShowPrimaryColor) _activeSlot = 1;
        else if (!showExtra && _activeSlot > 1) _activeSlot = 0;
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

    public void SetExtendedColors(LightingRgb color3, LightingRgb color4, bool enabled)
    {
        bool was = _updatingUi;
        _updatingUi = true;
        try
        {
            _color3 = color3;
            _color4 = color4;
            SwitchFourColors.IsChecked = enabled;
            UpdateColorSlotVisibility();
        }
        finally { _updatingUi = was; }
    }

    private void SwitchFourColors_Changed(object sender, RoutedEventArgs e)
    {
        if (_updatingUi || SwitchFourColors is null) return;
        UpdateColorSlotVisibility();
        FourColorsChanged?.Invoke(SwitchFourColors.IsChecked == true);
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
            BoxHex.Text = active.ToHex();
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
