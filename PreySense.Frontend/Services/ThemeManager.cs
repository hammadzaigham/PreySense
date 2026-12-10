using System;
using System.Collections.Generic;
using System.Windows;
using PreySense.Overlay;
using System.Windows.Media;
using PreySense.Core.Configuration;

namespace PreySense.Frontend.Services;

public static class ThemeManager
{
    private static ResourceDictionary? _activeThemeDictionary;
    private static bool _watchingSystemAccent;
    private static Color? _lastWindowsAccent;

    public static ApplicationTheme CurrentTheme { get; private set; } = GeneralConfig.DefaultTheme;
    public static bool IsLightTheme { get; private set; }
    public static bool IsGlassTheme => CurrentTheme == ApplicationTheme.Glass && IsGlassSupported;
    public static bool IsGlassSupported => OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22621);

    private static readonly IReadOnlyDictionary<string, Color> GlassPalette = new Dictionary<string, Color>
    {
        ["WindowBgColor"] = Parse("#520A0C10"),
        ["ToastSurfaceColor"] = Parse("#E00A0C10"),
        ["CardBgColor"] = Parse("#3814161C"),
        ["ElevatedCardBgColor"] = Parse("#44181B22"),
        ["ButtonMainColor"] = Parse("#4A1B1E26"),
        ["ButtonSecondColor"] = Parse("#3812141A"),
        ["ButtonHoverColor"] = Parse("#66242832"),
        ["BorderMainColor"] = Parse("#34FFFFFF"),
        ["BorderSecondColor"] = Parse("#1EFFFFFF"),
        ["ControlTrackColor"] = Parse("#501E222A"),
        ["DisabledControlColor"] = Parse("#402A2E38"),
        ["ControlTrackFillColor"] = Parse("#FF00AEC7"),
        ["ControlSelectedColor"] = Parse("#4800AEC7"),
        ["ControlActiveColor"] = Parse("#FF00AEC7"),
        ["AccentColor"] = Parse("#00AEC7"),
        ["TextOnAccentColor"] = Parse("#061317"),
        ["TextPrimaryColor"] = Parse("#F5F6FA"),
        ["TextSecondaryColor"] = Parse("#B6BCC8"),
        ["TextMutedColor"] = Parse("#8B92A0")
    };

    private static readonly IReadOnlyDictionary<string, (Color Dark, Color Light)> Palette =
        new Dictionary<string, (Color, Color)>
        {
            ["WindowBgColor"] = (Parse("#000000"), Parse("#F3F4F6")),
            ["CardBgColor"] = (Parse("#080808"), Parse("#FFFFFF")),
            ["ElevatedCardBgColor"] = (Parse("#101010"), Parse("#E8EBEF")),
            ["ButtonMainColor"] = (Parse("#181818"), Parse("#E3E6EB")),
            ["ButtonSecondColor"] = (Parse("#2A2A2A"), Parse("#C9CED6")),
            ["ButtonHoverColor"] = (Parse("#222222"), Parse("#D7DBE1")),
            ["BorderMainColor"] = (Parse("#2A2A2A"), Parse("#E2E6ED")),
            ["BorderSecondColor"] = (Parse("#1A1A1A"), Parse("#E2E6ED")),
            ["TextPrimaryColor"] = (Parse("#F2F4F8"), Parse("#111418")),
            ["IconForegroundColor"] = (Parse("#E8ECF2"), Parse("#1F242D")),
            ["TextSecondaryColor"] = (Parse("#A2AAB8"), Parse("#4D5562")),
            ["TextMutedColor"] = (Parse("#8E96A4"), Parse("#636C7A")),
            ["AccentColor"] = (Parse("#00AEC7"), Parse("#007A8C")),
            ["TextOnAccentColor"] = (Parse("#061317"), Parse("#FFFFFF")),
            ["ControlTrackColor"] = (Parse("#181818"), Parse("#DDE1E8")),
            ["DisabledControlColor"] = (Parse("#141414"), Parse("#D5DAE2")),
            ["ControlTrackFillColor"] = (Parse("#00AEC7"), Parse("#007A8C")),
            ["ControlThumbColor"] = (Parse("#E8ECF2"), Parse("#FFFFFF")),
            ["ControlThumbHoverColor"] = (Parse("#FFFFFF"), Parse("#F8FAFC")),
            ["ControlThumbPressedColor"] = (Parse("#00AEC7"), Parse("#007A8C")),
            ["ControlSelectedColor"] = (Parse("#142C33"), Parse("#E4F6FA")),
            ["ControlSelectedBorderColor"] = (Parse("#8C00AEC7"), Parse("#8C007A8C")),
            ["ControlFocusedBorderColor"] = (Parse("#00AEC7"), Parse("#007A8C")),
            ["ControlActiveColor"] = (Parse("#00AEC7"), Parse("#007A8C")),
            ["ControlThumbBorderColor"] = (Parse("#000000"), Parse("#566274")),
            ["ToastSurfaceColor"] = (Parse("#FF080808"), Parse("#F4FFFFFF")),
            ["WarningSurfaceColor"] = (Parse("#2A1810"), Parse("#FFF4E8")),
            ["WarningSurfaceSubtleColor"] = (Parse("#251A10"), Parse("#FFF8EF")),
            ["WarningTextColor"] = (Parse("#F5B041"), Parse("#8A4500")),
            ["SuccessSurfaceColor"] = (Parse("#142618"), Parse("#EAF8EF")),
            ["SuccessTextColor"] = (Parse("#82E0AA"), Parse("#176B38")),
            ["PlaceholderTextColor"] = (Parse("#7D8594"), Parse("#636C7A"))
        };

    public static ApplicationTheme LoadAndApply()
    {
        var theme = GeneralConfig.DefaultTheme;
        try { theme = ResolveTheme(ConfigurationService.Instance.GetCurrent().General); }
        catch { }
        Apply(theme, persist: false);
        return theme;
    }

    public static ApplicationTheme ResolveTheme(GeneralConfig general) =>
        general.Theme ?? GeneralConfig.DefaultTheme;

    public static void Apply(bool isLight, bool persist = true) =>
        Apply(isLight ? ApplicationTheme.Light : ApplicationTheme.Dark, persist);

    public static void Apply(ApplicationTheme theme, bool persist = true)
    {
        if (!Enum.IsDefined(theme)) throw new ArgumentOutOfRangeException(nameof(theme));
        CurrentTheme = theme;
        var config = ConfigurationService.Instance.GetCurrent();
        bool isLight = IsLightTheme = theme is ApplicationTheme.Light or ApplicationTheme.Paper ||
            (theme == ApplicationTheme.Custom && ThemePalettes.Luminance(ThemePalettes.Application(theme, config.General).Background) > 0.179);
        bool glass = IsGlassTheme;
        var palette = theme is not (ApplicationTheme.Dark or ApplicationTheme.Light or ApplicationTheme.Glass)
            ? Expand(ThemePalettes.Application(theme, config.General))
            : null;
        Color ResolveBase(string key)
        {
            if (glass && GlassPalette.TryGetValue(key, out var translucent)) return translucent;
            if (palette is not null && palette.TryGetValue(key, out var themed)) return themed;
            return isLight ? Palette[key].Light : Palette[key].Dark;
        }

        // The accent is a separate layer; do not change the chosen theme's surfaces,
        // typography, warning/error colors, or overlay's independent palette.
        Color? accentOverride = null;
        Color Resolve(string key)
        {
            if (accentOverride is not { } accent) return ResolveBase(key);
            return key switch
            {
                "AccentColor" or "ControlTrackFillColor" or "ControlThumbPressedColor" or
                    "ControlFocusedBorderColor" or "ControlActiveColor" => accent,
                "TextOnAccentColor" => Luminance(accent) > 0.179 ? Colors.Black : Colors.White,
                "ControlSelectedColor" => glass ? Color.FromArgb(0x48, accent.R, accent.G, accent.B)
                    : Mix(ResolveBase("ButtonMainColor"), accent, 0.18),
                "ControlSelectedBorderColor" => Color.FromArgb(0x8C, accent.R, accent.G, accent.B),
                _ => ResolveBase(key)
            };
        }
        TrayIconManager.ApplyMenuTheme(isLight);
        if (Application.Current is { } app)
        {
            void ApplyToApp()
            {
                if (!_watchingSystemAccent)
                {
                    SystemParameters.StaticPropertyChanged += OnSystemAccentChanged;
                    _watchingSystemAccent = true;
                }
                _lastWindowsAccent = config.General.AccentMode == AccentColorMode.Windows
                    ? SystemParameters.WindowGlassColor : null;
                accentOverride = ResolveAccentOverride(config.General, _lastWindowsAccent);
                Motion.SuspendBrushTransitionsForThemeChange();
                ApplyThemeResourceDictionary(app.Resources, theme);
                foreach (string key in Palette.Keys)
                {
                    var color = Resolve(key);
                    app.Resources[key] = color;
                    SetBrush(key.Replace("Color", "Brush", StringComparison.Ordinal), color);
                }

                var accent = Resolve("AccentColor");
                app.Resources["AccentSubtleColor"] = Color.FromArgb(0x24, accent.R, accent.G, accent.B);
                SetBrush("SelectedTileGradientBrush", Resolve("ControlSelectedColor"));
                SetBrush("ButtonRaisedBgBrush", Resolve("ButtonMainColor"));
                SetBrush("ButtonRaisedBorderBrush", Resolve("BorderMainColor"));
                SetBrush("WindowHostBgBrush", glass ? Colors.Transparent : Resolve("WindowBgColor"));
                // Glass popups use a translucent tint over DWM acrylic (PopupGlassBackdrop).
                SetBrush("PopupBgBrush", glass ? Parse("#EB0F1117") : isLight ? Colors.White : Resolve("ElevatedCardBgColor"));
                SetBrush("PopupBorderBrush", glass ? Parse("#38FFFFFF") : Resolve("BorderMainColor"));
                SetBrush("PopupItemHoverBrush", Resolve("ButtonHoverColor"));
                SetBrush("PopupItemSelectedBrush", Resolve("ControlSelectedColor"));
                SetBrush("BorderSubtleBrush", Resolve("BorderSecondColor"));
                SetBrush("ElevatedCardBgBrush", Resolve("ElevatedCardBgColor"));
                SetBrush("SurfaceOverlayLightBrush", glass ? Parse("#20FFFFFF") : isLight ? Parse("#14000000") : Parse("#18FFFFFF"));

                SetBrush("WindowShellBgBrush", Resolve("WindowBgColor"));
                SetBrush("WindowShellBorderBrush", glass ? Parse("#2CFFFFFF") : Resolve("BorderMainColor"));
                SetBrush("SeparatorBrush", glass ? Parse("#22FFFFFF") : Resolve("BorderSecondColor"));
                app.Resources["WindowShellBorderThickness"] = new Thickness(0);
                app.Resources["SelectedControlBorderThickness"] = new Thickness(1);
                SetBrush("InputBgBrush", Resolve("ButtonMainColor"));
                SetBrush("InputFocusBgBrush", glass || palette is not null ? Resolve("ButtonHoverColor") : Resolve("ButtonMainColor"));
                app.Resources["MainSectionMargin"] = new Thickness(0, 0, 0, glass ? 10 : 8);

                // Active performance modes use a subtle accent-tinted surface in Dark/Light and match ButtonRaisedBgBrush in Glass.
                SetBrush("PerformanceModeActiveBrush", glass ? GlassPalette["ButtonMainColor"] : Resolve("ControlSelectedColor"));

                PopupGlassBackdrop.RefreshTheme();

                foreach (Window window in app.Windows)
                {
                    WindowSystemShadow.RefreshTheme(window);
                    window.InvalidateVisual();
                }
            }

            if (app.Dispatcher is null || app.Dispatcher.CheckAccess())
                ApplyToApp();
            else if (app.Dispatcher.Thread.IsAlive)
                app.Dispatcher.Invoke(ApplyToApp);
        }

        if (persist && config.General.Theme != theme)
        {
            try
            {
                ConfigurationService.Instance.ScheduleUpdate(cfg => cfg.General.Theme = theme);
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Theme preference save failed: {ex}");
            }
        }

        if (config.Overlay.Theme == OverlayTheme.MatchApplication)
            HardwareOverlayManager.RefreshAppearance();
    }

    internal static Color? ResolveAccentOverride(GeneralConfig config, Color? windowsAccent)
    {
        Color? color = config.AccentMode switch
        {
            AccentColorMode.Windows => windowsAccent,
            AccentColorMode.Custom when ThemePalettes.IsRgb(config.CustomAccentColor) => Parse(config.CustomAccentColor),
            _ => null
        };
        return color is { } value ? Color.FromRgb(value.R, value.G, value.B) : null;
    }

    private static void OnSystemAccentChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName != nameof(SystemParameters.WindowGlassColor) ||
            Application.Current is not { } app || app.Dispatcher.HasShutdownStarted)
            return;
        void Refresh()
        {
            var general = ConfigurationService.Instance.GetCurrent().General;
            if (general.AccentMode == AccentColorMode.Windows && _lastWindowsAccent != SystemParameters.WindowGlassColor)
                Apply(CurrentTheme, persist: false);
        }
        if (app.Dispatcher.CheckAccess()) Refresh();
        else _ = app.Dispatcher.InvokeAsync(Refresh);
    }

    private static Dictionary<string, Color> Expand(ApplicationPalette seed)
    {
        var background = Parse(seed.Background);
        var surface = Parse(seed.Surface);
        var control = Parse(seed.Control);
        var text = Parse(seed.Text);
        var secondary = Parse(seed.Secondary);
        var border = Parse(seed.Border);
        var accent = Parse(seed.Accent);
        var onAccent = Luminance(accent) > 0.179 ? Colors.Black : Colors.White;
        var hover = Mix(control, text, 0.10);
        var selected = Mix(control, accent, 0.18);
        return new()
        {
            ["WindowBgColor"] = background, ["CardBgColor"] = surface,
            // Telemetry pills sit on cards; use the control face so chips stay distinct (Graphite
            // Mix(surface, control, 0.45) was only ~#282828 on #232323 and read as the card).
            ["ElevatedCardBgColor"] = control,
            ["ButtonMainColor"] = control, ["ButtonSecondColor"] = Mix(surface, control, 0.4),
            ["ButtonHoverColor"] = hover, ["BorderMainColor"] = border,
            ["BorderSecondColor"] = Mix(surface, border, 0.65),
            ["TextPrimaryColor"] = text, ["IconForegroundColor"] = text,
            ["TextSecondaryColor"] = secondary, ["TextMutedColor"] = secondary,
            ["PlaceholderTextColor"] = secondary, ["AccentColor"] = accent, ["TextOnAccentColor"] = onAccent,
            ["ControlTrackColor"] = Mix(control, border, 0.35), ["DisabledControlColor"] = Mix(surface, border, 0.45),
            ["ControlTrackFillColor"] = accent, ["ControlThumbColor"] = secondary,
            ["ControlThumbHoverColor"] = text, ["ControlThumbPressedColor"] = accent,
            ["ControlSelectedColor"] = selected, ["ControlSelectedBorderColor"] = Color.FromArgb(140, accent.R, accent.G, accent.B),
            ["ControlFocusedBorderColor"] = accent, ["ControlActiveColor"] = accent,
            ["ControlThumbBorderColor"] = background, ["ToastSurfaceColor"] = surface
        };
    }

    private static double Luminance(Color color)
    {
        static double Linear(byte channel) => channel <= 10 ? channel / 3294.6 : Math.Pow((channel / 255d + 0.055) / 1.055, 2.4);
        return 0.2126 * Linear(color.R) + 0.7152 * Linear(color.G) + 0.0722 * Linear(color.B);
    }

    private static Color Mix(Color a, Color b, double amount)
    {
        byte Blend(byte x, byte y) => (byte)Math.Round(x + (y - x) * amount);
        return Color.FromRgb(Blend(a.R, b.R), Blend(a.G, b.G), Blend(a.B, b.B));
    }

    private static void ApplyThemeResourceDictionary(ResourceDictionary appResources, ApplicationTheme theme)
    {
        if (_activeThemeDictionary is not null)
        {
            appResources.MergedDictionaries.Remove(_activeThemeDictionary);
            _activeThemeDictionary = null;
        }

        string? xamlName = theme switch
        {
            ApplicationTheme.Graphite => "Graphite",
            ApplicationTheme.OledBlack => "OledBlack",
            ApplicationTheme.Midnight => "Midnight",
            ApplicationTheme.Obsidian => "Obsidian",
            ApplicationTheme.Ember => "Ember",
            ApplicationTheme.Forest => "Forest",
            ApplicationTheme.Paper => "Paper",
            _ => null
        };
        if (xamlName is null)
            return;

        try
        {
            var uri = new Uri($"pack://application:,,,/PreySense;component/Themes/{xamlName}.xaml", UriKind.Absolute);
            var dict = new ResourceDictionary { Source = uri };
            appResources.MergedDictionaries.Add(dict);
            _activeThemeDictionary = dict;
        }
        catch (Exception ex)
        {
            AppLogger.Debug(() => $"Theme dictionary '{xamlName}.xaml' skipped: {ex.Message}");
        }
    }

    private static Color Parse(string value) => (Color)ColorConverter.ConvertFromString(value);

    private static void SetBrush(string key, Color color) =>
        SetBrush(Application.Current.Resources, key, color);

    private static void SetBrush(ResourceDictionary resources, string key, Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        resources[key] = brush;
    }
}
