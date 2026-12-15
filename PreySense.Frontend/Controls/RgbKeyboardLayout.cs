using System.Collections.Specialized;
using System.ComponentModel;
using System.Globalization;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Input;
using System.Windows.Media;
using PreySense.Frontend.Controls.Lighting;
using PreySense.Frontend.ViewModels;
using OemKeyBridge = PreySense.Lighting.Layout.OemKeyBridge;
using PreySense.Rgb;

namespace PreySense.Frontend.Controls;

public sealed record KeyboardKeyPlacement(int Index, string Name, string Label, Rect Bounds, int Cell = -1);

/// <summary>Readable PC key geometry. Wire indices always come from the detected OEM layout.</summary>
public static class KeyboardLayoutGeometry
{
    public static bool HasNumpad(IEnumerable<LightingLedInfo> keys) =>
        keys.Any(k => LightingDeviceInfo.IsNumpadKeyName(k.Name));

    public static IReadOnlyList<KeyboardKeyPlacement> Build(IEnumerable<LightingLedInfo> keys)
    {
        var source = keys.ToArray();
        return IsPh1671Layout(source) ? BuildPh1671(source, HasNumpad(source)) : BuildGeneric(source);
    }

    private static bool IsPh1671Layout(LightingLedInfo[] source)
    {
        if (source.Length < 4) return false;
        var names = new HashSet<string>(source.Select(k => Normalize(k.Name)), StringComparer.OrdinalIgnoreCase);
        return (names.Contains("A") && names.Contains("Q"))
            || (names.Contains("SPACE") && (names.Contains("E") || names.Contains("W") || names.Contains("ENTER")));
    }

    private static IReadOnlyList<KeyboardKeyPlacement> BuildPh1671(LightingLedInfo[] source, bool includeNumpad = true)
    {
        // Measured PH16-71 coordinates from RaptorSense PhysicalLayout, scaled so a standard 52x52 keycap is 36x36.
        const double scale = 36.0 / 52.0;
        const double pitch = 64.3;
        const double keyW = 52, smallW = 46, fW = 45, rowH = 52, fRowH = 34;
        const double fRow = 0, row1 = 48, row2 = 114, row3 = 180, row4 = 246, row5 = 312;
        double[] numpadX = [967, 1025, 1082, 1139];

        var positions = new Dictionary<string, (double X, double Y, double W, double H, string Label)>(StringComparer.OrdinalIgnoreCase);
        void Add(string key, double x, double y, double width, double height, string? label = null) =>
            positions[key] = (x * scale, y * scale, width * scale, height * scale, label ?? key);
        void Run(string[] keys, double startX, double y, Func<string, string>? labelFor = null)
        {
            for (int i = 0; i < keys.Length; i++)
                Add(keys[i], startX + i * pitch, y, keyW, rowH, labelFor?.Invoke(keys[i]) ?? keys[i]);
        }

        // F-row: Esc + three 4-key F-groups + PrtSc/Ins/Del + 4 media/power keys above numpad.
        (string Key, string Label)[] fRowKeys =
        [
            ("ESCAPE", "Esc"), ("F1", "F1"), ("F2", "F2"), ("F3", "F3"), ("F4", "F4"),
            ("F5", "F5"), ("F6", "F6"), ("F7", "F7"), ("F8", "F8"),
            ("F9", "F9"), ("F10", "F10"), ("F11", "F11"), ("F12", "F12"),
            ("PRINTSCREEN", "PrtSc"), ("INSERT", "Ins"), ("DELETE", "Del"),
        ];
        double[] fX = [0, 69, 126, 183, 240, 309, 366, 423, 480, 549, 606, 663, 720, 789, 846, 903];
        for (int i = 0; i < fRowKeys.Length; i++)
            Add(fRowKeys[i].Key, fX[i], fRow, i == 0 ? 47 : fW, fRowH, fRowKeys[i].Label);

        if (includeNumpad)
        {
            (string Key, string Label)[] mediaKeys = [("VOLUMEDOWN", "⏮"), ("VOLUMEUP", "⏯"), ("MUTE", "⏭"), ("POWER", "⏻")];
            for (int i = 0; i < mediaKeys.Length; i++)
                Add(mediaKeys[i].Key, numpadX[i], fRow, fW, fRowH, mediaKeys[i].Label);
        }
        else
        {
            // Tenkeyless (e.g., 14" Predator Triton / Sunrex 767x): stack Power, Predator, and media column cleanly without empty numpad columns.
            Add("POWER", numpadX[0], fRow, fW, fRowH, "⏻");
            Add("PREDATORSENSE", numpadX[0], row1, smallW, rowH, "P");
            Add("VOLUMEUP", numpadX[0], row2, smallW, rowH, "⏯");
            Add("VOLUMEDOWN", numpadX[0], row3, smallW, rowH, "⏮");
            Add("MUTE", numpadX[0], row4, smallW, rowH, "⏭");
        }

        static string CapLabel(string key) => key switch
        {
            "`" => "~\n`", "1" => "!\n1", "2" => "@\n2", "3" => "#\n3", "4" => "$\n4", "5" => "%\n5",
            "6" => "^\n6", "7" => "&\n7", "8" => "*\n8", "9" => "(\n9", "0" => ")\n0",
            "-" => "_\n-", "=" => "+\n=", "[" => "{\n[", "]" => "}\n]", "\\" => "|\n\\",
            ";" => ":\n;", "'" => "\"\n'", "," => "<\n,", "." => ">\n.", "/" => "?\n/",
            _ => key
        };

        Add("`", 0, row1, 50, rowH, CapLabel("`"));
        Run(["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "="], 57, row1, CapLabel);
        Add("BACKSPACE", 828, row1, 117, rowH, "Backspace");

        Add("TAB", 0, row2, 75, rowH, "Tab");
        Run(["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "[", "]"], 87, row2, CapLabel);
        Add("\\", 859, row2, 86, rowH, CapLabel("\\"));

        Add("CAPSLOCK", 0, row3, 87, rowH, "Caps Lock");
        Run(["A", "S", "D", "F", "G", "H", "J", "K", "L", ";", "'"], 97, row3, CapLabel);
        Add("ENTER", 805, row3, 140, rowH, "Enter");

        Add("LEFTSHIFT", 0, row4, 117, rowH, "Shift");
        Run(["Z", "X", "C", "V", "B", "N", "M", ",", ".", "/"], 129, row4, CapLabel);
        Add("RIGHTSHIFT", 773, row4, 112, rowH, "Shift");
        Add("UPARROW", 897, row4, 50, rowH, "▲");

        Run(["LEFTCONTROL", "LEFTFN", "LEFTWINDOWS", "LEFTALT"], 0, row5, k => k switch
        {
            "LEFTCONTROL" => "Ctrl", "LEFTFN" => "Fn", "LEFTWINDOWS" => "Win", "LEFTALT" => "Alt", _ => k
        });
        Add("SPACE", 257, row5, 312, rowH, "Space");
        Run(["RIGHTALT", "OPTION"], 580, row5, k => k == "RIGHTALT" ? "Alt Gr" : "Menu");
        Add("RIGHTCONTROL", 709, row5, 110, rowH, "Copilot");
        Add("LEFTARROW", 832, row5, 50, rowH, "◀");
        Add("DOWNARROW", 897, row5, 50, rowH, "▼");
        Add("RIGHTARROW", 961, row5, 50, rowH, "▶");

        if (includeNumpad)
        {
            (string Key, string Label)[][] numpad =
            [
                [("PREDATORSENSE", "P"), ("NUMLOCK", "NumLk"), ("NUM/", "/"), ("NUM*", "*")],
                [("NUM7", "7"), ("NUM8", "8"), ("NUM9", "9"), ("NUM-", "-")],
                [("NUM4", "4"), ("NUM5", "5"), ("NUM6", "6"), ("NUM+", "+")],
                [("NUM1", "1"), ("NUM2", "2"), ("NUM3", "3")],
            ];
            double[] numpadY = [row1, row2, row3, row4];
            for (int row = 0; row < numpad.Length; row++)
                for (int col = 0; col < numpad[row].Length; col++)
                    Add(numpad[row][col].Key, numpadX[col], numpadY[row], smallW, rowH, numpad[row][col].Label);
            Add("NUMENTER", numpadX[3], row4, smallW, row5 + rowH - row4, "Enter");
            Add("NUM0", numpadX[1], row5, smallW, rowH, "0");
            Add("NUM.", numpadX[2], row5, smallW, rowH, ".");
        }

        var result = new List<KeyboardKeyPlacement>(source.Length);
        var used = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        double extraX = 0, extraY = 6.6;
        foreach (var key in source)
        {
            string name = Normalize(key.Name);
            int cell = OemKeyBridge.CellForOemKeyName(key.Name, key.Index);
            if (positions.TryGetValue(name, out var position) && used.Add(name))
            {
                result.Add(new(key.Index, key.Name, position.Label, new Rect(position.X, position.Y, position.W, position.H), cell));
            }
            else
            {
                result.Add(new(key.Index, key.Name, key.Name, new Rect(extraX * 40, extraY * 40, 56, 36), cell));
                extraX += 1.5;
                if (extraX > 21) { extraX = 0; extraY += 1.1; }
            }
        }
        return result;
    }

    private static IReadOnlyList<KeyboardKeyPlacement> BuildGeneric(LightingLedInfo[] source)
    {
        bool numberPad = source.Any(k => Normalize(k.Name).StartsWith("NUM", StringComparison.Ordinal));
        var positions = new Dictionary<string, (double X, double Y, double W, double H, string Label)>(StringComparer.OrdinalIgnoreCase);
        void Add(string key, double x, double y, double width = 1, double height = 1, string? label = null) =>
            positions[key] = (x, y, width, height, label ?? key);
        void Row(string[] names, double x, double y) { foreach (string name in names) { Add(name, x, y); x++; } }
        Add("ESCAPE", 0, 0, label: "Esc");
        for (int i = 1; i <= 12; i++) Add($"F{i}", 1 + i + (i > 4 ? 0.5 : 0) + (i > 8 ? 0.5 : 0), 0);
        Row(["`", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "="], 0, 1.3);
        Add("BACKSPACE", 13, 1.3, 2, label: "Backspace");
        Add("TAB", 0, 2.3, 1.5, label: "Tab");
        Row(["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "[", "]"], 1.5, 2.3);
        Add("\\", 13.5, 2.3, 1.5, label: "\\");
        Add("CAPSLOCK", 0, 3.3, 1.75, label: "Caps");
        Row(["A", "S", "D", "F", "G", "H", "J", "K", "L", ";", "'"], 1.75, 3.3);
        Add("ENTER", 12.75, 3.3, 2.25, label: "Enter");
        Add("LEFTSHIFT", 0, 4.3, 2.25, label: "Shift");
        Row(["Z", "X", "C", "V", "B", "N", "M", ",", ".", "/"], 2.25, 4.3);
        Add("RIGHTSHIFT", 12.25, 4.3, 2.75, label: "Shift");
        Add("LEFTCONTROL", 0, 5.3, 1.25, label: "Ctrl");
        Add("LEFTFN", 1.25, 5.3, label: "Fn");
        Add("LEFTWINDOWS", 2.25, 5.3, 1.25, label: "Win");
        Add("LEFTALT", 3.5, 5.3, 1.25, label: "Alt");
        Add("SPACE", 4.75, 5.3, 6, label: "Space");
        if (source.Any(k => Normalize(k.Name) is "LEFTSPACE" or "RIGHTSPACE"))
        {
            Add("LEFTSPACE", 4.75, 5.3, 2, label: "Space L");
            Add("SPACE", 6.75, 5.3, 2, label: "Space");
            Add("RIGHTSPACE", 8.75, 5.3, 2, label: "Space R");
        }
        Add("RIGHTALT", 10.75, 5.3, 1.25, label: "Alt Gr");
        Add("OPTION", 12, 5.3, 1.5, label: "Menu");
        Add("RIGHTCONTROL", 13.5, 5.3, 1.5, label: "Ctrl");
        Add("PRINTSCREEN", 15.5, 0, label: "PrtSc");
        Add("PREDATORSENSE", 16.5, 0, label: "P");
        Add("PAUSE/BREAK", 17.5, 0, label: "Pause");
        Row(["INSERT", "HOME", "PAGEUP"], 15.5, 1.3);
        Row(["DELETE", "END", "PAGEDOWN"], 15.5, 2.3);
        Add("UPARROW", 16.5, 4.3, label: "↑");
        Add("LEFTARROW", 15.5, 5.3, label: "←");
        Add("DOWNARROW", 16.5, 5.3, label: "↓");
        Add("RIGHTARROW", 17.5, 5.3, label: "→");
        if (numberPad)
        {
            Row(["NUMLOCK", "NUM/", "NUM*", "NUM-"], 19, 1.3);
            Row(["NUM7", "NUM8", "NUM9"], 19, 2.3);
            Row(["NUM4", "NUM5", "NUM6"], 19, 3.3);
            Row(["NUM1", "NUM2", "NUM3"], 19, 4.3);
            Add("NUM+", 22, 2.3, height: 2, label: "+");
            Add("NUMENTER", 22, 4.3, height: 2, label: "Enter");
            Add("NUM0", 19, 5.3, 2, label: "0");
            Add("NUM.", 21, 5.3, label: ".");
            Row(["MUTE", "VOLUMEDOWN", "VOLUMEUP", "POWER"], 19, 0);
        }
        var result = new List<KeyboardKeyPlacement>();
        var used = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        double extraX = 0, extraY = 6.6;
        foreach (var key in source)
        {
            string name = Normalize(key.Name);
            if (positions.TryGetValue(name, out var position) && used.Add(name))
            {
                string label = position.Label switch
                {
                    "INSERT" => "Ins", "HOME" => "Home", "PAGEUP" => "PgUp", "DELETE" => "Del", "END" => "End", "PAGEDOWN" => "PgDn",
                    "NUMLOCK" => "NumLk", "MUTE" => "Mute", "VOLUMEDOWN" => "Vol−", "VOLUMEUP" => "Vol+", "POWER" => "Power",
                    _ => position.Label.StartsWith("NUM", StringComparison.Ordinal) ? position.Label[3..] : position.Label
                };
                result.Add(new(key.Index, key.Name, label, new Rect(position.X * 40, position.Y * 40, position.W * 40 - 4, position.H * 40 - 4)));
            }
            else
            {
                result.Add(new(key.Index, key.Name, key.Name, new Rect(extraX * 40, extraY * 40, 56, 36)));
                extraX += 1.5;
                if (extraX > (numberPad ? 21 : 17)) { extraX = 0; extraY += 1.1; }
            }
        }
        return result;
    }

    /// <summary>Builds physical PH16-71 placements mapped to 128-cell indices for studio previews, 3-zone, and 4-zone keyboards.</summary>
    public static IReadOnlyList<KeyboardKeyPlacement> BuildCellPreviewLayout(bool includeNumpad = true)
    {
        var infos = (includeNumpad
                ? LightingCellGeometry.Keys
                : LightingCellGeometry.Keys.Where(k =>
                    !LightingDeviceInfo.IsNumpadKeyName(k.OemName)
                    && !LightingDeviceInfo.IsNumpadKeyName(k.Label)))
            .Select(k => new LightingLedInfo(k.Cell, k.OemName))
            .ToArray();
        return BuildPh1671(infos, includeNumpad);
    }

    internal static bool IsPredatorKey(string name) =>
        string.Equals(Normalize(name), "PREDATORSENSE", StringComparison.Ordinal);

    internal static string NormalizeKeyName(string name) => Normalize(name);

    private static string Normalize(string name)
    {
        string key = name.Replace(" (ANSI)", "", StringComparison.OrdinalIgnoreCase).Replace(" ", "").ToUpperInvariant();
        if (key.StartsWith("NUMBERPAD", StringComparison.Ordinal)) key = "NUM" + key[9..];
        if (key.Length > 0 && key.All(c => c == '\\')) return "\\";
        return key switch
        {
            "LEFTENTER" or "RETURN" => "ENTER",
            "MENU" => "OPTION",
            "MEDIAPREVIOUS" or "PREV" => "VOLUMEDOWN",
            "MEDIAPLAY/PAUSE" or "PLAY" => "VOLUMEUP",
            "NEXT" => "MUTE",
            "PREDATOR" => "PREDATORSENSE",
            "CTRL" => "LEFTCONTROL",
            "RCTRL" => "RIGHTCONTROL",
            "SHIFT" => "LEFTSHIFT",
            "RSHIFT" => "RIGHTSHIFT",
            "CAPS" => "CAPSLOCK",
            "FN" => "LEFTFN",
            "WIN" => "LEFTWINDOWS",
            "ALT" => "LEFTALT",
            "ALTGR" => "RIGHTALT",
            "BKSP" or "014" => "BACKSPACE",
            "PRTSC" => "PRINTSCREEN",
            "INS" => "INSERT",
            "DEL" => "DELETE",
            "LEFT" => "LEFTARROW",
            "RIGHT" => "RIGHTARROW",
            "UP" => "UPARROW",
            "DOWN" => "DOWNARROW",
            "NUMLK" => "NUMLOCK",
            "NUMENT" => "NUMENTER",
            "042" or "045" => "\\",
            "056" => "/",
            "131" => "SPACE",
            _ => key
        };
    }
}

public sealed class RgbKeyboardLayout : FrameworkElement
{
    private static DependencyProperty ThemeBrush(string name) => DependencyProperty.Register(name, typeof(Brush), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty KeyBackgroundProperty = ThemeBrush("KeyBackground");
    public static readonly DependencyProperty KeyForegroundProperty = ThemeBrush("KeyForeground");
    public static readonly DependencyProperty KeyAccentProperty = ThemeBrush("KeyAccent");
    public static readonly DependencyProperty KeyBorderProperty = ThemeBrush("KeyBorder");
    public static readonly DependencyProperty KeysSourceProperty = DependencyProperty.Register(nameof(KeysSource), typeof(IEnumerable<LightingLedEditor>), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(null, (d, e) => ((RgbKeyboardLayout)d).ChangeSource(e.OldValue, e.NewValue)));
    public static readonly DependencyProperty SelectedKeyProperty = DependencyProperty.Register(nameof(SelectedKey), typeof(LightingLedEditor), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.BindsTwoWayByDefault | FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty SelectedKeysProperty = DependencyProperty.Register(nameof(SelectedKeys), typeof(IList<LightingLedEditor>), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(null, (d, e) => ((RgbKeyboardLayout)d).ChangeSelection(e.OldValue, e.NewValue)));
    public static readonly DependencyProperty CommonColorHexProperty = DependencyProperty.Register(nameof(CommonColorHex), typeof(string), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata("#00E5FF", FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty UseIndividualColorsProperty = DependencyProperty.Register(nameof(UseIndividualColors), typeof(bool), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(true, FrameworkPropertyMetadataOptions.BindsTwoWayByDefault | FrameworkPropertyMetadataOptions.AffectsRender));
    public static readonly DependencyProperty IsPaintModeProperty = DependencyProperty.Register(nameof(IsPaintMode), typeof(bool), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(false));
    public static readonly DependencyProperty IsEraseModeProperty = DependencyProperty.Register(nameof(IsEraseMode), typeof(bool), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(false));
    public static readonly DependencyProperty PaintColorHexProperty = DependencyProperty.Register(nameof(PaintColorHex), typeof(string), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(null));
    public static readonly DependencyProperty IsEyedropperActiveProperty = DependencyProperty.Register(nameof(IsEyedropperActive), typeof(bool), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.BindsTwoWayByDefault, (d, _) => ((RgbKeyboardLayout)d).UpdateCursor()));
    public static readonly DependencyProperty IsInteractiveProperty = DependencyProperty.Register(nameof(IsInteractive), typeof(bool), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(true, (d, e) => ((RgbKeyboardLayout)d).OnIsInteractiveChanged((bool)e.NewValue)));
    public static readonly DependencyProperty ZoneCountProperty = DependencyProperty.Register(nameof(ZoneCount), typeof(int), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(0, (d, _) => ((RgbKeyboardLayout)d).Rebuild()));
    public static readonly DependencyProperty UseCellPreviewLayoutProperty = DependencyProperty.Register(nameof(UseCellPreviewLayout), typeof(bool), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(false, (d, _) => ((RgbKeyboardLayout)d).Rebuild()));
    public static readonly DependencyProperty IncludeNumpadProperty = DependencyProperty.Register(nameof(IncludeNumpad), typeof(bool), typeof(RgbKeyboardLayout),
        new FrameworkPropertyMetadata(true, (d, _) => ((RgbKeyboardLayout)d).Rebuild()));

    public IEnumerable<LightingLedEditor>? KeysSource { get => (IEnumerable<LightingLedEditor>?)GetValue(KeysSourceProperty); set => SetValue(KeysSourceProperty, value); }
    public LightingLedEditor? SelectedKey { get => (LightingLedEditor?)GetValue(SelectedKeyProperty); set => SetValue(SelectedKeyProperty, value); }
    public IList<LightingLedEditor>? SelectedKeys { get => (IList<LightingLedEditor>?)GetValue(SelectedKeysProperty); set => SetValue(SelectedKeysProperty, value); }
    public string CommonColorHex { get => (string)GetValue(CommonColorHexProperty); set => SetValue(CommonColorHexProperty, value); }
    public bool UseIndividualColors { get => (bool)GetValue(UseIndividualColorsProperty); set => SetValue(UseIndividualColorsProperty, value); }
    public bool IsPaintMode { get => (bool)GetValue(IsPaintModeProperty); set => SetValue(IsPaintModeProperty, value); }
    public bool IsEraseMode { get => (bool)GetValue(IsEraseModeProperty); set => SetValue(IsEraseModeProperty, value); }
    public string? PaintColorHex { get => (string?)GetValue(PaintColorHexProperty); set => SetValue(PaintColorHexProperty, value); }
    public bool IsEyedropperActive { get => (bool)GetValue(IsEyedropperActiveProperty); set => SetValue(IsEyedropperActiveProperty, value); }
    /// <summary>When false, clicking/hovering/selecting keys is disabled (e.g. non-editable animations).</summary>
    public bool IsInteractive { get => (bool)GetValue(IsInteractiveProperty); set => SetValue(IsInteractiveProperty, value); }
    /// <summary>0 = per-key layout from KeysSource; 3 or 4 = physical keyboard rendered with 3 or 4 lighting zones.</summary>
    public int ZoneCount { get => (int)GetValue(ZoneCountProperty); set => SetValue(ZoneCountProperty, value); }
    /// <summary>When true, builds the 128-cell PH16-71 physical layout even without KeysSource (used by Animation/Live Preview).</summary>
    public bool UseCellPreviewLayout { get => (bool)GetValue(UseCellPreviewLayoutProperty); set => SetValue(UseCellPreviewLayoutProperty, value); }
    /// <summary>When false, omits the numpad columns to match tenkeyless keyboards.</summary>
    public bool IncludeNumpad { get => (bool)GetValue(IncludeNumpadProperty); set => SetValue(IncludeNumpadProperty, value); }

    public event Action? StrokeStarted;
    public event Action<int, string, bool>? KeyPainted;
    public event EventHandler<Color>? KeyColorPicked;

    private readonly List<LightingLedEditor> _localSelection = new();
    private IList<LightingLedEditor> Selection => SelectedKeys ?? _localSelection;
    private Point? _dragStart;
    private bool _dragging, _additiveDrag;
    private bool? _paintErase;
    private Rect? _selectionRectangle;
    private LightingLedEditor[] _selectionBeforeDrag = Array.Empty<LightingLedEditor>();
    private int? _anchor;
    private readonly List<LightingLedEditor> _keys = new();
    private readonly Dictionary<int, LightingLedEditor> _keysByIndex = new();
    private readonly Dictionary<int, LightingLedEditor> _editorsByCell = new();
    private readonly Dictionary<int, FormattedText> _cachedKeyTexts = new();
    private Brush? _lastTextForeground;
    private Color? _lastTextForegroundColor;
    private Color? _lastAccentColor;
    private double _lastTextDpi = double.NaN;
    private IReadOnlyList<KeyboardKeyPlacement> _placements = Array.Empty<KeyboardKeyPlacement>();
    private double[] _zoneDividerXs = Array.Empty<double>();
    private Rect[] _zoneBounds = Array.Empty<Rect>();
    private double _maxLayoutBottom = 250;
    private bool _listening;
    private bool _isZoneLayout;

    // Live frame buffer (128 cells) for zero-allocation-per-frame animated previews
    private readonly LightingRgb[] _liveFrame = new LightingRgb[LightingCellGeometry.CellCount];
    private bool _hasLiveFrame;

    public RgbKeyboardLayout()
    {
        Focusable = true;
        Cursor = Cursors.Hand;
        ClipToBounds = true;
        SetResourceReference(KeyBackgroundProperty, "ButtonMainBrush");
        SetResourceReference(KeyForegroundProperty, "TextPrimaryBrush");
        SetResourceReference(KeyAccentProperty, "AccentBrush");
        SetResourceReference(KeyBorderProperty, "BorderMainBrush");
        Loaded += (_, _) => { if (!_listening) { ChangeSource(null, KeysSource); ChangeSelection(null, SelectedKeys); } };
        Unloaded += (_, _) =>
        {
            if (KeysSource is INotifyCollectionChanged source) source.CollectionChanged -= OnCollectionChanged;
            foreach (var key in _keys) key.PropertyChanged -= OnKeyChanged;
            if (SelectedKeys is INotifyCollectionChanged selection) selection.CollectionChanged -= OnSelectionChanged;
            _listening = false;
        };
    }

    private static readonly Typeface CachedTypeface = new("Segoe UI");
    private static readonly SolidColorBrush SelectionOverlayBrush = CreateFrozenBrush(Color.FromArgb(32, 128, 128, 128));
    private readonly Dictionary<Color, SolidColorBrush> _brushCache = new();
    private readonly Dictionary<Color, Pen> _penCache = new();
    private readonly Dictionary<(Brush Brush, int ThicknessMilli), Pen> _glyphPenCache = new();
    private Pen? _cachedAccentPen2;
    private Pen? _cachedAccentPen1;
    private Brush? _lastAccentBrush;
    private int _hoveredPlacementIndex = -1;
    private int _hoveredZone = -1;
    internal int HoveredZone => _hoveredZone;

    internal static Geometry PredatorEmblemGeometry => PredatorKeyGeometry;
    internal static Geometry PredatorNeoEmblemGeometry => PredatorNeoLogoGeometry;
    private static readonly Geometry PredatorKeyGeometry = CreatePredatorKeyGeometry();
    private static readonly Geometry PredatorNeoLogoGeometry = CreatePredatorNeoLogoGeometry();
    private static readonly Geometry MediaPrevGeometry = CreateFrozenGeometry(
        "F1 M 4,6.5 H 6.2 V 17.5 H 4 Z M 13,6.5 L 7,12 L 13,17.5 Z M 19.5,6.5 L 13.5,12 L 19.5,17.5 Z");
    private static readonly Geometry MediaPlayPauseGeometry = CreateFrozenGeometry(
        "F1 M 4.5,6.5 L 12.2,12 L 4.5,17.5 Z M 14.5,6.5 H 16.5 V 17.5 H 14.5 Z M 18.2,6.5 H 20.2 V 17.5 H 18.2 Z");
    private static readonly Geometry MediaNextGeometry = CreateFrozenGeometry(
        "F1 M 4.5,6.5 L 10.5,12 L 4.5,17.5 Z M 11,6.5 L 17,12 L 11,17.5 Z M 17.8,6.5 H 20 V 17.5 H 17.8 Z");
    private static readonly Geometry PowerKeyGeometry = CreateFrozenGeometry(
        "M 8.2,6.4 A 6.6,6.6 0 1 0 15.8,6.4 M 12,4.5 V 11.5");
    private static readonly Geometry WindowsKeyGeometry = CreateFrozenGeometry(
        "F1 M 4.5,4.5 H 11.2 V 11.2 H 4.5 Z M 12.8,4.5 H 19.5 V 11.2 H 12.8 Z M 4.5,12.8 H 11.2 V 19.5 H 4.5 Z M 12.8,12.8 H 19.5 V 19.5 H 12.8 Z");
    private static readonly Geometry MenuKeyGeometry = CreateFrozenGeometry(
        "M 5.5,5 H 18.5 V 19 H 5.5 Z M 8.5,9 H 15.5 M 8.5,12 H 15.5 M 8.5,15 H 15.5");
    private static readonly Geometry CopilotKeyGeometry = CreateFrozenGeometry(
        "F1 m711.19 265.2c-27.333 0-46.933 3.07-58.8 9.33 27.067-80.267 47.6-210.13 168-210.13 114.93 0 108.4 138.27 157.87 200.8zm107.33 112.93c-35.467 125.2-70 251.2-110.13 375.33-12.133 36.4-45.733 61.6-84 61.6h-136.27c9.3333-14 16.8-28.933 21.467-45.733 35.467-125.07 70-251.07 110.13-375.33 12.133-36.4 45.733-61.6 84-61.6h136.27c-9.3333 14-16.8 28.934-21.467 45.734m-316.13 704.8c-114.93 0-108.4-138.13-157.87-200.67h267.07c27.467 0 47.067-3.07 58.8-9.33-27.067 80.266-47.6 210-168 210m777.47-758.93h0.93c-32.667-38.266-82.267-57.866-146.67-57.866h-36.4c-34.533-2.8-65.333-26.134-76.533-58.8l-36.4-103.6c-21.463-61.737-80.263-103.74-145.73-103.74h-475.07c-175.6 0-251.2 225.07-292.27 361.33-38.267 127.07-126 341.73-24.267 462.13 46.667 55.067 116.67 57.867 183.07 57.867 34.533 2.8 65.333 26.133 76.533 58.8l36.4 103.6c21.467 61.733 80.267 103.73 145.6 103.73h475.2c175.47 0 251.07-225.07 292.27-361.33 30.8-100.8 68.133-224.93 66.267-324.8 0-50.534-11.2-100-42.933-137.33");
    private static readonly Pen UnlitKeyRimPen = CreateFrozenPen(Color.FromRgb(49, 53, 62), 1.0);
    private static readonly Pen TopBevelPen = CreateFrozenPen(Color.FromArgb(26, 255, 255, 255), 0.8);
    private static readonly Pen HoverKeyRimPen = CreateFrozenPen(Color.FromArgb(165, 255, 255, 255), 1.0);
    private static readonly Pen HoverZoneRimPen = CreateFrozenPen(Color.FromArgb(135, 255, 255, 255), 1.2);

    // "Predator" and the Predator emblem are trademarks of Acer Incorporated, used descriptively
    // to represent the physical PREDATORSENSE key legend on Acer Predator laptops.
    private static Geometry CreatePredatorKeyGeometry()
    {
        var g = Geometry.Parse(
            "F1 " +
            "M 0,0 L 17,41 L 45.5,71 L 63,21 L 63,124.5 L 48,139.5 L 34,172 L 34,92 L 19.5,69 L 19.5,93 L 29.5,103 L 29.5,127 L 0.5,99 Z " +
            "M 133,0 L 116,41 L 87.5,71 L 70,21 L 70,124.5 L 85,139.5 L 99,172 L 99,92 L 113.5,69 L 113.5,93 L 103.5,103 L 103.5,127 L 132.5,99 Z");
        g.Freeze();
        return g;
    }

    // Minimal 6-bar vertical emblem used on Acer Predator Helios Neo laptop lids.
    private static Geometry CreatePredatorNeoLogoGeometry()
    {
        var g = Geometry.Parse(
            "F1 " +
            "M 0,0 L 16,16 V 195 L 0,179 Z " +
            "M 58,95 L 74,111 V 307 L 58,291 Z " +
            "M 98,39 L 114,23 V 215 L 98,231 Z " +
            "M 128,23 L 144,39 V 231 L 128,215 Z " +
            "M 168,111 L 184,95 V 291 L 168,307 Z " +
            "M 226,16 L 242,0 V 179 L 226,195 Z");
        g.Freeze();
        return g;
    }

    private static Geometry CreateFrozenGeometry(string pathData)
    {
        var g = Geometry.Parse(pathData);
        g.Freeze();
        return g;
    }

    private static Pen CreateFrozenPen(Color color, double thickness)
    {
        var pen = new Pen(CreateFrozenBrush(color), thickness);
        pen.Freeze();
        return pen;
    }

    private static SolidColorBrush CreateFrozenBrush(Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        return brush;
    }

    private SolidColorBrush GetBrush(Color color)
    {
        if (!_brushCache.TryGetValue(color, out var brush))
        {
            if (_brushCache.Count > 512) _brushCache.Clear();
            brush = CreateFrozenBrush(color);
            _brushCache[color] = brush;
        }
        return brush;
    }

    private Pen GetRimPen(Color color)
    {
        if (!_penCache.TryGetValue(color, out var pen))
        {
            if (_penCache.Count > 512) _penCache.Clear();
            pen = new Pen(GetBrush(color), 1.0);
            pen.Freeze();
            _penCache[color] = pen;
        }
        return pen;
    }

    private void UpdateCursor() => Cursor = IsEyedropperActive ? Cursors.Cross : IsInteractive ? Cursors.Hand : Cursors.Arrow;

    private void OnIsInteractiveChanged(bool interactive)
    {
        UpdateCursor();
        if (!interactive)
        {
            _hoveredPlacementIndex = -1;
            _hoveredZone = -1;
            _dragStart = null;
            _dragging = false;
            _selectionRectangle = null;
            if (IsMouseCaptured) ReleaseMouseCapture();
            InvalidateVisual();
        }
    }

    /// <summary>Updates the live 128-cell frame rendered on the keyboard preview without allocating per-key objects.</summary>
    public void UpdateLiveFrame(ReadOnlySpan<LightingRgb> cells)
    {
        int count = Math.Min(cells.Length, _liveFrame.Length);
        bool changed = !_hasLiveFrame;
        if (!changed && cells[..count].SequenceEqual(_liveFrame.AsSpan(0, count)))
            return;

        cells[..count].CopyTo(_liveFrame);
        if (count < _liveFrame.Length)
            Array.Clear(_liveFrame, count, _liveFrame.Length - count);
        _hasLiveFrame = true;
        InvalidateVisual();
    }

    /// <summary>Returns the currently displayed color for a cell/key index.</summary>
    public Color GetDisplayedColor(int indexOrCell)
    {
        if (_hasLiveFrame)
        {
            int cell = indexOrCell;
            if (_isZoneLayout && ZoneCount is 3 or 4)
            {
                Span<LightingRgb> zones = stackalloc LightingRgb[ZoneCount];
                LightingCellGeometry.AverageIntoZones(_liveFrame, zones);
                int z = LightingCellGeometry.ZoneOf(cell, ZoneCount);
                return z >= 0 && z < zones.Length ? zones[z].ToMediaColor() : Colors.Black;
            }
            if (cell is >= 0 and < LightingCellGeometry.CellCount)
                return _liveFrame[cell].ToMediaColor();
        }

        if (_isZoneLayout && ZoneCount is 3 or 4)
        {
            int z = LightingCellGeometry.ZoneOf(indexOrCell, ZoneCount);
            if (z >= 0 && _keysByIndex.TryGetValue(z, out var zoneKey) && TryParseHexColor(zoneKey.ColorHex, out var zCol))
                return zCol;
        }

        if (!_isZoneLayout && _editorsByCell.TryGetValue(indexOrCell, out var byCell) && UseIndividualColors && TryParseHexColor(byCell.ColorHex, out var cellCol))
            return cellCol;

        if (_keysByIndex.TryGetValue(indexOrCell, out var editor) && UseIndividualColors && TryParseHexColor(editor.ColorHex, out var col))
            return col;

        return TryParseHexColor(CommonColorHex, out var common) ? common : Color.FromRgb(0, 174, 199);
    }

    public void ClearLiveFrame()
    {
        if (!_hasLiveFrame) return;
        _hasLiveFrame = false;
        Array.Clear(_liveFrame);
        InvalidateVisual();
    }

    private void ChangeSource(object? oldSource, object? newSource)
    {
        if (oldSource is INotifyCollectionChanged oldList) oldList.CollectionChanged -= OnCollectionChanged;
        if (newSource is INotifyCollectionChanged newList)
        {
            newList.CollectionChanged -= OnCollectionChanged;
            newList.CollectionChanged += OnCollectionChanged;
        }
        _listening = true;
        Rebuild();
    }

    private void ChangeSelection(object? oldSelection, object? newSelection)
    {
        if (oldSelection is INotifyCollectionChanged oldList) oldList.CollectionChanged -= OnSelectionChanged;
        if (newSelection is INotifyCollectionChanged newList)
        {
            newList.CollectionChanged -= OnSelectionChanged;
            newList.CollectionChanged += OnSelectionChanged;
        }
        InvalidateVisual();
    }

    private void OnSelectionChanged(object? sender, NotifyCollectionChangedEventArgs e) => InvalidateVisual();
    private void OnCollectionChanged(object? sender, NotifyCollectionChangedEventArgs e) => Rebuild();
    private void OnKeyChanged(object? sender, PropertyChangedEventArgs e) => InvalidateVisual();

    private void Rebuild()
    {
        foreach (var key in _keys) key.PropertyChanged -= OnKeyChanged;
        _keys.Clear();
        _keysByIndex.Clear();
        _editorsByCell.Clear();
        _cachedKeyTexts.Clear();
        if (KeysSource != null) _keys.AddRange(KeysSource);
        foreach (var key in _keys)
        {
            key.PropertyChanged -= OnKeyChanged;
            key.PropertyChanged += OnKeyChanged;
            _keysByIndex[key.Index] = key;
            int cell = OemKeyBridge.CellForOemKeyName(key.Name, key.Index);
            if (cell >= 0) _editorsByCell.TryAdd(cell, key);
        }

        bool looksLikeZones = ZoneCount is 3 or 4
            || (_keys.Count is 3 or 4 && _keys.All(k => k.Name.StartsWith("Zone ", StringComparison.OrdinalIgnoreCase)));
        _isZoneLayout = looksLikeZones;

        if (_isZoneLayout || UseCellPreviewLayout)
        {
            _placements = KeyboardLayoutGeometry.BuildCellPreviewLayout(IncludeNumpad);
        }
        else
        {
            _placements = KeyboardLayoutGeometry.Build(_keys.Select(k => new LightingLedInfo(k.Index, k.Name)));
        }

        if (_isZoneLayout && _placements.Count > 0)
        {
            int effectiveZones = ZoneCount is 3 or 4 ? ZoneCount : (_keys.Count == 3 ? 3 : 4);
            var dividers = new List<double>(Math.Max(0, effectiveZones - 1));
            var zoneBounds = new Rect[effectiveZones];
            double[] rawMinX = new double[effectiveZones];
            double[] rawMaxX = new double[effectiveZones];
            double[] rawMinY = new double[effectiveZones];
            double[] rawMaxY = new double[effectiveZones];
            Array.Fill(rawMinX, double.MaxValue);
            Array.Fill(rawMinY, double.MaxValue);

            foreach (var p in _placements)
            {
                int z = LightingCellGeometry.ZoneOf(p.Index, effectiveZones);
                if ((uint)z >= (uint)effectiveZones) continue;
                rawMinX[z] = Math.Min(rawMinX[z], p.Bounds.Left);
                rawMinY[z] = Math.Min(rawMinY[z], p.Bounds.Top);
                rawMaxX[z] = Math.Max(rawMaxX[z], p.Bounds.Right);
                rawMaxY[z] = Math.Max(rawMaxY[z], p.Bounds.Bottom);
            }

            for (int z = 0; z < effectiveZones - 1; z++)
            {
                if (rawMaxX[z] > 0 && rawMinX[z + 1] >= rawMaxX[z])
                    dividers.Add((rawMaxX[z] + rawMinX[z + 1]) * 0.5);
            }
            _zoneDividerXs = dividers.ToArray();
            _maxLayoutBottom = _placements.Max(p => p.Bounds.Bottom);

            for (int z = 0; z < effectiveZones; z++)
            {
                if (rawMinX[z] == double.MaxValue)
                {
                    zoneBounds[z] = Rect.Empty;
                    continue;
                }
                double left = z > 0 && z - 1 < _zoneDividerXs.Length
                    ? _zoneDividerXs[z - 1] + 2
                    : Math.Max(0, rawMinX[z] - 4);
                double right = z < _zoneDividerXs.Length
                    ? _zoneDividerXs[z] - 2
                    : rawMaxX[z] + 4;
                double top = Math.Max(0, rawMinY[z] - 4);
                double bottom = _maxLayoutBottom + 4;
                zoneBounds[z] = new Rect(left, top, Math.Max(1, right - left), Math.Max(1, bottom - top));
            }
            _zoneBounds = zoneBounds;
        }
        else
        {
            _zoneDividerXs = Array.Empty<double>();
            _zoneBounds = Array.Empty<Rect>();
        }

        InvalidateMeasure();
        InvalidateVisual();
    }

    protected override Size MeasureOverride(Size availableSize) => new(
        _placements.Count == 0 ? 740 : _placements.Max(p => p.Bounds.Right) + 1,
        _placements.Count == 0 ? 256 : _placements.Max(p => p.Bounds.Bottom) + 1);

    private static bool TryParseHexColor(string? hex, out Color color)
    {
        color = default;
        if (string.IsNullOrEmpty(hex))
            return false;

        ReadOnlySpan<char> span = hex.AsSpan().Trim();
        if (span.Length > 0 && span[0] == '#')
            span = span[1..];

        if (span.Length == 6)
        {
            if (byte.TryParse(span[..2], NumberStyles.HexNumber, CultureInfo.InvariantCulture, out byte r) &&
                byte.TryParse(span.Slice(2, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out byte g) &&
                byte.TryParse(span.Slice(4, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out byte b))
            {
                color = Color.FromRgb(r, g, b);
                return true;
            }
            return false;
        }

        if (span.Length == 8)
        {
            if (byte.TryParse(span[..2], NumberStyles.HexNumber, CultureInfo.InvariantCulture, out byte a) &&
                byte.TryParse(span.Slice(2, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out byte r) &&
                byte.TryParse(span.Slice(4, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out byte g) &&
                byte.TryParse(span.Slice(6, 2), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out byte b))
            {
                color = Color.FromArgb(a, r, g, b);
                return true;
            }
            return false;
        }

        return false;
    }

    protected override void OnRender(DrawingContext dc)
    {
        base.OnRender(dc);
        dc.DrawRectangle(Brushes.Transparent, null, new Rect(RenderSize));
        Color background = (GetValue(KeyBackgroundProperty) as SolidColorBrush)?.Color ?? Color.FromRgb(35, 35, 35);
        Brush foreground = GetValue(KeyForegroundProperty) as Brush ?? Brushes.White;
        Brush accent = GetValue(KeyAccentProperty) as Brush ?? Brushes.DeepSkyBlue;
        var accentColor = (accent as SolidColorBrush)?.Color;
        if (!ReferenceEquals(accent, _lastAccentBrush) || _lastAccentColor != accentColor || _cachedAccentPen2 == null || _cachedAccentPen1 == null)
        {
            _lastAccentBrush = accent;
            _lastAccentColor = accentColor;
            _cachedAccentPen2 = new Pen(accent, 2);
            _cachedAccentPen1 = new Pen(accent, 1);
            if (accent.IsFrozen) { _cachedAccentPen2.Freeze(); _cachedAccentPen1.Freeze(); }
        }
        double dpi = VisualTreeHelper.GetDpi(this).PixelsPerDip;
        var textColor = (foreground as SolidColorBrush)?.Color;
        if (!ReferenceEquals(foreground, _lastTextForeground) || _lastTextForegroundColor != textColor || _lastTextDpi != dpi)
        {
            _lastTextForeground = foreground;
            _lastTextForegroundColor = textColor;
            _lastTextDpi = dpi;
            _cachedKeyTexts.Clear();
        }
        var selection = Selection;
        int selectionCount = selection.Count;
        var selectedKey = SelectedKey;
        bool useIndividual = UseIndividualColors;
        Color commonColor = background;
        if (!useIndividual && !TryParseHexColor(CommonColorHex, out commonColor))
            commonColor = background;

        int effectiveZones = ZoneCount is 3 or 4 ? ZoneCount : (_keys.Count == 3 ? 3 : 4);
        int hoveredZone = _isZoneLayout
            ? (_hoveredZone >= 0 ? _hoveredZone : (_hoveredPlacementIndex >= 0 ? LightingCellGeometry.ZoneOf(_hoveredPlacementIndex, effectiveZones) : -1))
            : -1;
        Span<LightingRgb> zoneAverages = stackalloc LightingRgb[effectiveZones];
        if (_hasLiveFrame && _isZoneLayout)
            LightingCellGeometry.AverageIntoZones(_liveFrame, zoneAverages);

        foreach (var placement in _placements)
        {
            LightingLedEditor? key = null;
            Color rgb;
            bool selected = false;

            if (_hasLiveFrame)
            {
                if (_isZoneLayout)
                {
                    int zoneIdx = LightingCellGeometry.ZoneOf(placement.Index, effectiveZones);
                    rgb = zoneIdx >= 0 && zoneIdx < zoneAverages.Length
                        ? zoneAverages[zoneIdx].ToMediaColor()
                        : Colors.Black;
                    if (zoneIdx >= 0 && _keysByIndex.TryGetValue(zoneIdx, out key))
                        selected = selectionCount > 0 ? selection.Contains(key) : ReferenceEquals(key, selectedKey);
                }
                else
                {
                    int liveCell = placement.Cell >= 0 ? placement.Cell : placement.Index;
                    rgb = liveCell is >= 0 and < LightingCellGeometry.CellCount
                        ? _liveFrame[liveCell].ToMediaColor()
                        : Colors.Black;
                    key = ResolveEditor(placement);
                    if (key != null)
                        selected = selectionCount > 0 ? selection.Contains(key) : ReferenceEquals(key, selectedKey);
                }
            }
            else if (_isZoneLayout)
            {
                int zoneIdx = LightingCellGeometry.ZoneOf(placement.Index, effectiveZones);
                if (zoneIdx < 0 || !_keysByIndex.TryGetValue(zoneIdx, out key))
                {
                    rgb = commonColor;
                }
                else
                {
                    rgb = useIndividual
                        ? (TryParseHexColor(key.ColorHex, out var parsed) ? parsed : background)
                        : commonColor;
                    selected = selectionCount > 0 ? selection.Contains(key) : ReferenceEquals(key, selectedKey);
                }
            }
            else if (UseCellPreviewLayout && _keys.Count == 0)
            {
                rgb = commonColor;
            }
            else
            {
                key = ResolveEditor(placement);
                if (key == null)
                {
                    if (!UseCellPreviewLayout) continue;
                    rgb = background;
                }
                else
                {
                    rgb = useIndividual
                        ? (TryParseHexColor(key.ColorHex, out var parsed) ? parsed : background)
                        : commonColor;
                    selected = selectionCount > 0 ? selection.Contains(key) : ReferenceEquals(key, selectedKey);
                }
            }

            bool isLit = rgb.R > 6 || rgb.G > 6 || rgb.B > 6;
            Color keyFill = isLit
                ? Color.FromRgb(
                    (byte)Math.Min(255, (background.R * 11 + rgb.R * 9) / 20),
                    (byte)Math.Min(255, (background.G * 11 + rgb.G * 9) / 20),
                    (byte)Math.Min(255, (background.B * 11 + rgb.B * 9) / 20))
                : background;

            bool isHovered = _isZoneLayout
                ? hoveredZone >= 0 && LightingCellGeometry.ZoneOf(placement.Index, effectiveZones) == hoveredZone
                : placement.Index == _hoveredPlacementIndex;

            if (isHovered)
            {
                keyFill = Color.FromRgb(
                    (byte)Math.Min(255, keyFill.R + 14),
                    (byte)Math.Min(255, keyFill.G + 14),
                    (byte)Math.Min(255, keyFill.B + 14));
            }

            Pen? borderPen = isHovered
                ? HoverKeyRimPen
                : isLit
                    ? GetRimPen(Color.FromArgb(145, rgb.R, rgb.G, rgb.B))
                    : UnlitKeyRimPen;

            dc.DrawRoundedRectangle(GetBrush(keyFill), borderPen, placement.Bounds, 4.5, 4.5);

            if (selected)
            {
                var selRect = placement.Bounds;
                selRect.Inflate(-0.5, -0.5);
                dc.DrawRoundedRectangle(null, _cachedAccentPen2, selRect, 4.0, 4.0);
            }

            if (placement.Bounds.Width > 10 && placement.Bounds.Height > 10)
            {
                dc.DrawLine(
                    TopBevelPen,
                    new Point(placement.Bounds.X + 4, placement.Bounds.Y + 1),
                    new Point(placement.Bounds.Right - 4, placement.Bounds.Y + 1));
            }

            if (TryDrawSpecialKeyGlyph(dc, placement, foreground))
                continue;

            if (!_cachedKeyTexts.TryGetValue(placement.Index, out var text))
            {
                double fontSize = placement.Bounds.Height < 26 || placement.Label.Contains('\n') || placement.Label.Length >= 5 ? 9 : 11;
                double maxTextWidth = Math.Max(1, placement.Bounds.Width - 4);
                text = new FormattedText(placement.Label, CultureInfo.CurrentUICulture, FlowDirection.LeftToRight, CachedTypeface,
                    fontSize, foreground, dpi)
                    { TextAlignment = TextAlignment.Center };
                if (text.Width > maxTextWidth && fontSize > 8)
                {
                    text = new FormattedText(placement.Label, CultureInfo.CurrentUICulture, FlowDirection.LeftToRight, CachedTypeface,
                        8.0, foreground, dpi)
                        { MaxTextWidth = maxTextWidth, Trimming = TextTrimming.CharacterEllipsis, TextAlignment = TextAlignment.Center };
                }
                else
                {
                    text.MaxTextWidth = maxTextWidth;
                    text.Trimming = TextTrimming.CharacterEllipsis;
                }
                _cachedKeyTexts[placement.Index] = text;
            }
            dc.DrawText(text, new Point(placement.Bounds.X + 2, placement.Bounds.Y + (placement.Bounds.Height - text.Height) / 2 - 1));
        }

        if (_selectionRectangle is Rect rectangle)
        {
            var bounds = new Rect(0.5, 0.5, Math.Max(0, RenderSize.Width - 1), Math.Max(0, RenderSize.Height - 1));
            var visibleRect = Rect.Intersect(rectangle, bounds);
            if (!visibleRect.IsEmpty)
                dc.DrawRectangle(SelectionOverlayBrush, _cachedAccentPen1, visibleRect);
        }
    }

    private bool TryDrawSpecialKeyGlyph(DrawingContext dc, KeyboardKeyPlacement placement, Brush foreground)
    {
        string key = KeyboardLayoutGeometry.NormalizeKeyName(placement.Name);
        switch (key)
        {
            case "PREDATORSENSE":
                DrawCenteredVectorGlyph(dc, placement.Bounds, PredatorKeyGeometry, foreground, strokeOnly: false, sizeFraction: 0.48);
                return true;
            case "VOLUMEDOWN":
                DrawCenteredVectorGlyph(dc, placement.Bounds, MediaPrevGeometry, foreground, strokeOnly: false, sizeFraction: 0.44);
                return true;
            case "VOLUMEUP":
                DrawCenteredVectorGlyph(dc, placement.Bounds, MediaPlayPauseGeometry, foreground, strokeOnly: false, sizeFraction: 0.44);
                return true;
            case "MUTE":
                DrawCenteredVectorGlyph(dc, placement.Bounds, MediaNextGeometry, foreground, strokeOnly: false, sizeFraction: 0.44);
                return true;
            case "POWER":
                DrawCenteredVectorGlyph(dc, placement.Bounds, PowerKeyGeometry, foreground, strokeOnly: true, sizeFraction: 0.42);
                return true;
            case "LEFTWINDOWS":
                DrawCenteredVectorGlyph(dc, placement.Bounds, WindowsKeyGeometry, foreground, strokeOnly: false, sizeFraction: 0.34);
                return true;
            case "OPTION":
                DrawCenteredVectorGlyph(dc, placement.Bounds, MenuKeyGeometry, foreground, strokeOnly: true, sizeFraction: 0.34);
                return true;
            case "RIGHTCONTROL":
                DrawCenteredVectorGlyph(dc, placement.Bounds, CopilotKeyGeometry, foreground, strokeOnly: false, sizeFraction: 0.38);
                return true;
            case "SPACE":
            {
                double lineW = Math.Clamp(placement.Bounds.Width * 0.36, 22, 84);
                double lineX = placement.Bounds.X + (placement.Bounds.Width - lineW) * 0.5;
                double lineY = placement.Bounds.Y + placement.Bounds.Height * 0.54;
                dc.DrawRoundedRectangle(foreground, null, new Rect(lineX, lineY, lineW, 1.5), 0.75, 0.75);
                return true;
            }
            default:
                return false;
        }
    }

    private void DrawCenteredVectorGlyph(
        DrawingContext dc,
        Rect keyBounds,
        Geometry geometry,
        Brush foreground,
        bool strokeOnly,
        double sizeFraction)
    {
        var bounds = geometry.Bounds;
        double targetSize = Math.Max(7, Math.Min(keyBounds.Width, keyBounds.Height) * sizeFraction);
        double scaleFactor = targetSize / Math.Max(1.0, Math.Max(bounds.Width, bounds.Height));
        double renderedW = bounds.Width * scaleFactor;
        double renderedH = bounds.Height * scaleFactor;
        double offsetX = keyBounds.X + (keyBounds.Width - renderedW) * 0.5 - bounds.Left * scaleFactor;
        double offsetY = keyBounds.Y + (keyBounds.Height - renderedH) * 0.5 - bounds.Top * scaleFactor;

        dc.PushTransform(new MatrixTransform(scaleFactor, 0, 0, scaleFactor, offsetX, offsetY));

        if (strokeOnly)
        {
            double thickness = 1.8 / Math.Max(0.25, scaleFactor);
            int keyMilli = (int)Math.Round(thickness * 1000);
            if (!_glyphPenCache.TryGetValue((foreground, keyMilli), out var pen))
            {
                if (_glyphPenCache.Count > 32) _glyphPenCache.Clear();
                pen = new Pen(foreground, thickness)
                {
                    StartLineCap = PenLineCap.Round,
                    EndLineCap = PenLineCap.Round,
                    LineJoin = PenLineJoin.Round
                };
                if (pen.CanFreeze) pen.Freeze();
                _glyphPenCache[(foreground, keyMilli)] = pen;
            }
            dc.DrawGeometry(null, pen, geometry);
        }
        else
        {
            dc.DrawGeometry(foreground, null, geometry);
        }

        dc.Pop();
    }

    /// <summary>
    /// Forwards pointer presses on the enclosing deck container padding to this layout
    /// so lasso selection and drag-painting work seamlessly when started from the edges.
    /// </summary>
    public void AttachDeckSurface(UIElement deckSurface)
    {
        ArgumentNullException.ThrowIfNull(deckSurface);
        deckSurface.MouseLeftButtonDown += (_, e) =>
        {
            if (!e.Handled)
                OnMouseLeftButtonDown(e);
        };
        deckSurface.MouseRightButtonDown += (_, e) =>
        {
            if (!e.Handled)
                OnMouseRightButtonDown(e);
        };
    }

    protected override void OnMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonDown(e);
        var point = e.GetPosition(this);
        Focus();

        if (IsEyedropperActive)
        {
            var hitEyedropper = _placements.FirstOrDefault(p => p.Bounds.Contains(point));
            if (hitEyedropper != null)
            {
                var picked = GetDisplayedColor(hitEyedropper.Index);
                SetCurrentValue(IsEyedropperActiveProperty, false);
                KeyColorPicked?.Invoke(this, picked);
                e.Handled = true;
                return;
            }
        }

        if (!IsInteractive)
        {
            e.Handled = true;
            return;
        }

        if (IsPaintMode || IsEraseMode)
        {
            bool erase = IsEraseMode;
            _paintErase = erase;
            CaptureMouse();
            StrokeStarted?.Invoke();
            PaintKeyAt(point, erase);
            e.Handled = true;
            return;
        }

        var hit = _placements.FirstOrDefault(p => p.Bounds.Contains(point));
        bool control = Keyboard.Modifiers.HasFlag(ModifierKeys.Control);
        bool shift = Keyboard.Modifiers.HasFlag(ModifierKeys.Shift);
        _selectionBeforeDrag = Selection.ToArray();
        _additiveDrag = control || shift;
        _dragStart = point;
        CaptureMouse();
        if (hit != null)
        {
            int targetIndex = ResolveEditorIndexForPlacement(hit);
            SelectKeyByIndex(targetIndex, control, shift);
        }
        else if (_isZoneLayout && ResolveZoneAtPoint(point) is >= 0 and int hitZone)
        {
            SelectKeyByIndex(hitZone, control, shift);
        }
        else if (!_additiveDrag)
        {
            Selection.Clear();
            SetCurrentValue(SelectedKeyProperty, null);
        }
        InvalidateVisual();
        e.Handled = true;
    }

    protected override void OnMouseRightButtonDown(MouseButtonEventArgs e)
    {
        base.OnMouseRightButtonDown(e);
        if (!IsPaintMode) return;
        Focus();
        _paintErase = true;
        CaptureMouse();
        StrokeStarted?.Invoke();
        PaintKeyAt(e.GetPosition(this), erase: true);
        e.Handled = true;
    }

    private int ResolveZoneAtPoint(Point point)
    {
        if (!_isZoneLayout) return -1;
        int effectiveZones = ZoneCount is 3 or 4 ? ZoneCount : (_keys.Count == 3 ? 3 : 4);
        var hit = _placements.FirstOrDefault(p => p.Bounds.Contains(point));
        if (hit != null)
            return LightingCellGeometry.ZoneOf(hit.Index, effectiveZones);

        KeyboardKeyPlacement? nearest = null;
        double bestDistSq = double.MaxValue;
        foreach (var p in _placements)
        {
            double cx = Math.Clamp(point.X, p.Bounds.Left, p.Bounds.Right);
            double cy = Math.Clamp(point.Y, p.Bounds.Top, p.Bounds.Bottom);
            double dx = point.X - cx;
            double dy = point.Y - cy;
            double dSq = dx * dx + dy * dy;
            if (dSq < bestDistSq)
            {
                bestDistSq = dSq;
                nearest = p;
            }
        }
        if (nearest != null && bestDistSq <= 400)
            return LightingCellGeometry.ZoneOf(nearest.Index, effectiveZones);

        for (int z = 0; z < _zoneBounds.Length; z++)
        {
            if (!_zoneBounds[z].IsEmpty && _zoneBounds[z].Contains(point))
                return z;
        }
        return -1;
    }

    private LightingLedEditor? ResolveEditor(KeyboardKeyPlacement placement)
    {
        if (_keysByIndex.TryGetValue(placement.Index, out var direct))
            return direct;
        int cell = placement.Cell >= 0 ? placement.Cell : placement.Index;
        return _editorsByCell.TryGetValue(cell, out var mapped) ? mapped : null;
    }

    private int ResolveEditorIndexForPlacement(KeyboardKeyPlacement placement)
    {
        if (!_isZoneLayout) return ResolveEditor(placement)?.Index ?? placement.Index;
        int effectiveZones = ZoneCount is 3 or 4 ? ZoneCount : (_keys.Count == 3 ? 3 : 4);
        int zone = LightingCellGeometry.ZoneOf(placement.Index, effectiveZones);
        return zone >= 0 ? zone : 0;
    }

    private int ResolveEditorIndexForPlacement(int placementIndex)
    {
        if (!_isZoneLayout) return placementIndex;
        int effectiveZones = ZoneCount is 3 or 4 ? ZoneCount : (_keys.Count == 3 ? 3 : 4);
        int zone = LightingCellGeometry.ZoneOf(placementIndex, effectiveZones);
        return zone >= 0 ? zone : 0;
    }

    internal LightingLedEditor? PaintKeyAt(Point point, bool erase)
    {
        var hit = _placements.FirstOrDefault(p => p.Bounds.Contains(point));
        int editorIndex;
        if (hit != null)
        {
            editorIndex = ResolveEditorIndexForPlacement(hit);
        }
        else if (_isZoneLayout && ResolveZoneAtPoint(point) is >= 0 and int hitZone)
        {
            int effectiveZones = ZoneCount is 3 or 4 ? ZoneCount : (_keys.Count == 3 ? 3 : 4);
            hit = _placements.FirstOrDefault(p => LightingCellGeometry.ZoneOf(p.Index, effectiveZones) == hitZone);
            if (hit == null) return null;
            editorIndex = hitZone;
        }
        else
        {
            return null;
        }
        var editor = _keys.FirstOrDefault(k => k.Index == editorIndex);
        if (editor == null)
        {
            if (UseCellPreviewLayout && _keys.Count == 0)
            {
                KeyPainted?.Invoke(hit.Index, hit.Name, erase);
                AutomationProperties.SetName(this, "Keyboard: " + hit.Name);
                InvalidateVisual();
            }
            return null;
        }

        string targetColor = erase ? "#000000" : ResolvePaintColorHex();
        if (!UseIndividualColors)
        {
            foreach (var item in _keys) item.ColorHex = CommonColorHex;
            SetCurrentValue(UseIndividualColorsProperty, true);
        }

        if (_isZoneLayout && Selection.Count > 1 && Selection.Contains(editor))
        {
            int effectiveZones = ZoneCount is 3 or 4 ? ZoneCount : (_keys.Count == 3 ? 3 : 4);
            foreach (var selZone in Selection.ToArray())
            {
                var rep = _placements.FirstOrDefault(p => LightingCellGeometry.ZoneOf(p.Index, effectiveZones) == selZone.Index);
                KeyPainted?.Invoke(rep?.Index ?? hit.Index, rep?.Name ?? selZone.Name, erase);
                if (!string.Equals(selZone.ColorHex, targetColor, StringComparison.OrdinalIgnoreCase))
                    selZone.ColorHex = targetColor;
            }
        }
        else
        {
            KeyPainted?.Invoke(hit.Index, hit.Name, erase);
            if (!string.Equals(editor.ColorHex, targetColor, StringComparison.OrdinalIgnoreCase))
                editor.ColorHex = targetColor;
        }

        SetCurrentValue(SelectedKeyProperty, editor);
        AutomationProperties.SetName(this, "Keyboard: " + hit.Name);
        InvalidateVisual();
        return editor;
    }

    private string ResolvePaintColorHex()
    {
        if (!string.IsNullOrWhiteSpace(PaintColorHex)) return PaintColorHex;
        if (!string.IsNullOrWhiteSpace(SelectedKey?.ColorHex)) return SelectedKey.ColorHex;
        return string.IsNullOrWhiteSpace(CommonColorHex) ? "#00E5FF" : CommonColorHex;
    }

    internal void UpdateHover(Point point)
    {
        if (!IsInteractive && !IsEyedropperActive)
        {
            if (_hoveredPlacementIndex != -1 || _hoveredZone != -1)
            {
                _hoveredPlacementIndex = -1;
                _hoveredZone = -1;
                InvalidateVisual();
            }
            return;
        }

        var hovered = _placements.FirstOrDefault(p => p.Bounds.Contains(point));
        int newHover = hovered?.Index ?? -1;
        int newHoverZone = _isZoneLayout ? ResolveZoneAtPoint(point) : -1;
        if (newHover != _hoveredPlacementIndex || newHoverZone != _hoveredZone)
        {
            _hoveredPlacementIndex = newHover;
            _hoveredZone = newHoverZone;
            InvalidateVisual();
        }
    }

    internal void SelectKeyByIndex(int index, bool control = false, bool shift = false)
    {
        if (_isZoneLayout)
        {
            if (_keysByIndex.TryGetValue(index, out var zoneEditor))
            {
                if (control || shift)
                {
                    if (Selection.Contains(zoneEditor)) Selection.Remove(zoneEditor);
                    else Selection.Add(zoneEditor);
                    SetCurrentValue(SelectedKeyProperty, Selection.LastOrDefault());
                }
                else
                {
                    Selection.Clear();
                    Selection.Add(zoneEditor);
                    SetCurrentValue(SelectedKeyProperty, zoneEditor);
                }
                AutomationProperties.SetName(this, "Keyboard: " + zoneEditor.Name);
                InvalidateVisual();
            }
            return;
        }

        var hit = _placements.FirstOrDefault(p => p.Index == index || ResolveEditor(p)?.Index == index);
        if (hit == null) return;

        if (shift && _anchor.HasValue)
        {
            var ordered = _placements.OrderBy(p => p.Bounds.Y).ThenBy(p => p.Bounds.X).ToArray();
            int start = Array.FindIndex(ordered, p => p.Index == _anchor);
            int end = Array.FindIndex(ordered, p => p.Index == hit.Index);
            if (start < 0) start = end;
            if (!control) Selection.Clear();
            foreach (var key in ordered.Skip(Math.Min(start, end)).Take(Math.Abs(end - start) + 1)) AddSelection(key);
            SetPrimary(hit);
        }
        else if (control)
        {
            if (_keysByIndex.TryGetValue(hit.Index, out var editor))
            {
                if (Selection.Contains(editor)) Selection.Remove(editor); else Selection.Add(editor);
                SetCurrentValue(SelectedKeyProperty, Selection.LastOrDefault());
                _anchor = hit.Index;
            }
        }
        else { Select(hit); _anchor = hit.Index; }
        InvalidateVisual();
    }

    private void Select(KeyboardKeyPlacement key)
    {
        Selection.Clear();
        AddSelection(key);
        SetPrimary(key);
    }

    private void AddSelection(KeyboardKeyPlacement key)
    {
        var editor = ResolveEditor(key);
        if (editor != null && !Selection.Contains(editor))
            Selection.Add(editor);
    }

    private void SetPrimary(KeyboardKeyPlacement key)
    {
        if (!UseIndividualColors)
        {
            foreach (var editor in _keys) editor.ColorHex = CommonColorHex;
            SetCurrentValue(UseIndividualColorsProperty, true);
        }
        if (ResolveEditor(key) is { } found)
            SetCurrentValue(SelectedKeyProperty, found);
        AutomationProperties.SetName(this, "Keyboard: " + key.Name);
        InvalidateVisual();
    }

    protected override void OnKeyDown(KeyEventArgs e)
    {
        base.OnKeyDown(e);
        if (!IsInteractive || e.Key is not (Key.Left or Key.Right or Key.Up or Key.Down) || _placements.Count == 0 || _isZoneLayout) return;
        var ordered = _placements.OrderBy(p => p.Bounds.Y).ThenBy(p => p.Bounds.X).ToArray();
        var current = ordered.FirstOrDefault(p => p.Index == SelectedKey?.Index);
        if (current == null) { Select(ordered[0]); e.Handled = true; return; }
        static Point Center(Rect r) => new(r.X + r.Width / 2, r.Y + r.Height / 2);
        bool vertical = e.Key is Key.Up or Key.Down;
        int sign = e.Key is Key.Left or Key.Up ? -1 : 1;
        var next = ordered.Select(p => (Key: p, Delta: Center(p.Bounds) - Center(current.Bounds)))
            .Where(p => (vertical ? p.Delta.Y : p.Delta.X) * sign > 1)
            .OrderBy(p => (vertical ? Math.Abs(p.Delta.X) * 4 + Math.Abs(p.Delta.Y) : Math.Abs(p.Delta.Y) * 4 + Math.Abs(p.Delta.X)))
            .FirstOrDefault();
        if (next.Key != null)
        {
            if (Keyboard.Modifiers.HasFlag(ModifierKeys.Shift)) { AddSelection(current); AddSelection(next.Key); SetPrimary(next.Key); }
            else Select(next.Key);
        }
        e.Handled = true;
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        base.OnMouseMove(e);
        var point = e.GetPosition(this);
        UpdateHover(point);
        if ((IsPaintMode || IsEraseMode || _paintErase == true) && _paintErase is bool erase)
        {
            bool pressed = erase
                ? (e.RightButton == MouseButtonState.Pressed || (IsEraseMode && e.LeftButton == MouseButtonState.Pressed))
                : e.LeftButton == MouseButtonState.Pressed;
            if (pressed)
            {
                PaintKeyAt(point, erase);
                return;
            }
            _paintErase = null;
            ReleaseMouseCapture();
            return;
        }
        if (_dragStart is Point start && e.LeftButton == MouseButtonState.Pressed)
        {
            if (!_dragging && (point - start).Length < 5) return;
            _dragging = true;
            _selectionRectangle = new Rect(start, point);
            SelectKeysInRectangle(_selectionRectangle.Value, _additiveDrag ? _selectionBeforeDrag : Array.Empty<LightingLedEditor>());
            InvalidateVisual();
            return;
        }
    }

    internal void SelectKeysInRectangle(Rect rectangle, IReadOnlyList<LightingLedEditor> previous)
    {
        Selection.Clear();
        foreach (var key in previous) if (_keys.Contains(key)) Selection.Add(key);
        if (_isZoneLayout)
        {
            int effectiveZones = ZoneCount is 3 or 4 ? ZoneCount : (_keys.Count == 3 ? 3 : 4);
            foreach (var placement in _placements.Where(p => rectangle.IntersectsWith(p.Bounds)))
            {
                int z = LightingCellGeometry.ZoneOf(placement.Index, effectiveZones);
                if (z >= 0 && _keysByIndex.TryGetValue(z, out var zoneEditor) && !Selection.Contains(zoneEditor))
                {
                    Selection.Add(zoneEditor);
                    SetCurrentValue(SelectedKeyProperty, zoneEditor);
                }
            }
            InvalidateVisual();
            return;
        }

        KeyboardKeyPlacement? last = null;
        foreach (var key in _placements.Where(p => rectangle.IntersectsWith(p.Bounds)))
        { AddSelection(key); last = key; }
        if (last != null) SetPrimary(last); else SetCurrentValue(SelectedKeyProperty, Selection.LastOrDefault());
        InvalidateVisual();
    }

    protected override void OnMouseLeftButtonUp(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonUp(e);
        if (_paintErase == false || (IsEraseMode && _paintErase == true && e.LeftButton == MouseButtonState.Released))
        {
            _paintErase = null;
            ReleaseMouseCapture();
            e.Handled = true;
            return;
        }
        if (_dragStart == null) return;
        _dragStart = null; _dragging = false; _selectionRectangle = null;
        ReleaseMouseCapture(); InvalidateVisual(); e.Handled = true;
    }

    protected override void OnMouseRightButtonUp(MouseButtonEventArgs e)
    {
        base.OnMouseRightButtonUp(e);
        if (_paintErase != true) return;
        _paintErase = null;
        ReleaseMouseCapture();
        e.Handled = true;
    }

    protected override void OnMouseLeave(MouseEventArgs e)
    {
        base.OnMouseLeave(e);
        if (_hoveredPlacementIndex != -1 || _hoveredZone != -1)
        {
            _hoveredPlacementIndex = -1;
            _hoveredZone = -1;
            InvalidateVisual();
        }
    }

    protected override void OnLostMouseCapture(MouseEventArgs e)
    {
        base.OnLostMouseCapture(e);
        _paintErase = null;
        _dragStart = null; _dragging = false; _selectionRectangle = null; InvalidateVisual();
    }
}

public sealed class HexRgbColorConverter : IValueConverter
{
    public object Convert(object value, Type targetType, object parameter, CultureInfo culture)
    {
        try { return (Color)ColorConverter.ConvertFromString(value as string ?? "#000000"); }
        catch { return Colors.Black; }
    }
    public object ConvertBack(object value, Type targetType, object parameter, CultureInfo culture) =>
        value is Color c ? $"#{c.R:X2}{c.G:X2}{c.B:X2}" : Binding.DoNothing;
}
