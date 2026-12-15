using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Linq;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Controls.Lighting;

public partial class EffectGalleryPanel : UserControl
{
    private const string AllFilter = "__ALL__";
    private const string FavoritesFilter = "__FAVORITES__";
    private const double CardWidth = 224;

    private sealed record CardItem(
        LightingEffectDescriptor Effect,
        Button CardButton,
        EffectThumbnailControl Thumbnail,
        Border Outline,
        Border PlayingBadge,
        ToggleButton StarButton,
        SectionGroup Section);

    private sealed class SectionGroup(string category, StackPanel panel)
    {
        public string Category { get; } = category;
        public StackPanel Panel { get; } = panel;
        public List<CardItem> Cards { get; } = [];
    }

    private static readonly int[] TypingSampleCells = LightingCellGeometry.Keys
        .Where(k => k.Bounds.Y >= 40 && k.Bounds.X < 850)
        .Select(k => k.Cell)
        .ToArray();

    private readonly DispatcherTimer _previewTimer;
    private readonly DispatcherTimer _showcaseTimer;
    private readonly Stopwatch _watch = new();
    private readonly Random _random = new();
    private readonly List<int> _previewPresses = [];
    private readonly List<CardItem> _cards = [];
    private readonly List<SectionGroup> _sections = [];
    private readonly Dictionary<string, ToggleButton> _chips = new(StringComparer.Ordinal);

    private ILightingEditorHost? _host;
    private LightingKeyboardTopology _topology = LightingKeyboardTopology.PerKey;
    private string _activeFilter = AllFilter;
    private string? _highlightedId;
    private bool _active;
    private double _lastTick;
    private double _nextPress;
    private int _ticks;

    private List<LightingEffectDescriptor> _playlist = [];
    private int _playlistIndex;
    private double _showUntilSeconds;
    private string? _effectBeforeShowcase;

    public event Action<LightingEffectDescriptor>? EffectChosen;

    public bool IsActive => _active;
    public bool IsShowcasing => _playlist.Count > 0;

    public EffectGalleryPanel()
    {
        InitializeComponent();

        _previewTimer = new DispatcherTimer(DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(66) };
        _previewTimer.Tick += (_, _) => TickPreviews();

        _showcaseTimer = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromMilliseconds(100) };
        _showcaseTimer.Tick += (_, _) => TickShowcase();

        PopulateIntervalItems();
        LocalizationService.Instance.LanguageChanged += OnLanguageChanged;
        Unloaded += (_, _) => Shutdown();
    }

    public void Initialize(ILightingEditorHost host, LightingKeyboardTopology topology)
    {
        if (_host != null)
            _host.FavoritesChanged -= OnFavoritesChanged;
        _host = host;
        _topology = topology;
        _host.FavoritesChanged += OnFavoritesChanged;
        RebuildCatalog();
    }

    public void UpdateTopology(LightingKeyboardTopology topology)
    {
        if (_topology == topology || _host is null) return;
        _topology = topology;
        RebuildCatalog();
    }

    public void SetActive(bool on)
    {
        if (_active == on) return;
        _active = on;
        if (on)
        {
            _watch.Restart();
            _lastTick = 0;
            _nextPress = 0;
            _previewTimer.Start();
            HighlightActiveEffect(_host?.Settings.ActiveEffectId);
        }
        else
        {
            _previewTimer.Stop();
            foreach (var card in _cards)
                card.Thumbnail.Release();
        }
    }

    public void HighlightActiveEffect(string? effectId)
    {
        if (string.Equals(_highlightedId, effectId, StringComparison.OrdinalIgnoreCase))
            return;
        _highlightedId = effectId;
        foreach (var card in _cards)
        {
            bool playing = string.Equals(card.Effect.Id, effectId, StringComparison.OrdinalIgnoreCase);
            if (playing)
                card.Outline.SetResourceReference(Border.BorderBrushProperty, "AccentBrush");
            else
                card.Outline.BorderBrush = Brushes.Transparent;
            card.PlayingBadge.Visibility = playing ? Visibility.Visible : Visibility.Collapsed;
        }
    }

    public void Shutdown()
    {
        StopShowcase(keep: true);
        SetActive(false);
        if (_host != null)
            _host.FavoritesChanged -= OnFavoritesChanged;
        LocalizationService.Instance.LanguageChanged -= OnLanguageChanged;
    }

    private void OnLanguageChanged(object? sender, EventArgs e)
    {
        PopulateIntervalItems();
        if (_host != null) RebuildCatalog();
    }

    private void PopulateIntervalItems()
    {
        int selected = ComboShowcaseInterval.SelectedIndex >= 0 ? ComboShowcaseInterval.SelectedIndex : 1;
        ComboShowcaseInterval.ItemsSource = new[] { 5, 8, 15, 30 }
            .Select(s => LocalizationService.Format("Lighting_Showcase_Seconds_0", s))
            .ToArray();
        ComboShowcaseInterval.SelectedIndex = selected;
    }

    private void RebuildCatalog()
    {
        if (_host is null) return;

        bool wasActive = _active;
        _previewTimer.Stop();

        _cards.Clear();
        _sections.Clear();
        _chips.Clear();
        PanelChips.Children.Clear();
        PanelSections.Children.Clear();

        var effects = _host.GetEffects(_topology);
        var favorites = _host.GetFavorites();

        AddChip(AllFilter, $"{LocalizationService.Get("All")} ({effects.Count})");
        AddChip(FavoritesFilter, $"★ {LocalizationService.Get("Lighting_Favorites")}");
        foreach (string cat in LightingCategoryIds.Order)
        {
            int count = effects.Count(e => e.Category == cat);
            if (count > 0)
            {
                string catLabel = LocalizationService.Get(LightingCategoryIds.CategoryResourceKey(cat));
                AddChip(cat, $"{catLabel} ({count})");
            }
        }
        if (_chips.TryGetValue(_activeFilter, out var selectedChip))
            selectedChip.IsChecked = true;
        else
        {
            _activeFilter = AllFilter;
            _chips[AllFilter].IsChecked = true;
        }

        foreach (string cat in LightingCategoryIds.Order)
        {
            var inCategory = effects.Where(e => e.Category == cat).ToList();
            if (inCategory.Count == 0) continue;

            var headerText = new TextBlock
            {
                Text = LocalizationService.Get(LightingCategoryIds.CategoryResourceKey(cat)),
                FontSize = 14,
                FontWeight = FontWeights.SemiBold,
                Margin = new Thickness(0, 6, 0, 2)
            };
            headerText.SetResourceReference(TextBlock.ForegroundProperty, "TextPrimaryBrush");

            var descText = new TextBlock
            {
                Text = LocalizationService.Get(LightingCategoryIds.CategoryDescriptionKey(cat)),
                FontSize = 11.5,
                Margin = new Thickness(0, 0, 0, 8),
                TextWrapping = TextWrapping.Wrap
            };
            descText.SetResourceReference(TextBlock.ForegroundProperty, "TextMutedBrush");

            var wrap = new WrapPanel();
            var stack = new StackPanel { Margin = new Thickness(0, 0, 0, 12) };
            stack.Children.Add(headerText);
            stack.Children.Add(descText);
            stack.Children.Add(wrap);

            var section = new SectionGroup(cat, stack);
            foreach (var fx in inCategory)
            {
                var card = BuildCard(fx, section, favorites.Contains(fx.Id));
                section.Cards.Add(card);
                _cards.Add(card);
                wrap.Children.Add(card.CardButton);
            }

            _sections.Add(section);
            PanelSections.Children.Add(stack);
        }

        PanelSections.Children.Add(TextEmpty);
        ApplyFilter();
        HighlightActiveEffect(_host.Settings.ActiveEffectId);

        if (wasActive) _previewTimer.Start();
    }

    private void AddChip(string key, string label)
    {
        var chip = new ToggleButton
        {
            Content = label,
            Margin = new Thickness(0, 0, 6, 6),
            Padding = new Thickness(10, 5, 10, 5),
            Cursor = Cursors.Hand,
            IsChecked = key == _activeFilter
        };
        chip.Click += (_, _) =>
        {
            _activeFilter = key;
            foreach (var (k, c) in _chips) c.IsChecked = k == key;
            ApplyFilter();
            GalleryScroll.ScrollToTop();
        };
        _chips[key] = chip;
        PanelChips.Children.Add(chip);
    }

    private CardItem BuildCard(LightingEffectDescriptor effect, SectionGroup section, bool isFavorite)
    {
        var thumb = new EffectThumbnailControl(_host!, effect, _topology) { Width = CardWidth - 20 };

        var badgeText = new TextBlock
        {
            Text = LocalizationService.Get("Lighting_Playing"),
            FontSize = 10.5,
            FontWeight = FontWeights.SemiBold
        };
        badgeText.SetResourceReference(TextBlock.ForegroundProperty, "TextOnAccentBrush");

        var badge = new Border
        {
            CornerRadius = new CornerRadius(4),
            Padding = new Thickness(6, 2, 6, 2),
            Margin = new Thickness(4),
            HorizontalAlignment = HorizontalAlignment.Left,
            VerticalAlignment = VerticalAlignment.Top,
            Visibility = Visibility.Collapsed,
            Child = badgeText
        };
        badge.SetResourceReference(Border.BackgroundProperty, "AccentBrush");

        var star = new ToggleButton
        {
            Content = isFavorite ? "★" : "☆",
            Width = 26,
            Height = 26,
            Padding = new Thickness(0),
            Cursor = Cursors.Hand,
            IsChecked = isFavorite,
            ToolTip = LocalizationService.Get("Lighting_Favorite_Tooltip")
        };
        AutomationProperties.SetName(star, effect.DefaultName);
        star.Click += (_, e) =>
        {
            e.Handled = true;
            bool fav = star.IsChecked == true;
            star.Content = fav ? "★" : "☆";
            _host?.SetFavorite(effect.Id, fav);
        };
        DockPanel.SetDock(star, Dock.Right);

        var nameText = new TextBlock
        {
            Text = effect.DefaultName,
            FontSize = 12.5,
            FontWeight = FontWeights.SemiBold,
            TextTrimming = TextTrimming.CharacterEllipsis
        };
        nameText.SetResourceReference(TextBlock.ForegroundProperty, "TextPrimaryBrush");

        var tagText = new TextBlock
        {
            Text = DescribeEffect(effect),
            FontSize = 11,
            TextTrimming = TextTrimming.CharacterEllipsis
        };
        tagText.SetResourceReference(TextBlock.ForegroundProperty, "TextMutedBrush");

        var metaPanel = new DockPanel();
        metaPanel.Children.Add(star);
        var labels = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 6, 0) };
        labels.Children.Add(nameText);
        labels.Children.Add(tagText);
        metaPanel.Children.Add(labels);

        var thumbContainer = new Grid { Margin = new Thickness(0, 0, 0, 8) };
        thumbContainer.Children.Add(thumb);
        thumbContainer.Children.Add(badge);

        var cardStack = new StackPanel();
        cardStack.Children.Add(thumbContainer);
        cardStack.Children.Add(metaPanel);

        var outline = new Border
        {
            CornerRadius = new CornerRadius(8),
            BorderThickness = new Thickness(2),
            BorderBrush = Brushes.Transparent,
            Padding = new Thickness(8),
            Child = cardStack
        };
        outline.SetResourceReference(Border.BackgroundProperty, "CardBgBrush");

        var btn = new Button
        {
            Content = outline,
            Width = CardWidth,
            Margin = new Thickness(0, 0, 8, 8),
            Padding = new Thickness(0),
            BorderThickness = new Thickness(0),
            Background = Brushes.Transparent,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Cursor = Cursors.Hand
        };
        AutomationProperties.SetName(btn, effect.DefaultName);
        btn.Click += (_, _) =>
        {
            StopShowcase(keep: true);
            _host?.SelectEffect(effect.Id);
            HighlightActiveEffect(effect.Id);
            EffectChosen?.Invoke(effect);
        };

        return new CardItem(effect, btn, thumb, outline, badge, star, section);
    }

    private static string DescribeEffect(LightingEffectDescriptor effect)
    {
        if (effect.UsesAudio) return $"♪ {LocalizationService.Get("Lighting_Tag_Music")}";
        if (effect.UsesKeys) return $"⌨ {LocalizationService.Get("Lighting_Tag_Typing")}";
        if (effect.IsHardwareEffect) return LocalizationService.Get("Lighting_Tag_Hardware");
        return LocalizationService.Get(LightingCategoryIds.CategoryResourceKey(effect.Category));
    }

    private void OnFavoritesChanged(object? sender, EventArgs e)
    {
        if (_host is null) return;
        var favorites = _host.GetFavorites();
        foreach (var card in _cards)
        {
            bool fav = favorites.Contains(card.Effect.Id);
            card.StarButton.IsChecked = fav;
            card.StarButton.Content = fav ? "★" : "☆";
        }
        if (_activeFilter == FavoritesFilter) ApplyFilter();
    }

    private void SearchBox_TextChanged(object sender, TextChangedEventArgs e) => ApplyFilter();

    private void ApplyFilter()
    {
        if (_host is null) return;
        string query = SearchBox.Text?.Trim() ?? string.Empty;
        var favorites = _host.GetFavorites();
        bool any = false;

        foreach (var section in _sections)
        {
            bool sectionVisible = false;
            string catName = LocalizationService.Get(LightingCategoryIds.CategoryResourceKey(section.Category));
            foreach (var card in section.Cards)
            {
                bool match = _activeFilter switch
                {
                    AllFilter => true,
                    FavoritesFilter => favorites.Contains(card.Effect.Id),
                    _ => string.Equals(card.Effect.Category, _activeFilter, StringComparison.Ordinal)
                };
                if (match && query.Length > 0)
                {
                    match = card.Effect.DefaultName.Contains(query, StringComparison.OrdinalIgnoreCase)
                            || catName.Contains(query, StringComparison.OrdinalIgnoreCase);
                }
                card.CardButton.Visibility = match ? Visibility.Visible : Visibility.Collapsed;
                sectionVisible |= match;
            }
            section.Panel.Visibility = sectionVisible ? Visibility.Visible : Visibility.Collapsed;
            any |= sectionVisible;
        }

        TextEmpty.Text = _activeFilter == FavoritesFilter && query.Length == 0
            ? LocalizationService.Get("Lighting_No_Favorites")
            : LocalizationService.Get("Lighting_No_Matching_Effects");
        TextEmpty.Visibility = any ? Visibility.Collapsed : Visibility.Visible;
    }

    private void TickPreviews()
    {
        if (!_active || _host is null) return;
        var owner = Window.GetWindow(this);
        if (owner is { IsVisible: false } or { WindowState: WindowState.Minimized })
            return;
        if (owner is { IsActive: false } && _ticks++ % 3 != 0)
            return;

        double now = _watch.Elapsed.TotalSeconds;
        double dt = Math.Clamp(now - _lastTick, 0.0, 0.1);
        _lastTick = now;

        _previewPresses.Clear();
        if (now >= _nextPress && TypingSampleCells.Length > 0)
        {
            _previewPresses.Add(TypingSampleCells[_random.Next(TypingSampleCells.Length)]);
            _nextPress = now + 0.12 + _random.NextDouble() * 0.35;
        }

        double viewHeight = GalleryScroll.ViewportHeight > 0 ? GalleryScroll.ViewportHeight : 600;
        var settings = _host.Settings;
        foreach (var card in _cards)
        {
            if (card.CardButton.Visibility != Visibility.Visible || card.Section.Panel.Visibility != Visibility.Visible)
                continue;

            bool inView;
            try
            {
                var pt = card.CardButton.TranslatePoint(new Point(0, 0), GalleryScroll);
                inView = pt.Y + card.CardButton.ActualHeight >= -20 && pt.Y <= viewHeight + 20;
            }
            catch
            {
                inView = true;
            }

            if (inView)
            {
                card.Thumbnail.Advance(now, dt, settings, _previewPresses);
                card.Thumbnail.LastSeenSeconds = now;
            }
            else if (card.Thumbnail.HoldsBitmap && now - card.Thumbnail.LastSeenSeconds > 2.0)
            {
                card.Thumbnail.Release();
            }
        }
    }

    // ---- Showcase ----

    private double IntervalSeconds => ComboShowcaseInterval.SelectedIndex switch
    {
        0 => 5.0,
        2 => 15.0,
        3 => 30.0,
        _ => 8.0
    };

    private void BtnPlayAll_Click(object sender, RoutedEventArgs e) => StartShowcase();
    private void BtnShowcasePrev_Click(object sender, RoutedEventArgs e) => ShowShowcaseItem(_playlistIndex - 1);
    private void BtnShowcaseNext_Click(object sender, RoutedEventArgs e) => ShowShowcaseItem(_playlistIndex + 1);
    private void BtnShowcaseKeep_Click(object sender, RoutedEventArgs e) => StopShowcase(keep: true);
    private void BtnShowcaseStop_Click(object sender, RoutedEventArgs e) => StopShowcase(keep: false);

    private void StartShowcase()
    {
        if (_host is null) return;
        _playlist = _cards
            .Where(c => c.CardButton.Visibility == Visibility.Visible && c.Section.Panel.Visibility == Visibility.Visible)
            .Select(c => c.Effect)
            .Where(e => !e.IsHardwareEffect && e.Id is not ("custom" or "animation" or "hnd-focus"))
            .ToList();
        if (_playlist.Count == 0) return;

        _effectBeforeShowcase ??= _host.Settings.ActiveEffectId;
        _host.SetDemoAudio(true);
        BannerShowcase.Visibility = Visibility.Visible;
        BtnPlayAll.IsEnabled = false;
        ShowShowcaseItem(0);
        _showcaseTimer.Start();
    }

    private void ShowShowcaseItem(int index)
    {
        if (_playlist.Count == 0 || _host is null) return;
        _playlistIndex = ((index % _playlist.Count) + _playlist.Count) % _playlist.Count;
        var fx = _playlist[_playlistIndex];
        _host.SelectEffect(fx.Id);
        HighlightActiveEffect(fx.Id);
        EffectChosen?.Invoke(fx);
        _showUntilSeconds = Environment.TickCount64 / 1000.0 + IntervalSeconds;

        TextShowcaseTitle.Text = fx.DefaultName;
        string catLabel = LocalizationService.Get(LightingCategoryIds.CategoryResourceKey(fx.Category));
        TextShowcaseNote.Text = $"{LocalizationService.Format("Lighting_Showcase_Progress_0_1", _playlistIndex + 1, _playlist.Count)} · {catLabel}";

        var card = _cards.FirstOrDefault(c => c.Effect.Id == fx.Id);
        card?.CardButton.BringIntoView();
    }

    private void TickShowcase()
    {
        if (_playlist.Count == 0 || _host is null) return;
        var current = _playlist[_playlistIndex];
        if (!string.Equals(_host.Settings.ActiveEffectId, current.Id, StringComparison.OrdinalIgnoreCase))
        {
            StopShowcase(keep: true);
            return;
        }
        if (current.UsesKeys && _random.NextDouble() < 0.5 && TypingSampleCells.Length > 0)
            _host.NotifyKeyPress(TypingSampleCells[_random.Next(TypingSampleCells.Length)]);

        if (Environment.TickCount64 / 1000.0 >= _showUntilSeconds)
            ShowShowcaseItem(_playlistIndex + 1);
    }

    public void StopShowcase(bool keep)
    {
        if (_playlist.Count == 0 && BannerShowcase.Visibility != Visibility.Visible)
            return;

        _showcaseTimer.Stop();
        var prevId = _effectBeforeShowcase;
        _playlist = [];
        _effectBeforeShowcase = null;
        BannerShowcase.Visibility = Visibility.Collapsed;
        BtnPlayAll.IsEnabled = true;
        _host?.SetDemoAudio(false);

        if (!keep && _host != null && !string.IsNullOrWhiteSpace(prevId))
        {
            var prev = _cards.FirstOrDefault(c => c.Effect.Id == prevId)?.Effect;
            _host.SelectEffect(prevId);
            HighlightActiveEffect(prevId);
            if (prev != null) EffectChosen?.Invoke(prev);
        }
    }
}
