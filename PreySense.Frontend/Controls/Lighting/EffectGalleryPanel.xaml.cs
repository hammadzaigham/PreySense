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
    private const double DefaultCardWidth = 226;
    private const double MinCardWidth = 200;
    private const double MaxCardWidth = 280;
    private const double CardGap = 8;
    private const double ShowcaseIntervalSeconds = 6.0;

    private sealed record CardItem(
        LightingEffectDescriptor Effect,
        Button CardButton,
        EffectThumbnailControl Thumbnail,
        Border Outline,
        Border PlayingBadge,
        ToggleButton StarButton);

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
    private readonly Dictionary<string, ToggleButton> _chips = new(StringComparer.Ordinal);

    private ILightingEditorHost? _host;
    private Window? _ownerWindow;
    private LightingKeyboardTopology _topology = LightingKeyboardTopology.PerKey;
    private string _activeFilter = AllFilter;
    private string? _highlightedId = "__UNSET__";
    private bool _active;
    private bool _languageSubscribed;
    private double _lastTick;
    private double _nextPress;
    private int _ticks;
    private int _lastVisibleCount;

    private List<LightingEffectDescriptor> _playlist = [];
    private int _playlistIndex;
    private double _showUntilSeconds;
    private string? _effectBeforeShowcase;

    public event Action<LightingEffectDescriptor>? EffectChosen;
    public event Action? CustomizeRequested;

    public bool IsActive => _active;
    public bool IsShowcasing => _playlist.Count > 0;

    public EffectGalleryPanel()
    {
        InitializeComponent();

        _previewTimer = new DispatcherTimer(DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(66) };
        _previewTimer.Tick += (_, _) => TickPreviews();

        _showcaseTimer = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromMilliseconds(100) };
        _showcaseTimer.Tick += (_, _) => TickShowcase();

        LocalizationService.Instance.LanguageChanged += OnLanguageChanged;
        _languageSubscribed = true;

        Loaded += OnLoaded;
        IsVisibleChanged += (_, _) => SyncPreviewTimerState();
        Unloaded += (_, _) => Shutdown();
    }

    public void Initialize(ILightingEditorHost host, LightingKeyboardTopology topology)
    {
        if (_host != null)
            _host.FavoritesChanged -= OnFavoritesChanged;
        _host = host;
        _topology = topology;
        _host.FavoritesChanged += OnFavoritesChanged;
        if (!_languageSubscribed)
        {
            LocalizationService.Instance.LanguageChanged += OnLanguageChanged;
            _languageSubscribed = true;
        }
        RebuildCatalog();
        UpdatePlayAllButtonState();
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
            SyncPreviewTimerState();
            HighlightActiveEffect(_host?.Settings.ActiveEffectId);
        }
        else
        {
            _previewTimer.Stop();
            ReleaseAllThumbnails();
        }
    }

    public void HighlightActiveEffect(string? effectId)
    {
        if (string.Equals(_highlightedId, effectId, StringComparison.OrdinalIgnoreCase))
            return;

        _highlightedId = effectId;
        CardItem? matched = null;
        foreach (var card in _cards)
        {
            bool playing = string.Equals(card.Effect.Id, effectId, StringComparison.OrdinalIgnoreCase);
            if (playing)
            {
                matched = card;
                card.Outline.SetResourceReference(Border.BorderBrushProperty, "AccentBrush");
            }
            else
            {
                card.Outline.BorderBrush = Brushes.Transparent;
            }
            card.PlayingBadge.Visibility = playing ? Visibility.Visible : Visibility.Collapsed;
        }

        string? displayName = matched?.Effect.DefaultName
            ?? (string.Equals(effectId, "mode", StringComparison.OrdinalIgnoreCase)
                ? LocalizationService.Get("Mode")
                : null);

        if (!string.IsNullOrWhiteSpace(displayName))
        {
            IconSelectedStatus.Visibility = Visibility.Visible;
            TextSelectedEffect.Text = LocalizationService.Format("Lighting_Selected_0", displayName);
        }
        else
        {
            IconSelectedStatus.Visibility = Visibility.Collapsed;
            TextSelectedEffect.Text = string.Empty;
        }

        UpdateFilterCountDisplay();
    }

    public void StopShowcase(bool keep)
    {
        if (_playlist.Count == 0 && !_showcaseTimer.IsEnabled)
        {
            UpdatePlayAllButtonState();
            return;
        }

        _showcaseTimer.Stop();
        var prevId = _effectBeforeShowcase;
        _playlist = [];
        _effectBeforeShowcase = null;
        UpdatePlayAllButtonState();
        _host?.SetDemoAudio(false);

        if (!keep && _host != null && !string.IsNullOrWhiteSpace(prevId))
        {
            var prev = _cards.FirstOrDefault(c => string.Equals(c.Effect.Id, prevId, StringComparison.OrdinalIgnoreCase))?.Effect;
            _host.SelectEffect(prevId);
            HighlightActiveEffect(prevId);
            if (prev != null) EffectChosen?.Invoke(prev);
        }
    }

    public void Shutdown()
    {
        AttachOwnerWindow(null);
        StopShowcase(keep: true);
        SetActive(false);
        if (_host != null)
            _host.FavoritesChanged -= OnFavoritesChanged;
        if (_languageSubscribed)
        {
            LocalizationService.Instance.LanguageChanged -= OnLanguageChanged;
            _languageSubscribed = false;
        }
    }

    private void OnLoaded(object sender, RoutedEventArgs e)
    {
        AttachOwnerWindow(Window.GetWindow(this));
        SyncPreviewTimerState();
    }

    private void AttachOwnerWindow(Window? owner)
    {
        if (ReferenceEquals(_ownerWindow, owner))
            return;

        if (_ownerWindow != null)
        {
            _ownerWindow.IsVisibleChanged -= OnOwnerWindowIsVisibleChanged;
            _ownerWindow.StateChanged -= OnOwnerWindowVisibilityOrStateChanged;
        }

        _ownerWindow = owner;

        if (_ownerWindow != null)
        {
            _ownerWindow.IsVisibleChanged += OnOwnerWindowIsVisibleChanged;
            _ownerWindow.StateChanged += OnOwnerWindowVisibilityOrStateChanged;
        }
    }

    private void OnOwnerWindowIsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e) => SyncPreviewTimerState();

    private void OnOwnerWindowVisibilityOrStateChanged(object? sender, EventArgs e) => SyncPreviewTimerState();

    private void SyncPreviewTimerState()
    {
        bool canRun = _active
            && IsVisible
            && (_ownerWindow is null || (_ownerWindow.IsVisible && _ownerWindow.WindowState != WindowState.Minimized));

        if (canRun)
        {
            if (!_previewTimer.IsEnabled)
            {
                _watch.Restart();
                _lastTick = 0;
                _nextPress = 0;
                _previewTimer.Start();
            }
        }
        else
        {
            _previewTimer.Stop();
            ReleaseAllThumbnails();
        }
    }

    private void ReleaseAllThumbnails()
    {
        foreach (var card in _cards)
        {
            if (card.Thumbnail.HoldsBitmap)
                card.Thumbnail.Release();
        }
    }

    private void OnLanguageChanged(object? sender, EventArgs e)
    {
        if (!Dispatcher.CheckAccess())
        {
            _ = Dispatcher.BeginInvoke(() => OnLanguageChanged(sender, e));
            return;
        }
        if (_host != null) RebuildCatalog();
        UpdatePlayAllButtonState();
    }

    private void RebuildCatalog()
    {
        if (_host is null) return;

        bool wasActive = _active;
        double savedScrollOffset = GalleryScroll.VerticalOffset;
        _previewTimer.Stop();
        if (IsShowcasing)
            StopShowcase(keep: true);

        _cards.Clear();
        _chips.Clear();
        PanelChips.Children.Clear();
        PanelCards.Children.Clear();

        var effects = _host.GetEffects(_topology);
        var favorites = _host.GetFavorites();

        AddChip(AllFilter, LocalizationService.Get("All"));
        AddChip(FavoritesFilter, LocalizationService.Get("Lighting_Favorites"));
        foreach (string cat in LightingCategoryIds.Order)
        {
            if (effects.Any(e => e.Category == cat))
                AddChip(cat, LocalizationService.Get(LightingCategoryIds.CategoryResourceKey(cat)));
        }

        if (_chips.TryGetValue(_activeFilter, out var selectedChip))
            selectedChip.IsChecked = true;
        else
        {
            _activeFilter = AllFilter;
            _chips[AllFilter].IsChecked = true;
        }

        var addedIds = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        foreach (string cat in LightingCategoryIds.Order)
        {
            foreach (var fx in effects.Where(e => e.Category == cat))
            {
                if (!addedIds.Add(fx.Id)) continue;
                var card = BuildCard(fx, favorites.Contains(fx.Id));
                _cards.Add(card);
                PanelCards.Children.Add(card.CardButton);
            }
        }

        foreach (var fx in effects)
        {
            if (!addedIds.Add(fx.Id)) continue;
            var card = BuildCard(fx, favorites.Contains(fx.Id));
            _cards.Add(card);
            PanelCards.Children.Add(card.CardButton);
        }

        _highlightedId = "__UNSET__";
        ApplyFilter();
        HighlightActiveEffect(_host.Settings.ActiveEffectId);
        GalleryScroll.ScrollToVerticalOffset(savedScrollOffset);

        if (wasActive) SyncPreviewTimerState();
    }

    private void AddChip(string key, string label)
    {
        var chip = new ToggleButton
        {
            Content = label,
            IsChecked = key == _activeFilter
        };
        if (TryFindResource("GalleryChipStyle") is Style chipStyle)
            chip.Style = chipStyle;
        AutomationProperties.SetName(chip, label);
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

    private CardItem BuildCard(LightingEffectDescriptor effect, bool isFavorite)
    {
        var thumb = new EffectThumbnailControl(_host!, effect, _topology)
        {
            Height = 72,
            HorizontalAlignment = HorizontalAlignment.Stretch
        };

        var checkIcon = new ThemedIcon
        {
            Width = 11,
            Height = 11,
            StrokeThickness = 2.2
        };
        if (TryFindResource("Lucide.Check") is Geometry checkGeo)
            checkIcon.Data = checkGeo;
        checkIcon.SetResourceReference(Control.ForegroundProperty, "TextOnAccentBrush");

        var badge = new Border
        {
            Width = 20,
            Height = 20,
            CornerRadius = new CornerRadius(10),
            Margin = new Thickness(5),
            HorizontalAlignment = HorizontalAlignment.Right,
            VerticalAlignment = VerticalAlignment.Top,
            Visibility = Visibility.Collapsed,
            IsHitTestVisible = false,
            Child = checkIcon
        };
        badge.SetResourceReference(Border.BackgroundProperty, "AccentBrush");

        var star = new ToggleButton
        {
            IsChecked = isFavorite,
            VerticalAlignment = VerticalAlignment.Center,
            ToolTip = LocalizationService.Get("Lighting_Favorite_Tooltip")
        };
        if (TryFindResource("GalleryStarButtonStyle") is Style starStyle)
            star.Style = starStyle;
        UpdateStarAccessibility(star, effect, isFavorite);
        star.Click += (_, e) =>
        {
            e.Handled = true;
            bool fav = star.IsChecked == true;
            UpdateStarAccessibility(star, effect, fav);
            _host?.SetFavorite(effect.Id, fav);
        };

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
            Margin = new Thickness(0, 1, 0, 0),
            TextTrimming = TextTrimming.CharacterEllipsis
        };
        tagText.SetResourceReference(TextBlock.ForegroundProperty, "TextMutedBrush");

        var labels = new StackPanel
        {
            VerticalAlignment = VerticalAlignment.Center,
            Margin = new Thickness(0, 0, 6, 0)
        };
        labels.Children.Add(nameText);
        labels.Children.Add(tagText);

        var metaGrid = new Grid { Margin = new Thickness(2, 0, 0, 0) };
        metaGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        metaGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        Grid.SetColumn(labels, 0);
        Grid.SetColumn(star, 1);
        metaGrid.Children.Add(labels);
        metaGrid.Children.Add(star);

        var thumbContainer = new Grid { Margin = new Thickness(0, 0, 0, 8) };
        thumbContainer.Children.Add(thumb);
        thumbContainer.Children.Add(badge);

        var cardStack = new StackPanel();
        cardStack.Children.Add(thumbContainer);
        cardStack.Children.Add(metaGrid);

        var outline = new Border
        {
            CornerRadius = new CornerRadius(8),
            BorderThickness = new Thickness(2),
            BorderBrush = Brushes.Transparent,
            Padding = new Thickness(8),
            Child = cardStack
        };

        var btn = new Button
        {
            Content = outline,
            Width = DefaultCardWidth,
            Height = double.NaN,
            Margin = new Thickness(0, 0, CardGap, CardGap),
            Cursor = Cursors.Hand
        };
        if (TryFindResource("GalleryCardButtonStyle") is Style cardButtonStyle)
            btn.Style = cardButtonStyle;
        AutomationProperties.SetName(btn, effect.DefaultName);
        btn.Click += (_, _) =>
        {
            if (IsShowcasing)
                StopShowcase(keep: true);
            _host?.SelectEffect(effect.Id);
            HighlightActiveEffect(effect.Id);
            EffectChosen?.Invoke(effect);
        };

        return new CardItem(effect, btn, thumb, outline, badge, star);
    }

    private static void UpdateStarAccessibility(ToggleButton star, LightingEffectDescriptor effect, bool isFavorite)
    {
        string action = LocalizationService.Get(isFavorite ? "Remove_from_Favorites" : "Add_to_Favorites");
        AutomationProperties.SetName(star, $"{effect.DefaultName} — {action}");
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
            UpdateStarAccessibility(card.StarButton, card.Effect, fav);
        }
        if (_activeFilter == FavoritesFilter) ApplyFilter();
    }

    private void SearchBox_TextChanged(object sender, TextChangedEventArgs e) => ApplyFilter();

    private void ApplyFilter()
    {
        if (_host is null) return;
        string query = SearchBox.Text?.Trim() ?? string.Empty;
        var favorites = _host.GetFavorites();

        int visibleCount = 0;
        foreach (var card in _cards)
        {
            bool match = _activeFilter switch
            {
                AllFilter => true,
                FavoritesFilter => favorites.Contains(card.Effect.Id),
                _ => string.Equals(card.Effect.Category, _activeFilter, StringComparison.Ordinal)
            };
            if (match && query.Length > 0)
            {
                string catName = LocalizationService.Get(LightingCategoryIds.CategoryResourceKey(card.Effect.Category));
                match = card.Effect.DefaultName.Contains(query, StringComparison.OrdinalIgnoreCase)
                        || card.Effect.Id.Contains(query, StringComparison.OrdinalIgnoreCase)
                        || catName.Contains(query, StringComparison.OrdinalIgnoreCase);
            }

            card.CardButton.Visibility = match ? Visibility.Visible : Visibility.Collapsed;
            if (match)
                visibleCount++;
            else if (card.Thumbnail.HoldsBitmap)
                card.Thumbnail.Release();
        }

        _lastVisibleCount = visibleCount;
        UpdateCardLayout();
        UpdateFilterCountDisplay();

        TextEmpty.Text = _activeFilter == FavoritesFilter && query.Length == 0
            ? LocalizationService.Get("Lighting_No_Favorites")
            : LocalizationService.Get("Lighting_No_Matching_Effects");
        TextEmpty.Visibility = visibleCount > 0 ? Visibility.Collapsed : Visibility.Visible;
    }

    private void UpdateFilterCountDisplay()
    {
        string query = SearchBox.Text?.Trim() ?? string.Empty;
        bool isFiltered = query.Length > 0 || _activeFilter != AllFilter;
        if (!isFiltered)
        {
            TextFilterCount.Visibility = Visibility.Collapsed;
            TextFilterCount.Text = string.Empty;
            return;
        }

        TextFilterCount.Visibility = Visibility.Visible;
        TextFilterCount.Text = string.IsNullOrEmpty(TextSelectedEffect.Text)
            ? _lastVisibleCount.ToString()
            : $"· {_lastVisibleCount}";
    }

    private void GalleryScroll_SizeChanged(object sender, SizeChangedEventArgs e) => UpdateCardLayout();

    private void PanelCards_SizeChanged(object sender, SizeChangedEventArgs e) => UpdateCardLayout();

    private void UpdateCardLayout()
    {
        if (_cards.Count == 0)
            return;

        double available = PanelCards.ActualWidth;
        if (available <= 0 && GalleryScroll.ViewportWidth > CardGap)
            available = GalleryScroll.ViewportWidth - CardGap;

        int cols = 4;
        double cardWidth = DefaultCardWidth;
        if (available > 0)
        {
            cols = Math.Clamp((int)Math.Floor((available + CardGap) / (MinCardWidth + CardGap)), 1, 4);
            cardWidth = Math.Min(MaxCardWidth, Math.Floor((available - CardGap * (cols - 1)) / cols));
            if (cardWidth < 120)
                cardWidth = Math.Max(120, available);
        }

        int visibleIndex = 0;
        foreach (var card in _cards)
        {
            if (card.CardButton.Visibility != Visibility.Visible)
                continue;

            bool isLastInRow = ((visibleIndex + 1) % cols) == 0;
            if (Math.Abs(card.CardButton.Width - cardWidth) > 0.25)
                card.CardButton.Width = cardWidth;

            var targetMargin = new Thickness(0, 0, isLastInRow ? 0 : CardGap, CardGap);
            if (card.CardButton.Margin != targetMargin)
                card.CardButton.Margin = targetMargin;

            visibleIndex++;
        }
    }

    private void TickPreviews()
    {
        if (!_active || _host is null || !IsVisible)
            return;

        var owner = _ownerWindow ?? Window.GetWindow(this);
        if (owner is { IsVisible: false } or { WindowState: WindowState.Minimized })
        {
            _previewTimer.Stop();
            ReleaseAllThumbnails();
            return;
        }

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

        double viewHeight = GalleryScroll.ViewportHeight > 0 ? GalleryScroll.ViewportHeight : 460;
        var settings = _host.Settings;
        foreach (var card in _cards)
        {
            if (card.CardButton.Visibility != Visibility.Visible)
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
            else if (card.Thumbnail.HoldsBitmap && now - card.Thumbnail.LastSeenSeconds > 1.5)
            {
                card.Thumbnail.Release();
            }
        }
    }

    // ---- Showcase & Bottom Actions ----

    private void BtnPlayAll_Click(object sender, RoutedEventArgs e)
    {
        if (IsShowcasing)
            StopShowcase(keep: false);
        else
            StartShowcase();
    }

    private void BtnCustomize_Click(object sender, RoutedEventArgs e)
    {
        if (IsShowcasing)
            StopShowcase(keep: true);
        CustomizeRequested?.Invoke();
    }

    private void StartShowcase()
    {
        if (_host is null) return;
        _playlist = _cards
            .Where(c => c.CardButton.Visibility == Visibility.Visible)
            .Select(c => c.Effect)
            .Where(e => !e.IsHardwareEffect && e.Id is not ("custom" or "animation" or "hnd-focus"))
            .ToList();
        if (_playlist.Count == 0) return;

        _effectBeforeShowcase ??= _host.Settings.ActiveEffectId;
        _host.SetDemoAudio(true);
        UpdatePlayAllButtonState();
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
        _showUntilSeconds = Environment.TickCount64 / 1000.0 + ShowcaseIntervalSeconds;

        var card = _cards.FirstOrDefault(c => string.Equals(c.Effect.Id, fx.Id, StringComparison.OrdinalIgnoreCase));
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

    private void UpdatePlayAllButtonState()
    {
        bool active = IsShowcasing;
        BtnPlayAll.Tag = active ? "Active" : "Idle";
        if (TryFindResource(active ? "Lucide.Square" : "Lucide.Play") is Geometry geo)
            IconPlayAll.Data = geo;

        string label = LocalizationService.Get(active ? "Lighting_Stop" : "Lighting_Play_All");
        TextPlayAll.Text = label;
        AutomationProperties.SetName(BtnPlayAll, label);
    }
}
