using System.ComponentModel;
using System.Globalization;
using PreySense.Core.Configuration;
using PreySense.Frontend.Localization;

namespace PreySense.Frontend.Services;

/// <summary>
/// Central localization façade: RESX lookup, culture selection, and live binding refresh.
/// </summary>
public sealed class LocalizationService : INotifyPropertyChanged
{
    public static LocalizationService Instance { get; } = new();

    public static readonly string[] Languages =
    [
        "en-US", "zh-CN", "zh-TW", "hi-IN", "es-ES", "fr-FR", "tr-TR"
    ];

    private string _currentLanguage = "en-US";

    public event PropertyChangedEventHandler? PropertyChanged;
    public event EventHandler? LanguageChanged;

    public static string CurrentLanguage => Instance._currentLanguage;

    public static int LanguageIndex => Math.Max(0, Array.IndexOf(Languages, CurrentLanguage));

    /// <summary>Indexer for live XAML bindings.</summary>
    public string this[string key] => Get(key);

    public static string Normalize(string? language)
    {
        if (string.IsNullOrWhiteSpace(language))
            return "en-US";
        if (language.Equals("zh-TW", StringComparison.OrdinalIgnoreCase)
            || language.Equals("zh-Hant", StringComparison.OrdinalIgnoreCase)
            || language.StartsWith("zh-Hant-", StringComparison.OrdinalIgnoreCase))
            return "zh-TW";
        if (language.StartsWith("zh", StringComparison.OrdinalIgnoreCase)) return "zh-CN";
        if (language.StartsWith("hi", StringComparison.OrdinalIgnoreCase)) return "hi-IN";
        if (language.StartsWith("es", StringComparison.OrdinalIgnoreCase)) return "es-ES";
        if (language.StartsWith("fr", StringComparison.OrdinalIgnoreCase)) return "fr-FR";
        if (language.StartsWith("tr", StringComparison.OrdinalIgnoreCase)) return "tr-TR";
        if (language.StartsWith("en", StringComparison.OrdinalIgnoreCase)) return "en-US";
        return "en-US";
    }

    public static void Initialize()
    {
        string saved = ConfigurationService.Instance.GetGeneralSettings().Language;
        if (string.IsNullOrWhiteSpace(saved))
            saved = CultureInfo.CurrentUICulture.Name;
        SetLanguage(saved, persist: false);
    }

    public static string Get(string? key)
    {
        if (string.IsNullOrEmpty(key))
            return string.Empty;
        return Strings.Get(key);
    }

    public static string Format(string key, params object?[] args)
        => string.Format(CultureInfo.CurrentUICulture, Get(key), args);

    /// <summary>Builds a window title as "PreySense • {page}".</summary>
    public static string WindowTitle(string pageKey)
        => Format(nameof(Strings.WindowTitle_Format), Get(pageKey));

    /// <summary>Builds a subtitle suffix as " • {page}".</summary>
    public static string WindowSubtitle(string pageKey)
        => Format(nameof(Strings.WindowSubtitle_Format), Get(pageKey));

    public static void SetLanguage(string language, bool persist = true)
        => Instance.SetLanguageCore(language, persist);

    private void SetLanguageCore(string language, bool persist)
    {
        string normalized = Normalize(language);
        bool changed = normalized != _currentLanguage
            || !string.Equals(CultureInfo.CurrentUICulture.Name, normalized, StringComparison.OrdinalIgnoreCase);

        _currentLanguage = normalized;
        CultureInfo.CurrentUICulture = CultureInfo.GetCultureInfo(normalized);
        // Intentionally do not change CurrentCulture — telemetry/number formatting stays invariant/user-regional.

        if (persist)
            ConfigurationService.Instance.ScheduleUpdate(cfg => cfg.General.Language = _currentLanguage);

        if (!changed)
            return;

        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(string.Empty));
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs("Item[]"));
        LanguageChanged?.Invoke(this, EventArgs.Empty);

        var app = System.Windows.Application.Current;
        // Window language refresh must stay on the WPF dispatcher; skip when called off-thread
        // (tests / background) — PropertyChanged still updates bound loc strings.
        if (app is null || !app.Dispatcher.CheckAccess())
            return;

        foreach (System.Windows.Window window in app.Windows)
        {
            window.Language = System.Windows.Markup.XmlLanguage.GetLanguage(_currentLanguage);
            RefreshComboItemTemplates(window);
        }
    }

    private static void RefreshComboItemTemplates(System.Windows.DependencyObject root)
    {
        if (root is System.Windows.Controls.ComboBox combo && combo.ItemsSource != null && combo.Items.Count > 0)
            combo.Items.Refresh();

        int count = System.Windows.Media.VisualTreeHelper.GetChildrenCount(root);
        for (int i = 0; i < count; i++)
            RefreshComboItemTemplates(System.Windows.Media.VisualTreeHelper.GetChild(root, i));
    }
}
