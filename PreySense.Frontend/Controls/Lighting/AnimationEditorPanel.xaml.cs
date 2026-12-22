using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using Microsoft.Win32;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;
using AnimationEffect = PreySense.Lighting.AnimationEffect;
using CompiledAnimation = PreySense.Lighting.CompiledAnimation;
using EngineFrame = PreySense.Lighting.Frame;

namespace PreySense.Frontend.Controls.Lighting;

public partial class AnimationEditorPanel : UserControl
{
    private sealed class EditFrame
    {
        public LightingRgb[] Cells = new LightingRgb[LightingCellGeometry.CellCount];
        public double Hold = 0.5;
        public double Fade;
        public EditFrame Copy() => new() { Cells = (LightingRgb[])Cells.Clone(), Hold = Hold, Fade = Fade };
    }

    private sealed class AnimationFrameThumb : FrameworkElement
    {
        private const double ThumbWidth = 112;
        private static readonly double Scale = ThumbWidth / LightingCellGeometry.LayoutWidth;
        private static readonly SolidColorBrush BgBrush = CreateFrozen(Color.FromRgb(18, 20, 28));
        private static readonly SolidColorBrush OffBrush = CreateFrozen(Color.FromRgb(42, 44, 56));
        private static readonly (int Cell, Rect Rect)[] KeyRects = LightingCellGeometry.Keys
            .Select(k => (k.Cell, new Rect(k.Bounds.X * Scale, k.Bounds.Y * Scale, Math.Max(1.2, k.Bounds.Width * Scale), Math.Max(1.2, k.Bounds.Height * Scale))))
            .ToArray();
        private readonly Dictionary<LightingRgb, SolidColorBrush> _brushes = new();

        public LightingRgb[] Cells { get; set; }

        public AnimationFrameThumb(LightingRgb[] cells)
        {
            Cells = cells;
            Width = ThumbWidth;
            Height = LightingCellGeometry.LayoutHeight * Scale;
        }

        protected override void OnRender(DrawingContext dc)
        {
            dc.DrawRoundedRectangle(BgBrush, null, new Rect(0, 0, Width, Height), 4, 4);
            foreach (var (cell, rect) in KeyRects)
            {
                var c = cell < Cells.Length ? Cells[cell] : LightingRgb.Black;
                if (c == LightingRgb.Black)
                {
                    dc.DrawRectangle(OffBrush, null, rect);
                }
                else
                {
                    if (!_brushes.TryGetValue(c, out var b))
                    {
                        if (_brushes.Count > 128) _brushes.Clear();
                        b = CreateFrozen(c.ToMediaColor());
                        _brushes[c] = b;
                    }
                    dc.DrawRectangle(b, null, rect);
                }
            }
        }

        private static SolidColorBrush CreateFrozen(Color c)
        {
            var b = new SolidColorBrush(c);
            b.Freeze();
            return b;
        }
    }

    private const int MaxUndoSteps = 100;
    private const int MaxUndoFrames = 5000;

    private readonly DispatcherTimer _saveTimer;
    private readonly DispatcherTimer _playTimer;
    private readonly LightingRgb[] _liveBuffer = new LightingRgb[LightingCellGeometry.CellCount];
    private readonly List<EditFrame> _frames = [];
    private readonly List<(Border Card, AnimationFrameThumb Thumb, TextBlock IndexLabel, TextBlock DurationLabel)> _thumbs = [];
    private readonly List<(List<EditFrame> Frames, int Selected)> _undo = [];
    private readonly List<(List<EditFrame> Frames, int Selected)> _redo = [];

    private ILightingEditorHost? _host;
    private LightingKeyboardTopology _topology = LightingKeyboardTopology.PerKey;
    private LightingLedEditor[]? _zoneSelectors;
    private int _selectedZone = -1;
    private string? _currentName;
    private EditFrame? _copiedFrame;
    private LightingMusicReaction _music = LightingMusicReaction.None;
    private int _selectedIndex;
    private int _playingHighlightIndex = -1;
    private CompiledAnimation? _previewCompiled;
    private readonly EngineFrame _previewFrame = new();
    private readonly Stopwatch _playWatch = new();
    private double _previewPhase;
    private double _lastPreviewSeconds;
    private string _shownHoldText = "0.50";
    private string _shownFadeText = "0.00";
    private bool _loading;
    private bool _strokeOpen;
    private bool _updatingTools;
    private string? _lastMergeKey;
    private DateTime _lastMergeUtc;
    private Border? _dragCard;
    private int _dragSourceIndex = -1;
    private int _dragTargetIndex = -1;
    private Point _dragStartPoint;
    private bool _isDraggingFrame;

    public event Action<LightingAnimationData>? AnimationActivated;
    public event Action<string?>? OverlayEffectChanged;

    public AnimationEditorPanel()
    {
        InitializeComponent();
        AnimKeyboard.AttachDeckSurface(AnimDeckBorder);

        _saveTimer = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromMilliseconds(600) };
        _saveTimer.Tick += (_, _) => SaveCurrent();

        _playTimer = new DispatcherTimer(DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(33) };
        _playTimer.Tick += (_, _) => TickPlayPreview(advanceFallback: true);

        AnimKeyboard.StrokeStarted += () =>
        {
            _strokeOpen = true;
        };
        AnimKeyboard.KeyPainted += OnCanvasKeyPainted;

        BrushEditor.ColorChanged += (_, rgb) =>
        {
            AnimKeyboard.PaintColorHex = rgb.ToHex();
            if (_currentName is not null && _frames.Count > 0 && _topology != LightingKeyboardTopology.PerKey
                && _selectedZone >= 0 && BtnEraseTool.IsChecked != true)
            {
                ApplyZoneColorToCurrentFrame(_selectedZone, rgb);
            }
        };
        BrushEditor.FillAllRequested += rgb =>
        {
            if (_currentName is null || _frames.Count == 0) return;
            Remember();
            Array.Fill(_frames[_selectedIndex].Cells, rgb);
            ClearSelectedZone();
            OnFrameEdited();
        };
        BrushEditor.ClearAllRequested += () =>
        {
            if (_currentName is null || _frames.Count == 0) return;
            Remember();
            Array.Clear(_frames[_selectedIndex].Cells);
            ClearSelectedZone();
            OnFrameEdited();
        };
        AnimKeyboard.PaintColorHex = BrushEditor.ActiveColor.ToHex();
        SyncCanvasToolMode();

        Loaded += (_, _) =>
        {
            if (!_languageSubscribed)
            {
                LocalizationService.Instance.LanguageChanged += OnLanguageChanged;
                _languageSubscribed = true;
            }
            if (_host is not null)
                PopulateOverlayOptions(_topology);
        };
        Unloaded += (_, _) =>
        {
            FlushAndPause();
            if (_languageSubscribed)
            {
                LocalizationService.Instance.LanguageChanged -= OnLanguageChanged;
                _languageSubscribed = false;
            }
        };
        IsVisibleChanged += (_, _) =>
        {
            bool liveDemand = IsVisible && BtnPlayAnim.IsChecked == true && _host?.IsLiveAnimationEngineActive == true;
            _host?.SetLivePreviewDemand(this, liveDemand);
            if (IsVisible)
            {
                if (BtnPlayAnim.IsChecked == true && !_playTimer.IsEnabled)
                    _playTimer.Start();
            }
            else
            {
                _playTimer.Stop();
            }
        };
    }

    private bool _languageSubscribed;

    private void OnLanguageChanged(object? sender, EventArgs e)
    {
        if (!Dispatcher.CheckAccess())
        {
            _ = Dispatcher.BeginInvoke(() => OnLanguageChanged(sender, e));
            return;
        }
        PopulateOverlayOptions(_topology);
    }

    public void Initialize(ILightingEditorHost host, LightingKeyboardTopology topology)
    {
        _host = host;
        SyncTopologySelectors(topology);
        BrushEditor.AttachHost(host);

        if (_currentName != null && !_host.AnimationExists(_currentName))
        {
            _currentName = null;
            _frames.Clear();
            ClearHistory();
            RebuildStrip();
        }

        RefreshList();

        if (_currentName is null && _host.ListAnimations().FirstOrDefault() is { } first)
            OpenAnimation(first);
        else
            ShowSelectedFrame();
    }

    public void UpdateTopology(LightingKeyboardTopology topology)
    {
        SyncTopologySelectors(topology);
    }

    private void SyncTopologySelectors(LightingKeyboardTopology topology)
    {
        _topology = topology;
        AnimKeyboard.ZoneCount = topology switch
        {
            LightingKeyboardTopology.ThreeZone => 3,
            LightingKeyboardTopology.FourZone => 4,
            _ => 0
        };

        if (topology == LightingKeyboardTopology.PerKey)
        {
            _zoneSelectors = null;
            AnimKeyboard.KeysSource = null;
        }
        else
        {
            int count = topology == LightingKeyboardTopology.ThreeZone ? 3 : 4;
            if (_zoneSelectors?.Length != count)
            {
                _zoneSelectors = Enumerable.Range(0, count)
                    .Select(i => new LightingLedEditor(new(i, $"Zone {i + 1}"), "#000000"))
                    .ToArray();
            }
            AnimKeyboard.KeysSource = _zoneSelectors;
        }
        ClearSelectedZone();
        PopulateOverlayOptions(topology);
    }

    public void SyncOverlayFromHost() => SyncOverlayDropdown();

    private void PopulateOverlayOptions(LightingKeyboardTopology topology)
    {
        if (_host is null || ComboAnimTypingOverlay is null) return;
        var items = new List<LightingEffectDescriptor>
        {
            new("__NONE__", "None", LightingCategoryIds.Basic, LocalizationKey: "None")
        };
        items.AddRange(_host.GetOverlayEffects(topology));

        bool was = _loading;
        _loading = true;
        try
        {
            ComboAnimTypingOverlay.ItemsSource = items;
        }
        finally
        {
            _loading = was;
        }
        SyncOverlayDropdown();
    }

    private void SyncOverlayDropdown()
    {
        if (ComboAnimTypingOverlay?.ItemsSource is not IEnumerable<LightingEffectDescriptor> items)
            return;

        string? ovId = _host?.Settings.OverlayEffectId;
        var match = string.IsNullOrWhiteSpace(ovId)
            ? items.FirstOrDefault()
            : items.FirstOrDefault(o => string.Equals(o.Id, ovId, StringComparison.OrdinalIgnoreCase))
              ?? items.FirstOrDefault();

        bool was = _loading;
        _loading = true;
        try
        {
            ComboAnimTypingOverlay.SelectedItem = match;
        }
        finally
        {
            _loading = was;
        }
    }

    private void ClearSelectedZone()
    {
        _selectedZone = -1;
        AnimKeyboard.SelectedKey = null;
    }

    public void FlushAndPause()
    {
        if (_currentName != null && _frames.Count > 0 && (BoxHoldSeconds.IsKeyboardFocusWithin || BoxFadeSeconds.IsKeyboardFocusWithin))
            CommitTimings();
        if (_saveTimer.IsEnabled) SaveCurrent();
        StopPlaying();
    }

    private void RefreshList()
    {
        if (_host is null) return;
        var names = _host.ListAnimations();

        _loading = true;
        try
        {
            ComboAnimations.ItemsSource = names;
            ComboAnimations.SelectedItem = _currentName != null && names.Contains(_currentName) ? _currentName : null;
        }
        finally
        {
            _loading = false;
        }

        bool hasAnim = _currentName != null && _frames.Count > 0;
        ComboAnimations.IsEnabled = names.Count > 0;
        MenuDuplicateAnim.IsEnabled = _currentName != null;
        MenuRenameAnim.IsEnabled = _currentName != null;
        MenuExportAnim.IsEnabled = _currentName != null;
        MenuDeleteAnim.IsEnabled = _currentName != null;

        PanelEmptyState.Visibility = hasAnim ? Visibility.Collapsed : Visibility.Visible;
        PanelPopulatedEditor.Visibility = hasAnim ? Visibility.Visible : Visibility.Collapsed;
        PanelFrameControls.IsEnabled = hasAnim;
        BtnPlayAnim.IsEnabled = hasAnim;
        UpdateFrameActionButtons();
        UpdateHistoryButtons();
    }

    private void UpdateFrameActionButtons()
    {
        bool hasAnim = _currentName != null && _frames.Count > 0;
        if (BtnDupFrame is not null) BtnDupFrame.IsEnabled = hasAnim;
        if (BtnPasteFrame is not null) BtnPasteFrame.IsEnabled = hasAnim && _copiedFrame is not null && _frames.Count < LightingAnimationData.MaxFrames;
        if (BtnMoveFrameEarlier is not null) BtnMoveFrameEarlier.IsEnabled = hasAnim && _selectedIndex > 0;
        if (BtnMoveFrameLater is not null) BtnMoveFrameLater.IsEnabled = hasAnim && _selectedIndex >= 0 && _selectedIndex < _frames.Count - 1;
        bool canApplyAll = hasAnim && _frames.Count > 1;
        if (MenuApplyTimesAll is not null) MenuApplyTimesAll.IsEnabled = canApplyAll;
        if (BtnApplyTimesAll is not null) BtnApplyTimesAll.IsEnabled = canApplyAll;
    }

    private void OpenAnimation(string name)
    {
        if (_host is null) return;
        if (_saveTimer.IsEnabled) SaveCurrent();
        var anim = _host.LoadAnimation(name);
        if (anim is null)
        {
            ShowNotice(LocalizationService.Format("Lighting_Anim_Load_Failed_0", name), isError: true);
            return;
        }
        bool wasPlaying = BtnPlayAnim.IsChecked == true;
        LoadFrames(anim);
        _currentName = anim.Name;
        _selectedIndex = 0;
        ClearSelectedZone();
        ClearNotice();
        RefreshList();
        RebuildStrip();
        if (wasPlaying) SetPlaying(true);
        else ShowSelectedFrame();
    }

    private void LoadFrames(LightingAnimationData anim)
    {
        _frames.Clear();
        foreach (var f in anim.Cleaned().Frames)
            _frames.Add(new EditFrame { Cells = f.ToCells(), Hold = f.Hold, Fade = f.Fade });
        if (_frames.Count == 0) _frames.Add(new EditFrame());
        _music = anim.GetMusicReaction();
        SyncMusicDropdown();
        ClearHistory();
    }

    private void SyncMusicDropdown()
    {
        bool was = _loading;
        _loading = true;
        ComboMusicSync.SelectedIndex = (int)_music;
        _loading = was;
    }

    private void OnCanvasKeyPainted(int cell, string keyName, bool erase)
    {
        if (_currentName is null || _frames.Count == 0 || cell is < 0 or >= LightingCellGeometry.CellCount)
            return;
        var color = erase ? LightingRgb.Black : BrushEditor.ActiveColor;
        var cells = _frames[_selectedIndex].Cells;

        if (_topology != LightingKeyboardTopology.PerKey)
        {
            int count = _topology == LightingKeyboardTopology.ThreeZone ? 3 : 4;
            int zone = LightingCellGeometry.ZoneOf(cell, count);
            if (zone < 0) return;
            _selectedZone = zone;
            if (_strokeOpen) Remember();
            _strokeOpen = false;
            foreach (var k in LightingCellGeometry.Keys)
                if (LightingCellGeometry.ZoneOf(k.Cell, count) == zone)
                    cells[k.Cell] = color;
            OnFrameEdited();
            return;
        }

        if (cells[cell] == color && BtnPlayAnim.IsChecked != true)
            return;
        if (_strokeOpen) Remember();
        _strokeOpen = false;
        cells[cell] = color;
        OnFrameEdited();
    }

    private void ApplyZoneColorToCurrentFrame(int zone, LightingRgb rgb)
    {
        int count = _topology == LightingKeyboardTopology.ThreeZone ? 3 : 4;
        if (zone < 0 || zone >= count) return;
        var cells = _frames[_selectedIndex].Cells;
        bool anyChanged = false;
        foreach (var k in LightingCellGeometry.Keys)
        {
            if (LightingCellGeometry.ZoneOf(k.Cell, count) == zone && cells[k.Cell] != rgb)
            {
                anyChanged = true;
                break;
            }
        }
        if (!anyChanged) return;

        Remember($"zone:{_selectedIndex}:{zone}");
        foreach (var k in LightingCellGeometry.Keys)
            if (LightingCellGeometry.ZoneOf(k.Cell, count) == zone)
                cells[k.Cell] = rgb;
        OnFrameEdited();
    }

    private void OnFrameEdited()
    {
        StopPlaying();
        UpdateThumb(_selectedIndex);
        ShowSelectedFrame();
        var compiled = ToData();
        _host?.ActivateAnimation(compiled, pinnedFrame: _selectedIndex);
        AnimationActivated?.Invoke(compiled);
        _saveTimer.Stop();
        _saveTimer.Start();
    }

    private void ShowSelectedFrame()
    {
        bool any = _currentName != null && _frames.Count > 0;
        if (any)
            AnimKeyboard.UpdateLiveFrame(_frames[_selectedIndex].Cells);
        else
        {
            Array.Clear(_liveBuffer);
            AnimKeyboard.UpdateLiveFrame(_liveBuffer);
        }

        string holdText = any ? _frames[_selectedIndex].Hold.ToString("0.00", CultureInfo.InvariantCulture) : "0.50";
        string fadeText = any ? _frames[_selectedIndex].Fade.ToString("0.00", CultureInfo.InvariantCulture) : "0.00";
        _shownHoldText = holdText;
        _shownFadeText = fadeText;
        _loading = true;
        try
        {
            BoxHoldSeconds.Text = holdText;
            BoxFadeSeconds.Text = fadeText;
        }
        finally
        {
            _loading = false;
        }

        if (any)
        {
            double totalLoop = _frames.Sum(f => Math.Max(1.0 / 60.0, f.Hold + f.Fade));
            string summary = LocalizationService.Format("Lighting_Anim_Frames_Summary_0_1", _frames.Count, totalLoop);
            TextSummary.Text = _music == LightingMusicReaction.Beat
                ? $"{summary} · {LocalizationService.Get("Lighting_Anim_One_Per_Beat")}"
                : summary;
        }
        else
        {
            TextSummary.Text = string.Empty;
        }
    }

    private void RebuildStrip()
    {
        CancelFrameDrag();
        PanelStrip.Children.Clear();
        _thumbs.Clear();
        for (int i = 0; i < _frames.Count; i++)
        {
            int idx = i;
            var thumb = new AnimationFrameThumb(_frames[i].Cells);

            var indexLabel = new TextBlock
            {
                FontSize = 11,
                VerticalAlignment = VerticalAlignment.Center
            };
            var durationLabel = new TextBlock
            {
                FontSize = 11,
                HorizontalAlignment = HorizontalAlignment.Right,
                VerticalAlignment = VerticalAlignment.Center
            };
            durationLabel.SetResourceReference(TextBlock.ForegroundProperty, "TextSecondaryBrush");

            var footer = new Grid { Margin = new Thickness(0, 4, 0, 0) };
            footer.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            footer.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            Grid.SetColumn(indexLabel, 0);
            Grid.SetColumn(durationLabel, 1);
            footer.Children.Add(indexLabel);
            footer.Children.Add(durationLabel);

            var stack = new StackPanel();
            stack.Children.Add(thumb);
            stack.Children.Add(footer);

            var card = new Border
            {
                BorderThickness = new Thickness(2),
                CornerRadius = new CornerRadius(6),
                Padding = new Thickness(6, 5, 6, 5),
                Margin = new Thickness(0, 0, 6, 0),
                Cursor = Cursors.Hand,
                Child = stack
            };
            card.SetResourceReference(Border.BackgroundProperty, "ElevatedCardBgBrush");
            AutomationProperties.SetName(card, LocalizationService.Format("Lighting_Anim_Frame_0_of_1", idx + 1, _frames.Count));

            card.MouseLeftButtonDown += (_, e) => OnFrameCardMouseDown(card, idx, e);
            card.MouseMove += (_, e) => OnFrameCardMouseMove(card, e);
            card.MouseLeftButtonUp += (_, e) => OnFrameCardMouseUp(card, e);
            card.LostMouseCapture += (_, _) => CancelFrameDrag();
            PanelStrip.Children.Add(card);
            _thumbs.Add((card, thumb, indexLabel, durationLabel));
            UpdateThumb(i);
        }
        ApplyStripSelectionVisuals(BtnPlayAnim.IsChecked == true ? _playingHighlightIndex : _selectedIndex);
        UpdateFrameActionButtons();
    }

    private void UpdateThumb(int index)
    {
        if (index < 0 || index >= _thumbs.Count || index >= _frames.Count) return;
        var (_, thumb, indexLabel, durationLabel) = _thumbs[index];
        var f = _frames[index];
        thumb.Cells = f.Cells;
        thumb.InvalidateVisual();
        indexLabel.Text = $"{index + 1}";
        durationLabel.Text = f.Fade > 0
            ? $"{f.Hold:0.##}s + {f.Fade:0.##}s"
            : $"{f.Hold:0.##}s";
    }

    private void ApplyStripSelectionVisuals(int activeIndex)
    {
        for (int i = 0; i < _thumbs.Count; i++)
        {
            bool selected = i == activeIndex;
            _thumbs[i].Card.SetResourceReference(Border.BorderBrushProperty, selected ? "AccentBrush" : "BorderSubtleBrush");
            _thumbs[i].IndexLabel.FontWeight = selected ? FontWeights.SemiBold : FontWeights.Normal;
            _thumbs[i].IndexLabel.SetResourceReference(TextBlock.ForegroundProperty, selected ? "TextPrimaryBrush" : "TextSecondaryBrush");
        }
    }

    private void SelectFrame(int index)
    {
        _selectedIndex = Math.Clamp(index, 0, Math.Max(0, _frames.Count - 1));
        ClearSelectedZone();
        StopPlaying();
        ApplyStripSelectionVisuals(_selectedIndex);
        ShowSelectedFrame();
        UpdateFrameActionButtons();
        if (_currentName != null)
            _host?.ActivateAnimation(ToData(), pinnedFrame: _selectedIndex);
    }

    private LightingAnimationData ToData() => new()
    {
        Name = _currentName ?? string.Empty,
        Music = LightingAnimationData.MusicReactionToText(_music),
        Frames = _frames.Select(f => LightingAnimationFrameData.FromCells(f.Cells, f.Hold, f.Fade)).ToList()
    };

    private bool SaveCurrent()
    {
        _saveTimer.Stop();
        if (_host is null || string.IsNullOrWhiteSpace(_currentName)) return false;
        try
        {
            _host.SaveAnimation(ToData());
            return true;
        }
        catch (Exception ex)
        {
            ShowNotice(ex.Message, isError: true);
            return false;
        }
    }

    private void StartNewAnimation(string name)
    {
        _currentName = name;
        _selectedIndex = 0;
        ClearSelectedZone();
        if (!SaveCurrent()) return;
        ClearNotice();
        RefreshList();
        RebuildStrip();
        ShowSelectedFrame();
    }

    // ---- Events ----

    private void ComboAnimations_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_loading || ComboAnimations.SelectedItem is not string name || name == _currentName) return;
        OpenAnimation(name);
    }

    private void BtnNewAnim_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null) return;
        StopPlaying();
        if (_saveTimer.IsEnabled) SaveCurrent();
        LoadFrames(new LightingAnimationData());
        StartNewAnimation(_host.UniqueAnimationName(LocalizationService.Get("Lighting_Anim_Default_Stem")));
    }

    private void SliderAnimBrightness_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (sender is SettingSliderRow row)
            row.PreviewValueText($"{Math.Round(e.NewValue):0}%");
        if (_host != null)
            _host.Settings.Brightness = (int)Math.Round(e.NewValue);
    }

    private void BtnAnimMenu_Click(object sender, RoutedEventArgs e)
    {
        if (AnimContextMenu is null) return;
        AnimContextMenu.PlacementTarget = BtnAnimMenu;
        AnimContextMenu.Placement = PlacementMode.Bottom;
        AnimContextMenu.IsOpen = true;
    }

    public bool OpenGeneratedAnimation(LightingAnimationData animation, string nameStem)
    {
        if (_host is null || animation.Frames.Count == 0) return false;
        if (_currentName != null && _frames.Count > 0
            && (BoxHoldSeconds.IsKeyboardFocusWithin || BoxFadeSeconds.IsKeyboardFocusWithin))
            CommitTimings();
        if (_saveTimer.IsEnabled && !SaveCurrent()) return false;

        // Save the new document before replacing the currently edited one.
        var created = animation with { Name = _host.UniqueAnimationName(nameStem) };
        try
        {
            _host.SaveAnimation(created);
        }
        catch (Exception ex)
        {
            ShowNotice(ex.Message, isError: true);
            return false;
        }

        StopPlaying();
        LoadFrames(created);
        _currentName = created.Name;
        _selectedIndex = 0;
        ClearSelectedZone();
        ClearNotice();
        RefreshList();
        RebuildStrip();
        ShowSelectedFrame();
        // Start playing the generated animation immediately so edits to frame timing update live playback.
        BtnPlayAnim.IsChecked = true;
        return true;
    }

    private void BtnCopyAnim_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || _currentName is null) return;
        if (_saveTimer.IsEnabled) SaveCurrent();
        ClearHistory();
        StartNewAnimation(_host.UniqueAnimationName($"{_currentName} Copy"));
    }

    private void MenuRenameAnim_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || _currentName is null) return;
        string? next = PromptForAnimationName(_currentName);
        if (string.IsNullOrWhiteSpace(next) || next == _currentName) return;

        string old = _currentName;
        _currentName = next;
        if (!SaveCurrent())
        {
            _currentName = old;
            return;
        }
        if (!string.Equals(next, old, StringComparison.OrdinalIgnoreCase))
            _host.DeleteAnimation(old);
        RefreshList();
        ClearNotice();
    }

    private string? PromptForAnimationName(string currentName)
    {
        if (_host is null) return null;
        string? result = null;
        Window? owner = Window.GetWindow(this);

        var dialog = new Window
        {
            Title = LocalizationService.Get("Lighting_Anim_Rename"),
            MinWidth = 380,
            MaxWidth = 480,
            SizeToContent = SizeToContent.WidthAndHeight,
            ResizeMode = ResizeMode.NoResize,
            ShowInTaskbar = false,
            WindowStyle = WindowStyle.None,
            AllowsTransparency = false,
            UseLayoutRounding = true,
            SnapsToDevicePixels = true,
            Owner = owner,
            WindowStartupLocation = owner is not null ? WindowStartupLocation.CenterOwner : WindowStartupLocation.CenterScreen
        };

        if (dialog.TryFindResource("AppWindowRenderingStyle") is Style windowStyle)
            dialog.Style = windowStyle;
        else
        {
            dialog.SetResourceReference(Control.BackgroundProperty, "WindowHostBgBrush");
            dialog.SetResourceReference(Control.BorderBrushProperty, "WindowBgBrush");
            dialog.BorderThickness = new Thickness(0);
            WindowSystemShadow.SetEnable(dialog, true);
        }

        var shell = new Border();
        shell.SetResourceReference(Border.StyleProperty, "AppWindowShellStyle");
        shell.SetResourceReference(System.Windows.Documents.TextElement.ForegroundProperty, "TextPrimaryBrush");
        shell.SetResourceReference(System.Windows.Documents.TextElement.FontFamilyProperty, "AppFontFamily");

        var rootGrid = new Grid();
        rootGrid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        rootGrid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        rootGrid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });

        var titleBar = new WindowTitleBar { Subtitle = LocalizationService.Get("Lighting_Anim_Rename") };
        titleBar.CloseClick += (_, _) => dialog.Close();
        Grid.SetRow(titleBar, 0);
        rootGrid.Children.Add(titleBar);

        var contentStack = new StackPanel
        {
            Margin = dialog.TryFindResource("WindowContentMargin") is Thickness cm ? cm : new Thickness(14, 8, 14, 12)
        };
        var input = new TextBox
        {
            Height = 32,
            Text = currentName,
            Tag = LocalizationService.Get("Lighting_Anim_Name_Placeholder")
        };
        AutomationProperties.SetAutomationId(input, "Lighting.AnimRenameBox");
        contentStack.Children.Add(input);

        var errorText = new TextBlock
        {
            Visibility = Visibility.Collapsed,
            TextWrapping = TextWrapping.Wrap,
            Margin = new Thickness(0, 6, 0, 0)
        };
        errorText.SetResourceReference(TextBlock.FontSizeProperty, "FontSizeCaption");
        errorText.SetResourceReference(TextBlock.ForegroundProperty, "WarningTextBrush");
        contentStack.Children.Add(errorText);

        Grid.SetRow(contentStack, 1);
        rootGrid.Children.Add(contentStack);

        var footer = new Border();
        footer.SetResourceReference(Border.StyleProperty, "WindowFooterSurfaceStyle");
        var buttonsPanel = new UniformGrid { Columns = 2, Rows = 1 };
        buttonsPanel.SetResourceReference(UniformGrid.StyleProperty, "WindowFooterPanelStyle");

        var cancelButton = new Button { Content = LocalizationService.Get("Cancel") };
        cancelButton.SetResourceReference(Button.StyleProperty, "WindowFooterButtonStyle");
        cancelButton.Click += (_, _) => dialog.Close();

        var confirmButton = new Button
        {
            Content = LocalizationService.Get("Lighting_Anim_Rename"),
            IsDefault = true
        };
        confirmButton.SetResourceReference(Button.StyleProperty, "PrimaryButtonStyle");
        confirmButton.Click += (_, _) =>
        {
            string candidate = input.Text?.Trim() ?? string.Empty;
            if (string.IsNullOrEmpty(candidate))
            {
                errorText.Text = LocalizationService.Get("Lighting_Anim_Name_Placeholder");
                errorText.Visibility = Visibility.Visible;
                input.Focus();
                return;
            }
            if (candidate == currentName)
            {
                dialog.Close();
                return;
            }
            if (!string.Equals(candidate, currentName, StringComparison.OrdinalIgnoreCase) && _host.AnimationExists(candidate))
            {
                errorText.Text = LocalizationService.Format("Lighting_Anim_Exists_0", candidate);
                errorText.Visibility = Visibility.Visible;
                input.Focus();
                input.SelectAll();
                return;
            }
            result = candidate;
            dialog.Close();
        };

        buttonsPanel.Children.Add(cancelButton);
        buttonsPanel.Children.Add(confirmButton);
        footer.Child = buttonsPanel;
        Grid.SetRow(footer, 2);
        rootGrid.Children.Add(footer);

        shell.Child = rootGrid;
        dialog.Content = shell;

        dialog.PreviewKeyDown += (_, args) =>
        {
            if (args.Key == Key.Escape)
            {
                dialog.Close();
                args.Handled = true;
            }
        };
        dialog.Loaded += (_, _) =>
        {
            input.Focus();
            input.SelectAll();
        };

        WindowTransition.PrepareModal(dialog);
        using var _ = AutoHideScope.Enter();
        dialog.ShowDialog();
        return result;
    }

    private void BtnDeleteAnim_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || _currentName is null) return;

        _saveTimer.Stop();
        StopPlaying();
        _host.DeleteAnimation(_currentName);
        _currentName = null;
        _frames.Clear();
        ClearHistory();
        RefreshList();
        if (_host.ListAnimations().FirstOrDefault() is { } next) OpenAnimation(next);
        else { RebuildStrip(); ShowSelectedFrame(); }
    }

    private void BtnImportAnim_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null) return;
        var dlg = new OpenFileDialog
        {
            Title = LocalizationService.Get("Lighting_Anim_Import_Title"),
            Filter = "JSON (*.json)|*.json",
            Multiselect = true
        };
        using var _ = AutoHideScope.Enter();
        if (dlg.ShowDialog() != true) return;
        string? last = null;
        foreach (string path in dlg.FileNames)
        {
            try { last = _host.ImportAnimation(path).Name; }
            catch (Exception ex) { ShowNotice($"{Path.GetFileName(path)}: {ex.Message}", isError: true); }
        }
        if (last != null)
        {
            StopPlaying();
            OpenAnimation(last);
        }
    }

    private void BtnExportAnim_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || _currentName is null) return;
        if (_saveTimer.IsEnabled) SaveCurrent();
        var invalid = Path.GetInvalidFileNameChars();
        string safe = new(_currentName.Select(c => invalid.Contains(c) ? '_' : c).ToArray());
        var dlg = new SaveFileDialog
        {
            Title = LocalizationService.Get("Lighting_Anim_Export_Title"),
            FileName = safe,
            DefaultExt = ".json",
            Filter = "JSON (*.json)|*.json"
        };
        using var _ = AutoHideScope.Enter();
        if (dlg.ShowDialog() != true) return;
        try
        {
            _host.ExportAnimation(ToData(), dlg.FileName);
            ShowNotice(LocalizationService.Get("Lighting_Anim_Exported"), isError: false);
        }
        catch (Exception ex) { ShowNotice(ex.Message, isError: true); }
    }

    private void BtnPaintTool_Checked(object sender, RoutedEventArgs e)
    {
        if (_updatingTools || BtnEraseTool is null || BtnBrushTool is null) return;
        _updatingTools = true;
        BtnEraseTool.IsChecked = false;
        _updatingTools = false;
        SyncCanvasToolMode();
    }

    private void BtnPaintTool_Unchecked(object sender, RoutedEventArgs e)
    {
        if (_updatingTools || BtnEraseTool is null || BtnBrushTool is null) return;
        if (BtnEraseTool.IsChecked != true)
        {
            _updatingTools = true;
            BtnBrushTool.IsChecked = true;
            _updatingTools = false;
        }
        SyncCanvasToolMode();
    }

    private void BtnEraseTool_Checked(object sender, RoutedEventArgs e)
    {
        if (_updatingTools || BtnEraseTool is null || BtnBrushTool is null) return;
        _updatingTools = true;
        BtnBrushTool.IsChecked = false;
        _updatingTools = false;
        SyncCanvasToolMode();
    }

    private void BtnEraseTool_Unchecked(object sender, RoutedEventArgs e)
    {
        if (_updatingTools || BtnEraseTool is null || BtnBrushTool is null) return;
        if (BtnBrushTool.IsChecked != true)
        {
            _updatingTools = true;
            BtnBrushTool.IsChecked = true;
            _updatingTools = false;
        }
        SyncCanvasToolMode();
    }

    private void SyncCanvasToolMode()
    {
        if (AnimKeyboard is null || BtnBrushTool is null || BtnEraseTool is null) return;
        AnimKeyboard.IsPaintMode = BtnBrushTool.IsChecked == true;
        AnimKeyboard.IsEraseMode = BtnEraseTool.IsChecked == true;
    }

    private void BtnPlayAnim_Changed(object sender, RoutedEventArgs e)
    {
        if (_loading) return;
        SetPlaying(BtnPlayAnim.IsChecked == true);
    }

    internal void PausePlayback() => StopPlaying();

    internal void TickPlayPreview() => TickPlayPreview(advanceFallback: false);

    private void TickPlayPreview(bool advanceFallback)
    {
        if (_host is null) return;
        int activeFrame;
        if (_host.IsLiveAnimationEngineActive || !advanceFallback || _previewCompiled is null)
        {
            _host.CopyLatestFrame(_liveBuffer);
            activeFrame = _host.ActiveAnimationFrameIndex;
        }
        else
        {
            double nowSeconds = _playWatch.Elapsed.TotalSeconds;
            double delta = Math.Max(0, nowSeconds - _lastPreviewSeconds);
            _lastPreviewSeconds = nowSeconds;
            double rate = Math.Clamp(_host.Settings.Speed, 0.1, 4.0);
            _previewPhase += delta * rate;
            _previewCompiled.Render(_previewFrame, _previewPhase);
            var cells = _previewFrame.Cells;
            for (int i = 0; i < LightingCellGeometry.CellCount; i++)
                _liveBuffer[i] = LightingRgb.FromEngineRgb(cells[i]);
            activeFrame = _previewCompiled.IndexAt(_previewPhase);
        }

        AnimKeyboard.UpdateLiveFrame(_liveBuffer);
        if (BtnPlayAnim.IsChecked != true) return;

        if (activeFrame >= 0 && activeFrame < _thumbs.Count && activeFrame != _playingHighlightIndex)
        {
            _playingHighlightIndex = activeFrame;
            ApplyStripSelectionVisuals(activeFrame);
        }
    }

    private void SetPlaying(bool on)
    {
        if (_host is null || _currentName is null) return;
        if (on)
        {
            if (_frames.Count > 0 && (BoxHoldSeconds.IsKeyboardFocusWithin || BoxFadeSeconds.IsKeyboardFocusWithin))
                CommitTimings();
            var data = ToData();
            _previewCompiled = LocalLightingEditorHost.CompileAnimation(data);
            _previewPhase = 0;
            _lastPreviewSeconds = 0;
            _playWatch.Restart();
            _host.ActivateAnimation(data, pinnedFrame: -1, fromStart: true);
            AnimationActivated?.Invoke(data);
            _playingHighlightIndex = _thumbs.Count > 0 ? 0 : -1;
            ApplyStripSelectionVisuals(_playingHighlightIndex);
            _host.SetLivePreviewDemand(this, IsVisible && _host.IsLiveAnimationEngineActive);
            _playTimer.Start();
            TickPlayPreview(advanceFallback: true);
        }
        else
        {
            _host?.SetLivePreviewDemand(this, false);
            _playTimer.Stop();
            _playWatch.Stop();
            _previewCompiled = null;
            _playingHighlightIndex = -1;
            SelectFrame(_selectedIndex);
        }
    }

    private void StopPlaying()
    {
        _host?.SetLivePreviewDemand(this, false);
        if (BtnPlayAnim.IsChecked != true) return;
        _loading = true;
        BtnPlayAnim.IsChecked = false;
        _loading = false;
        _playTimer.Stop();
        _playWatch.Stop();
        _previewCompiled = null;
        _playingHighlightIndex = -1;
        ApplyStripSelectionVisuals(_selectedIndex);
        ShowSelectedFrame();
    }

    private void BtnFrameMenu_Click(object sender, RoutedEventArgs e)
    {
        if (FrameContextMenu is null) return;
        MenuShiftCopy.IsEnabled = _frames.Count > 0 && _frames.Count < LightingAnimationData.MaxFrames;
        FrameContextMenu.PlacementTarget = BtnFrameMenu;
        FrameContextMenu.Placement = PlacementMode.Bottom;
        FrameContextMenu.IsOpen = true;
    }

    private void TimingBox_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter)
        {
            CommitTimings();
            Keyboard.ClearFocus();
            e.Handled = true;
        }
    }

    private void BoxHoldSeconds_LostFocus(object sender, RoutedEventArgs e) => CommitTimings();
    private void BoxFadeSeconds_LostFocus(object sender, RoutedEventArgs e) => CommitTimings();

    private void CommitTimings()
    {
        if (_loading || _currentName is null || _frames.Count == 0) return;
        bool changed = false;
        bool holdEdited = !string.Equals(BoxHoldSeconds.Text, _shownHoldText, StringComparison.Ordinal);
        bool fadeEdited = !string.Equals(BoxFadeSeconds.Text, _shownFadeText, StringComparison.Ordinal);
        if (holdEdited && (double.TryParse(BoxHoldSeconds.Text, NumberStyles.Float, CultureInfo.CurrentCulture, out double h)
            || double.TryParse(BoxHoldSeconds.Text, NumberStyles.Float, CultureInfo.InvariantCulture, out h)))
        {
            double clamped = Math.Clamp(h, 0.0, LightingAnimationFrameData.MaxHold);
            if (Math.Abs(clamped - _frames[_selectedIndex].Hold) > 0.001)
            {
                Remember($"hold:{_selectedIndex}");
                _frames[_selectedIndex].Hold = clamped;
                changed = true;
            }
        }
        if (fadeEdited && (double.TryParse(BoxFadeSeconds.Text, NumberStyles.Float, CultureInfo.CurrentCulture, out double f)
            || double.TryParse(BoxFadeSeconds.Text, NumberStyles.Float, CultureInfo.InvariantCulture, out f)))
        {
            double clamped = Math.Clamp(f, 0.0, LightingAnimationFrameData.MaxFade);
            if (Math.Abs(clamped - _frames[_selectedIndex].Fade) > 0.001)
            {
                Remember($"fade:{_selectedIndex}");
                _frames[_selectedIndex].Fade = clamped;
                changed = true;
            }
        }
        if (changed) ApplyTimingChange(refreshAllThumbs: false);
        else ShowSelectedFrame();
    }

    private void BtnApplyTimesAll_Click(object sender, RoutedEventArgs e)
    {
        if (_frames.Count == 0) return;
        if (BoxHoldSeconds.IsKeyboardFocusWithin || BoxFadeSeconds.IsKeyboardFocusWithin)
            CommitTimings();
        Remember();
        double hold = _frames[_selectedIndex].Hold;
        double fade = _frames[_selectedIndex].Fade;
        foreach (var frame in _frames)
        {
            frame.Hold = hold;
            frame.Fade = fade;
        }
        ApplyTimingChange(refreshAllThumbs: true);
    }

    private void ApplyTimingChange(bool refreshAllThumbs)
    {
        if (refreshAllThumbs)
        {
            for (int i = 0; i < _thumbs.Count; i++) UpdateThumb(i);
        }
        else
        {
            UpdateThumb(_selectedIndex);
        }

        ShowSelectedFrame();
        var compiled = ToData();
        if (BtnPlayAnim.IsChecked == true && _host is not null)
        {
            _previewCompiled = LocalLightingEditorHost.CompileAnimation(compiled);
            _host.ActivateAnimation(compiled, pinnedFrame: -1, fromStart: false);
        }
        else
        {
            _host?.ActivateAnimation(compiled, pinnedFrame: _selectedIndex);
        }
        AnimationActivated?.Invoke(compiled);
        _saveTimer.Stop();
        _saveTimer.Start();
    }

    private void BtnNewFrame_Click(object sender, RoutedEventArgs e)
    {
        if (_frames.Count == 0) return;
        InsertFrame(new EditFrame { Hold = _frames[_selectedIndex].Hold, Fade = _frames[_selectedIndex].Fade });
    }

    private void BtnDupFrame_Click(object sender, RoutedEventArgs e)
    {
        if (_frames.Count == 0) return;
        _copiedFrame = _frames[_selectedIndex].Copy();
        UpdateFrameActionButtons();
        ShowNotice(LocalizationService.Get("Lighting_Anim_Frame_Copied"), isError: false);
    }

    private void BtnPasteFrame_Click(object sender, RoutedEventArgs e)
    {
        if (_frames.Count == 0 || _copiedFrame is null) return;
        InsertFrame(_copiedFrame.Copy());
    }

    private void InsertFrame(EditFrame frame)
    {
        if (_frames.Count >= LightingAnimationData.MaxFrames) return;
        Remember();
        _frames.Insert(_selectedIndex + 1, frame);
        _selectedIndex++;
        RebuildStrip();
        OnFrameEdited();
        if (_selectedIndex < _thumbs.Count) _thumbs[_selectedIndex].Card.BringIntoView();
    }

    private void BtnDelFrame_Click(object sender, RoutedEventArgs e)
    {
        if (_frames.Count == 0) return;
        Remember();
        if (_frames.Count <= 1)
        {
            Array.Clear(_frames[0].Cells);
            OnFrameEdited();
            return;
        }
        _frames.RemoveAt(_selectedIndex);
        _selectedIndex = Math.Min(_selectedIndex, _frames.Count - 1);
        RebuildStrip();
        OnFrameEdited();
    }

    private void BtnMoveEarlier_Click(object sender, RoutedEventArgs e) => MoveSelectedFrame(-1);
    private void BtnMoveLater_Click(object sender, RoutedEventArgs e) => MoveSelectedFrame(1);

    private void MoveSelectedFrame(int delta) => MoveFrame(_selectedIndex, _selectedIndex + delta);

    internal void MoveFrame(int fromIndex, int toIndex)
    {
        if (fromIndex < 0 || fromIndex >= _frames.Count || toIndex < 0 || toIndex >= _frames.Count || fromIndex == toIndex)
            return;

        Remember();
        var moved = _frames[fromIndex];
        _frames.RemoveAt(fromIndex);
        _frames.Insert(toIndex, moved);
        _selectedIndex = toIndex;
        RebuildStrip();
        OnFrameEdited();
        if (_selectedIndex < _thumbs.Count) _thumbs[_selectedIndex].Card.BringIntoView();
    }

    private void OnFrameCardMouseDown(Border card, int index, MouseButtonEventArgs e)
    {
        SelectFrame(index);
        if (_frames.Count <= 1 || index < 0 || index >= _frames.Count)
            return;

        _dragCard = card;
        _dragSourceIndex = index;
        _dragTargetIndex = index;
        _dragStartPoint = e.GetPosition(PanelStrip);
        _isDraggingFrame = false;
        card.CaptureMouse();
        e.Handled = true;
    }

    private void OnFrameCardMouseMove(Border card, MouseEventArgs e)
    {
        if (!ReferenceEquals(_dragCard, card) || _dragSourceIndex < 0)
            return;

        if (e.LeftButton != MouseButtonState.Pressed)
        {
            CancelFrameDrag();
            return;
        }

        Point stripPos = e.GetPosition(PanelStrip);
        if (!_isDraggingFrame)
        {
            double dx = Math.Abs(stripPos.X - _dragStartPoint.X);
            if (dx < Math.Max(4.0, SystemParameters.MinimumHorizontalDragDistance))
                return;

            _isDraggingFrame = true;
            card.Opacity = 0.55;
            card.Cursor = Cursors.SizeWE;
        }

        // Auto-scroll horizontally when dragging near the left/right edges of the frame strip viewport.
        if (StripScroll.ScrollableWidth > 0)
        {
            Point viewPos = e.GetPosition(StripScroll);
            const double EdgeZone = 28.0;
            const double ScrollStep = 18.0;
            if (viewPos.X < EdgeZone && StripScroll.HorizontalOffset > 0)
                StripScroll.ScrollToHorizontalOffset(Math.Max(0.0, StripScroll.HorizontalOffset - ScrollStep));
            else if (viewPos.X > StripScroll.ViewportWidth - EdgeZone && StripScroll.HorizontalOffset < StripScroll.ScrollableWidth)
                StripScroll.ScrollToHorizontalOffset(Math.Min(StripScroll.ScrollableWidth, StripScroll.HorizontalOffset + ScrollStep));
        }

        int dropSlot = ComputeDropSlot(stripPos.X);
        _dragTargetIndex = dropSlot > _dragSourceIndex ? dropSlot - 1 : dropSlot;
        UpdateDropIndicator(dropSlot, _dragTargetIndex != _dragSourceIndex);
    }

    private void OnFrameCardMouseUp(Border card, MouseButtonEventArgs e)
    {
        if (!ReferenceEquals(_dragCard, card))
            return;

        int from = _dragSourceIndex;
        int to = _dragTargetIndex;
        bool commit = _isDraggingFrame && from >= 0 && to >= 0 && from != to;

        CancelFrameDrag();
        if (commit)
        {
            MoveFrame(from, to);
            e.Handled = true;
        }
    }

    private void CancelFrameDrag()
    {
        var card = _dragCard;
        _dragCard = null;
        _dragSourceIndex = -1;
        _dragTargetIndex = -1;
        _isDraggingFrame = false;

        if (card is not null)
        {
            card.Opacity = 1.0;
            card.Cursor = Cursors.Hand;
            if (card.IsMouseCaptured)
                card.ReleaseMouseCapture();
        }

        if (FrameDropIndicator is not null)
            FrameDropIndicator.Visibility = Visibility.Collapsed;
    }

    private int ComputeDropSlot(double pointerX)
    {
        for (int i = 0; i < _thumbs.Count; i++)
        {
            var card = _thumbs[i].Card;
            double left = card.TranslatePoint(new Point(0, 0), PanelStrip).X;
            double mid = left + (card.ActualWidth * 0.5);
            if (pointerX < mid)
                return i;
        }
        return _thumbs.Count;
    }

    private void UpdateDropIndicator(int dropSlot, bool visible)
    {
        if (FrameDropIndicator is null) return;
        if (!visible || _thumbs.Count == 0)
        {
            FrameDropIndicator.Visibility = Visibility.Collapsed;
            return;
        }

        double x;
        if (dropSlot <= 0)
        {
            x = 0.0;
        }
        else if (dropSlot >= _thumbs.Count)
        {
            var last = _thumbs[^1].Card;
            x = last.TranslatePoint(new Point(last.ActualWidth, 0), PanelStrip).X + 1.5;
        }
        else
        {
            var next = _thumbs[dropSlot].Card;
            x = next.TranslatePoint(new Point(0, 0), PanelStrip).X - 4.5;
        }

        FrameDropIndicator.Height = Math.Max(0.0, PanelStrip.ActualHeight);
        Canvas.SetLeft(FrameDropIndicator, Math.Max(0.0, x));
        Canvas.SetTop(FrameDropIndicator, 0.0);
        FrameDropIndicator.Visibility = Visibility.Visible;
    }

    private void BtnShiftLeft_Click(object sender, RoutedEventArgs e) => ShiftCopy(-1, 0);
    private void BtnShiftRight_Click(object sender, RoutedEventArgs e) => ShiftCopy(1, 0);
    private void BtnShiftUp_Click(object sender, RoutedEventArgs e) => ShiftCopy(0, -1);
    private void BtnShiftDown_Click(object sender, RoutedEventArgs e) => ShiftCopy(0, 1);

    private void ShiftCopy(int dx, int dy)
    {
        if (_frames.Count == 0) return;
        var next = _frames[_selectedIndex].Copy();
        next.Cells = LightingCellGeometry.ShiftCells(_frames[_selectedIndex].Cells, dx, dy);
        InsertFrame(next);
    }

    private void BtnCaptureCurrent_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || _frames.Count == 0) return;
        Remember();
        _host.CopyLatestFrame(_frames[_selectedIndex].Cells);
        OnFrameEdited();
    }

    private void ComboMusicSync_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_loading || _currentName is null) return;
        if (ComboMusicSync.SelectedItem is ComboBoxItem { Tag: string tag } && Enum.TryParse<LightingMusicReaction>(tag, out var parsed))
        {
            _music = parsed;
            ShowSelectedFrame();
            var compiled = ToData();
            _host?.ActivateAnimation(compiled, pinnedFrame: BtnPlayAnim.IsChecked == true ? -1 : _selectedIndex);
            AnimationActivated?.Invoke(compiled);
            _saveTimer.Stop();
            _saveTimer.Start();
        }
    }

    private void ComboAnimTypingOverlay_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_loading) return;
        string? overlayId = ComboAnimTypingOverlay.SelectedItem is LightingEffectDescriptor { Id: not "__NONE__" } desc
            ? desc.Id
            : null;
        _host?.SetOverlayEffect(overlayId);
        OverlayEffectChanged?.Invoke(overlayId);
    }

    // ---- Undo / Redo ----

    private void Remember(string? mergeKey = null)
    {
        var now = DateTime.UtcNow;
        bool same = mergeKey != null && mergeKey == _lastMergeKey && now - _lastMergeUtc < TimeSpan.FromSeconds(1.5);
        _lastMergeKey = mergeKey;
        _lastMergeUtc = now;
        if (same) return;

        _undo.Add((_frames.Select(f => f.Copy()).ToList(), _selectedIndex));
        _redo.Clear();
        while (_undo.Count > 1 && (_undo.Count > MaxUndoSteps || _undo.Sum(s => s.Frames.Count) > MaxUndoFrames))
            _undo.RemoveAt(0);
        UpdateHistoryButtons();
    }

    private void BtnUndo_Click(object sender, RoutedEventArgs e) => StepHistory(_undo, _redo);
    private void BtnRedo_Click(object sender, RoutedEventArgs e) => StepHistory(_redo, _undo);

    private void StepHistory(List<(List<EditFrame> Frames, int Selected)> from, List<(List<EditFrame> Frames, int Selected)> to)
    {
        if (_currentName is null || from.Count == 0) return;
        to.Add((_frames.Select(f => f.Copy()).ToList(), _selectedIndex));
        var snap = from[^1];
        from.RemoveAt(from.Count - 1);
        _frames.Clear();
        _frames.AddRange(snap.Frames);
        _selectedIndex = Math.Clamp(snap.Selected, 0, Math.Max(0, _frames.Count - 1));
        _lastMergeKey = null;
        UpdateHistoryButtons();
        RebuildStrip();
        OnFrameEdited();
    }

    private void ClearHistory()
    {
        _undo.Clear();
        _redo.Clear();
        _lastMergeKey = null;
        UpdateHistoryButtons();
    }

    private void UpdateHistoryButtons()
    {
        bool active = _currentName != null && _frames.Count > 0;
        BtnUndo.IsEnabled = active && _undo.Count > 0;
        BtnRedo.IsEnabled = active && _redo.Count > 0;
    }

    private void RootAnimationEditor_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (!IsVisible || _currentName is null || e.OriginalSource is TextBox || !Keyboard.Modifiers.HasFlag(ModifierKeys.Control))
            return;
        bool shift = Keyboard.Modifiers.HasFlag(ModifierKeys.Shift);
        if (e.Key == Key.Z && !shift) { StepHistory(_undo, _redo); e.Handled = true; }
        else if (e.Key == Key.Y || (e.Key == Key.Z && shift)) { StepHistory(_redo, _undo); e.Handled = true; }
        else if (e.Key == Key.C && !shift) { BtnDupFrame_Click(sender, e); e.Handled = true; }
        else if (e.Key == Key.V && !shift && BtnPasteFrame?.IsEnabled == true) { BtnPasteFrame_Click(sender, e); e.Handled = true; }
    }

    private void ShowNotice(string text, bool isError)
    {
        if (_currentName is null)
        {
            TextEmptyStatus.Text = text;
            TextEmptyStatus.SetResourceReference(TextBlock.ForegroundProperty, isError ? "WarningTextBrush" : "AccentBrush");
            TextEmptyStatus.Visibility = Visibility.Visible;
            TextStatus.Visibility = Visibility.Collapsed;
            return;
        }

        TextStatus.Text = text;
        TextStatus.SetResourceReference(TextBlock.ForegroundProperty, isError ? "WarningTextBrush" : "AccentBrush");
        TextStatus.Visibility = Visibility.Visible;
        TextEmptyStatus.Visibility = Visibility.Collapsed;
    }

    private void StripScroll_PreviewMouseWheel(object sender, MouseWheelEventArgs e)
    {
        if (StripScroll.ScrollableWidth <= 0 || e.Delta == 0)
            return;

        double targetOffset = Math.Clamp(
            StripScroll.HorizontalOffset - (e.Delta * 0.75),
            0.0,
            StripScroll.ScrollableWidth);
        StripScroll.ScrollToHorizontalOffset(targetOffset);
        e.Handled = true;
    }

    private void ClearNotice()
    {
        TextStatus.Visibility = Visibility.Collapsed;
        TextEmptyStatus.Visibility = Visibility.Collapsed;
    }
}
