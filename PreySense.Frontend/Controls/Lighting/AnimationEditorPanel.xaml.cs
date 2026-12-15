using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using Microsoft.Win32;
using PreySense.Frontend.Services;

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
    private readonly DispatcherTimer _deleteArmTimer;
    private readonly LightingRgb[] _liveBuffer = new LightingRgb[LightingCellGeometry.CellCount];
    private readonly List<EditFrame> _frames = [];
    private readonly List<(Border Card, AnimationFrameThumb Thumb, TextBlock Label)> _thumbs = [];
    private readonly List<(List<EditFrame> Frames, int Selected)> _undo = [];
    private readonly List<(List<EditFrame> Frames, int Selected)> _redo = [];

    private ILightingEditorHost? _host;
    private LightingKeyboardTopology _topology = LightingKeyboardTopology.PerKey;
    private string? _currentName;
    private LightingMusicReaction _music = LightingMusicReaction.None;
    private int _selectedIndex;
    private bool _loading;
    private bool _strokeOpen;
    private bool _deleteArmed;
    private string? _lastMergeKey;
    private DateTime _lastMergeUtc;

    public event Action<LightingAnimationData>? AnimationActivated;

    public AnimationEditorPanel()
    {
        InitializeComponent();

        _saveTimer = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromMilliseconds(600) };
        _saveTimer.Tick += (_, _) => SaveCurrent();

        _playTimer = new DispatcherTimer(DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(33) };
        _playTimer.Tick += (_, _) =>
        {
            if (_host is null) return;
            _host.CopyLatestFrame(_liveBuffer);
            AnimKeyboard.UpdateLiveFrame(_liveBuffer);
        };

        _deleteArmTimer = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromSeconds(3) };
        _deleteArmTimer.Tick += (_, _) => DisarmDelete();

        AnimKeyboard.StrokeStarted += () =>
        {
            _strokeOpen = true;
            Focus();
        };
        AnimKeyboard.KeyPainted += OnCanvasKeyPainted;

        BrushEditor.ColorChanged += (_, rgb) => AnimKeyboard.PaintColorHex = rgb.ToHex();
        BrushEditor.FillAllRequested += rgb =>
        {
            if (_currentName is null || _frames.Count == 0) return;
            Remember();
            Array.Fill(_frames[_selectedIndex].Cells, rgb);
            OnFrameEdited();
        };
        BrushEditor.ClearAllRequested += () =>
        {
            if (_currentName is null || _frames.Count == 0) return;
            Remember();
            Array.Clear(_frames[_selectedIndex].Cells);
            OnFrameEdited();
        };
        AnimKeyboard.PaintColorHex = BrushEditor.ActiveColor.ToHex();

        Unloaded += (_, _) => FlushAndPause();
    }

    public void Initialize(ILightingEditorHost host, LightingKeyboardTopology topology)
    {
        _host = host;
        _topology = topology;
        AnimKeyboard.ZoneCount = topology switch
        {
            LightingKeyboardTopology.ThreeZone => 3,
            LightingKeyboardTopology.FourZone => 4,
            _ => 0
        };
        BrushEditor.AttachHost(host);
        PopulateStarterCombo();
        RefreshList();

        if (_currentName != null && !_host.AnimationExists(_currentName))
            _currentName = null;
        if (_currentName is null && _host.ListAnimations().FirstOrDefault() is { } first)
            OpenAnimation(first);
        else
            ShowSelectedFrame();
    }

    public void UpdateTopology(LightingKeyboardTopology topology)
    {
        _topology = topology;
        AnimKeyboard.ZoneCount = topology switch
        {
            LightingKeyboardTopology.ThreeZone => 3,
            LightingKeyboardTopology.FourZone => 4,
            _ => 0
        };
    }

    public void FlushAndPause()
    {
        if (_saveTimer.IsEnabled) SaveCurrent();
        StopPlaying();
        DisarmDelete();
    }

    private void PopulateStarterCombo()
    {
        if (_host is null) return;
        _loading = true;
        try
        {
            var items = new List<string> { LocalizationService.Get("Lighting_Anim_From_Starter") };
            items.AddRange(_host.StarterNames);
            ComboStarters.ItemsSource = items;
            ComboStarters.SelectedIndex = 0;
        }
        finally
        {
            _loading = false;
        }
    }

    private void RefreshList()
    {
        if (_host is null) return;
        _loading = true;
        try
        {
            var names = _host.ListAnimations();
            ComboAnimations.ItemsSource = names;
            ComboAnimations.SelectedItem = _currentName != null && names.Contains(_currentName) ? _currentName : null;
            BoxAnimName.Text = _currentName ?? string.Empty;
        }
        finally
        {
            _loading = false;
        }

        bool hasAnim = _currentName != null && _frames.Count > 0;
        PanelFrameControls.IsEnabled = hasAnim;
        BoxAnimName.IsEnabled = BtnRenameAnim.IsEnabled = BtnDeleteAnim.IsEnabled = BtnExportAnim.IsEnabled = BtnCopyAnim.IsEnabled = _currentName != null;
        BtnPlayAnim.IsEnabled = hasAnim;
        UpdateHistoryButtons();
        if (_currentName == null)
            TextSummary.Text = LocalizationService.Get("Lighting_Anim_Empty");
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

        _loading = true;
        try
        {
            BoxHoldSeconds.Text = any ? _frames[_selectedIndex].Hold.ToString("0.00", CultureInfo.InvariantCulture) : "0.50";
            BoxFadeSeconds.Text = any ? _frames[_selectedIndex].Fade.ToString("0.00", CultureInfo.InvariantCulture) : "0.00";
        }
        finally
        {
            _loading = false;
        }

        if (any)
        {
            double totalLoop = _frames.Sum(f => Math.Max(1.0 / 60.0, f.Hold + f.Fade));
            TextSummary.Text = _music == LightingMusicReaction.Beat
                ? $"{LocalizationService.Format("Lighting_Anim_Frame_0_of_1", _selectedIndex + 1, _frames.Count)} · {LocalizationService.Get("Lighting_Anim_One_Per_Beat")}"
                : $"{LocalizationService.Format("Lighting_Anim_Frame_0_of_1", _selectedIndex + 1, _frames.Count)} · {LocalizationService.Format("Lighting_Anim_Loop_Seconds_0", totalLoop)}";
        }
    }

    private void RebuildStrip()
    {
        PanelStrip.Children.Clear();
        _thumbs.Clear();
        for (int i = 0; i < _frames.Count; i++)
        {
            int idx = i;
            var thumb = new AnimationFrameThumb(_frames[i].Cells);
            var label = new TextBlock { FontSize = 11, HorizontalAlignment = HorizontalAlignment.Center, Margin = new Thickness(0, 3, 0, 0) };
            label.SetResourceReference(TextBlock.ForegroundProperty, "TextSecondaryBrush");

            var stack = new StackPanel();
            stack.Children.Add(thumb);
            stack.Children.Add(label);

            var card = new Border
            {
                BorderThickness = new Thickness(2),
                CornerRadius = new CornerRadius(6),
                Padding = new Thickness(4),
                Margin = new Thickness(0, 0, 6, 0),
                Cursor = Cursors.Hand,
                Child = stack
            };
            card.SetResourceReference(Border.BackgroundProperty, "ElevatedCardBgBrush");
            if (i == _selectedIndex)
                card.SetResourceReference(Border.BorderBrushProperty, "AccentBrush");
            else
                card.SetResourceReference(Border.BorderBrushProperty, "BorderSubtleBrush");

            card.MouseLeftButtonDown += (_, _) => SelectFrame(idx);
            PanelStrip.Children.Add(card);
            _thumbs.Add((card, thumb, label));
            UpdateThumb(i);
        }
    }

    private void UpdateThumb(int index)
    {
        if (index < 0 || index >= _thumbs.Count || index >= _frames.Count) return;
        var (_, thumb, label) = _thumbs[index];
        var f = _frames[index];
        thumb.Cells = f.Cells;
        thumb.InvalidateVisual();
        label.Text = f.Fade > 0
            ? $"{index + 1} · {f.Hold:0.##}s + {f.Fade:0.##}s"
            : $"{index + 1} · {f.Hold:0.##}s";
    }

    private void SelectFrame(int index)
    {
        _selectedIndex = Math.Clamp(index, 0, Math.Max(0, _frames.Count - 1));
        StopPlaying();
        for (int i = 0; i < _thumbs.Count; i++)
            _thumbs[i].Card.SetResourceReference(Border.BorderBrushProperty, i == _selectedIndex ? "AccentBrush" : "BorderSubtleBrush");
        ShowSelectedFrame();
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
        if (!SaveCurrent()) return;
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

    private void ComboStarters_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_loading || _host is null || ComboStarters.SelectedIndex <= 0) return;
        if (ComboStarters.SelectedItem is not string starter) return;
        var anim = _host.CreateStarterAnimation(starter, BrushEditor.ActiveColor);
        _loading = true;
        ComboStarters.SelectedIndex = 0;
        _loading = false;
        if (anim is null) return;

        StopPlaying();
        if (_saveTimer.IsEnabled) SaveCurrent();
        LoadFrames(anim);
        StartNewAnimation(_host.UniqueAnimationName(starter));
        BtnPlayAnim.IsChecked = true;
    }

    private void BtnCopyAnim_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || _currentName is null) return;
        if (_saveTimer.IsEnabled) SaveCurrent();
        ClearHistory();
        StartNewAnimation(_host.UniqueAnimationName($"{_currentName} Copy"));
    }

    private void BtnDeleteAnim_Click(object sender, RoutedEventArgs e)
    {
        if (_host is null || _currentName is null) return;
        if (!_deleteArmed)
        {
            _deleteArmed = true;
            TextDeleteAnim.Text = LocalizationService.Get("Lighting_Confirm_Delete");
            _deleteArmTimer.Start();
            return;
        }
        DisarmDelete();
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

    private void DisarmDelete()
    {
        _deleteArmTimer.Stop();
        _deleteArmed = false;
        TextDeleteAnim.Text = LocalizationService.Get("Delete");
    }

    private void BoxAnimName_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter) { RenameCurrent(); e.Handled = true; }
    }

    private void BtnRenameAnim_Click(object sender, RoutedEventArgs e) => RenameCurrent();

    private void RenameCurrent()
    {
        if (_host is null || _currentName is null) return;
        string next = BoxAnimName.Text?.Trim() ?? string.Empty;
        if (string.IsNullOrEmpty(next) || next == _currentName) return;
        if (!string.Equals(next, _currentName, StringComparison.OrdinalIgnoreCase) && _host.AnimationExists(next))
        {
            ShowNotice(LocalizationService.Format("Lighting_Anim_Exists_0", next), isError: true);
            return;
        }
        string old = _currentName;
        _currentName = next;
        if (!SaveCurrent()) { _currentName = old; return; }
        if (!string.Equals(next, old, StringComparison.OrdinalIgnoreCase))
            _host.DeleteAnimation(old);
        RefreshList();
        ClearNotice();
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
        if (dlg.ShowDialog() != true) return;
        try
        {
            _host.ExportAnimation(ToData(), dlg.FileName);
            ShowNotice(LocalizationService.Get("Lighting_Anim_Exported"), isError: false);
        }
        catch (Exception ex) { ShowNotice(ex.Message, isError: true); }
    }

    private void BtnPlayAnim_Changed(object sender, RoutedEventArgs e)
    {
        if (_loading) return;
        SetPlaying(BtnPlayAnim.IsChecked == true);
    }

    private void SetPlaying(bool on)
    {
        if (_host is null || _currentName is null) return;
        TextPlayAnim.Text = LocalizationService.Get(on ? "Lighting_Stop" : "Lighting_Anim_Play");
        if (on)
        {
            var data = ToData();
            _host.ActivateAnimation(data, pinnedFrame: -1, fromStart: true);
            AnimationActivated?.Invoke(data);
            foreach (var (card, _, _) in _thumbs)
                card.SetResourceReference(Border.BorderBrushProperty, "BorderSubtleBrush");
            _playTimer.Start();
        }
        else
        {
            _playTimer.Stop();
            SelectFrame(_selectedIndex);
        }
    }

    private void StopPlaying()
    {
        if (BtnPlayAnim.IsChecked != true) return;
        _loading = true;
        BtnPlayAnim.IsChecked = false;
        TextPlayAnim.Text = LocalizationService.Get("Lighting_Anim_Play");
        _loading = false;
        _playTimer.Stop();
        for (int i = 0; i < _thumbs.Count; i++)
            _thumbs[i].Card.SetResourceReference(Border.BorderBrushProperty, i == _selectedIndex ? "AccentBrush" : "BorderSubtleBrush");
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
        if (double.TryParse(BoxHoldSeconds.Text, NumberStyles.Float, CultureInfo.CurrentCulture, out double h)
            || double.TryParse(BoxHoldSeconds.Text, NumberStyles.Float, CultureInfo.InvariantCulture, out h))
        {
            double clamped = Math.Clamp(h, 0.0, LightingAnimationFrameData.MaxHold);
            if (Math.Abs(clamped - _frames[_selectedIndex].Hold) > 0.001)
            {
                Remember($"hold:{_selectedIndex}");
                _frames[_selectedIndex].Hold = clamped;
                changed = true;
            }
        }
        if (double.TryParse(BoxFadeSeconds.Text, NumberStyles.Float, CultureInfo.CurrentCulture, out double f)
            || double.TryParse(BoxFadeSeconds.Text, NumberStyles.Float, CultureInfo.InvariantCulture, out f))
        {
            double clamped = Math.Clamp(f, 0.0, LightingAnimationFrameData.MaxFade);
            if (Math.Abs(clamped - _frames[_selectedIndex].Fade) > 0.001)
            {
                Remember($"fade:{_selectedIndex}");
                _frames[_selectedIndex].Fade = clamped;
                changed = true;
            }
        }
        if (changed) OnFrameEdited();
        else ShowSelectedFrame();
    }

    private void BtnApplyTimesAll_Click(object sender, RoutedEventArgs e)
    {
        if (_frames.Count == 0) return;
        Remember();
        double hold = _frames[_selectedIndex].Hold;
        double fade = _frames[_selectedIndex].Fade;
        foreach (var frame in _frames)
        {
            frame.Hold = hold;
            frame.Fade = fade;
        }
        for (int i = 0; i < _thumbs.Count; i++) UpdateThumb(i);
        OnFrameEdited();
    }

    private void BtnNewFrame_Click(object sender, RoutedEventArgs e)
    {
        if (_frames.Count == 0) return;
        InsertFrame(new EditFrame { Hold = _frames[_selectedIndex].Hold, Fade = _frames[_selectedIndex].Fade });
    }

    private void BtnDupFrame_Click(object sender, RoutedEventArgs e)
    {
        if (_frames.Count == 0) return;
        InsertFrame(_frames[_selectedIndex].Copy());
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

    private void MoveSelectedFrame(int delta)
    {
        int target = _selectedIndex + delta;
        if (target < 0 || target >= _frames.Count) return;
        Remember();
        (_frames[_selectedIndex], _frames[target]) = (_frames[target], _frames[_selectedIndex]);
        _selectedIndex = target;
        RebuildStrip();
        OnFrameEdited();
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
        BtnUndo.IsEnabled = _undo.Count > 0;
        BtnRedo.IsEnabled = _redo.Count > 0;
    }

    private void RootAnimationEditor_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.OriginalSource is TextBox || !Keyboard.Modifiers.HasFlag(ModifierKeys.Control))
            return;
        bool shift = Keyboard.Modifiers.HasFlag(ModifierKeys.Shift);
        if (e.Key == Key.Z && !shift) { StepHistory(_undo, _redo); e.Handled = true; }
        else if (e.Key == Key.Y || (e.Key == Key.Z && shift)) { StepHistory(_redo, _undo); e.Handled = true; }
    }

    private void ShowNotice(string text, bool isError)
    {
        TextStatus.Text = text;
        TextStatus.SetResourceReference(TextBlock.ForegroundProperty, isError ? "WarningTextBrush" : "AccentBrush");
        TextStatus.Visibility = Visibility.Visible;
    }

    private void ClearNotice() => TextStatus.Visibility = Visibility.Collapsed;
}
