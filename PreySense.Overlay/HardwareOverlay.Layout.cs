using PreySense.Core.Configuration;
using PreySense.Core.Services;
using System.Drawing;

namespace PreySense.Overlay;

public partial class HardwareOverlay
{
    private OverlayLayoutMetrics? _pendingPaintLayout;
    private (string Value, string Unit)[] _cachedCellTexts = [];
    private float[] _cachedCellValueWidths = [];
    private float[] _cachedCellUnitOffsets = [];
    private readonly Dictionary<string, int> _metricWidthFloors = new(StringComparer.Ordinal);
    private float _widthFloorScale;
    private char _templateDigit;
    private int _fpsWidthFloor;

    private float GetScale() => BaseScale * (_scalePercent / 100f);

    private List<int> GetActiveSlotIndices()
    {
        var active = new List<int>(_columnCpu.Length);
        for (int i = 0; i < _columnCpu.Length; i++)
        {
            if (ResolveSlotMetric(i).Metric != "None") active.Add(i);
        }
        return active;
    }

    private int GetSlotsPerRow(int activeCount)
    {
        if (activeCount <= 0) return 1;
        return _orientation == OverlayOrientation.Horizontal && _columns <= 1
            ? activeCount
            : Math.Clamp(_columns, 1, OverlayConfig.MaxMetricSlots);
    }

    private readonly record struct GridCell(int Slot, int Row, int Col);

    private readonly record struct OverlayLayoutMetrics(
        int PadY, int InnerPadY, int EntryGap, int[] RowOffsets, int[] ValueWidths,
        bool ShowFps, bool ShowHeaders, bool ShowLabels, bool VerticalLayout,
        bool SeparateFpsColumn,
        List<GridCell> Cells,
        int[] ColWidths,
        int SlotsPerRow, int RowCount, int LeftX, int ColumnsStartX,
        int DeviceHeaderHeight, int MetricsOriginY,
        Rectangle FpsPanelRect,
        Rectangle TextPanelRect, List<Rectangle> TextPanelRects, int Width, int Height)
    {
        public bool SeparateFpsPanel => SeparateFpsColumn && FpsPanelRect.Width > 0 && FpsPanelRect.Height > 0;
    }

    private (string Metric, bool IsGpu) ResolveSlotMetric(int slot)
    {
        string cpu = _columnCpu[slot];
        if (!string.IsNullOrEmpty(cpu) && cpu != "None")
            return (cpu, false);
        string gpu = _columnGpu[slot];
        return (!string.IsNullOrEmpty(gpu) && gpu != "None") ? (gpu, true) : ("None", false);
    }

    private static (string Value, string Unit)? MetricWidthTemplate(string metric) => metric switch
    {
        "Usage" => ("000", "%"),
        "Temperature" => ("000", TemperatureDisplay.Current.Unit),
        "Clock" or "Effective Clock" => ("0000", "MHz"),
        "Memory Speed" => ("00000", "MHz"),
        "Voltage" => ("0.000", "v"),
        "Power" or "Power Limit" => ("000.0", "W"),
        "Memory" => ("00.0", "GB"),
        "Fan Speed" => ("0000", "RPM"),
        _ => null
    };

    private char FindWidestDigit(Graphics graphics, Font font)
    {
        char widest = '0';
        float width = 0;
        for (char digit = '0'; digit <= '9'; digit++)
        {
            float candidate = MeasureCachedTextWidth(graphics, digit.ToString(), font);
            if (candidate > width)
            {
                widest = digit;
                width = candidate;
            }
        }
        return widest;
    }

    private int MetricWidthFloor(Graphics graphics, string metric)
    {
        if (_metricWidthFloors.TryGetValue(metric, out int width))
            return width;
        if (MetricWidthTemplate(metric) is not { } template)
            return 0;

        width = (int)Math.Ceiling(MeasureMetricWidth(graphics, (template.Value.Replace('0', _templateDigit), template.Unit), out _));
        _metricWidthFloors[metric] = width;
        return width;
    }

    private OverlayLayoutMetrics ComputeOverlayLayout(float sc)
    {
        int padX = S(sc, BasePadX);
        int padY = S(sc, BasePadY);
        int lineH = S(sc, BaseLineHeight);
        EnsureFonts(sc);
        int innerPadX = S(sc, BaseInnerPadX);
        int innerPadY = S(sc, BaseInnerPadY);
        int innerH = lineH;

        bool showFps = ShouldShowFps();
        bool verticalLayout = _orientation == OverlayOrientation.Vertical;
        int labelColW = 0;
        int entryGap = S(sc, Math.Clamp(_entryGapPixels, 0, 24));
        // Entry gap follows orientation: horizontal between columns, vertical between rows.
        int bandGap = verticalLayout ? entryGap : S(sc, 2);
        var active = GetActiveSlotIndices();

        bool useExplicitGrid = active.Count > 0
            && _slotRows.Length == _columnCpu.Length
            && _slotCols.Length == _columnCpu.Length;
        if (useExplicitGrid)
        {
            for (int i = 0; i < active.Count; i++)
            {
                int s = active[i];
                if (!_slotRows[s].HasValue || !_slotCols[s].HasValue)
                {
                    useExplicitGrid = false;
                    break;
                }
            }
        }

        int slotsPerRow = GetSlotsPerRow(active.Count);
        var cells = new List<GridCell>(active.Count);
        int maxRow = 0;
        int maxCol = 0;
        for (int pos = 0; pos < active.Count; pos++)
        {
            int slot = active[pos];
            int r = useExplicitGrid ? Math.Max(0, _slotRows[slot]!.Value) : pos / slotsPerRow;
            int c = useExplicitGrid ? Math.Max(0, _slotCols[slot]!.Value) : pos % slotsPerRow;
            cells.Add(new(slot, r, c));
            if (r > maxRow) maxRow = r;
            if (c > maxCol) maxCol = c;
        }

        int rowCount = active.Count == 0 ? 0 : maxRow + 1;
        int gridCols = active.Count == 0 ? 0 : maxCol + 1;
        if (useExplicitGrid) slotsPerRow = Math.Max(1, gridCols);
        int fpsColW = 0;
        int fpsContentH = 0;
        if (showFps)
        {
            EnsureFpsGlyphs(_fpsBold!, sc);
            RectangleF glyphBounds = _cachedFpsBounds;
            fpsColW = (int)Math.Ceiling(glyphBounds.Width);
            fpsContentH = (int)Math.Ceiling(glyphBounds.Height) + 2 * (padY + innerPadY);
        }
        int rowPanelH = padY * 2 + innerH;
        // Headers = CPU/GPU device names; labels = metric short names (optional in vertical).
        // Gap is orientation-axis only: vertical between header/rows, horizontal between columns.
        bool showMetricLabels = verticalLayout && _showLabels;
        int crossGap = S(sc, 6); // fixed spacing on the non-Gap axis
        int deviceHeaderH = verticalLayout && _showHeaders && cells.Count > 0 ? rowPanelH + bandGap : 0;
        int graphRowHeight = S(sc, GraphHeight) + entryGap;
        var rowHasGraph = new bool[rowCount];
        if (verticalLayout)
        {
            for (int i = 0; i < cells.Count; i++)
            {
                if (HasGraph(cells[i])) rowHasGraph[cells[i].Row] = true;
            }
        }
        var rowOffsets = new int[rowCount];
        int textPanelH = deviceHeaderH;
        for (int r = 0; r < rowCount; r++)
        {
            rowOffsets[r] = textPanelH;
            textPanelH += rowPanelH + (rowHasGraph[r] ? graphRowHeight : 0);
            if (r < rowCount - 1) textPanelH += bandGap;
        }

        int[] colWidths = new int[gridCols];
        int[] valueWidths = new int[gridCols];
        // Horizontal: Gap spaces columns. Vertical: Gap spaces rows; columns use a fixed cross gap.
        int cellGap = verticalLayout ? crossGap : entryGap;

        if (_cachedCellTexts.Length < cells.Count)
        {
            _cachedCellTexts = new (string Value, string Unit)[cells.Count];
            _cachedCellValueWidths = new float[cells.Count];
            _cachedCellUnitOffsets = new float[cells.Count];
        }

        int padsX = padX + innerPadX;
        lock (MeasureLock)
        {
            Graphics graphics = GetMeasureGraphics();
            if (_widthFloorScale != sc)
            {
                _widthFloorScale = sc;
                _metricWidthFloors.Clear();
                _templateDigit = FindWidestDigit(graphics, _font!);
                _fpsWidthFloor = (int)Math.Ceiling(MeasureCachedTextWidth(graphics, new string(FindWidestDigit(graphics, _fpsBold!), 3), _fpsBold!));
            }
            if (showFps)
                fpsColW = Math.Max(fpsColW, _fpsWidthFloor) + S(sc, 8);

            int DeviceWidth(string device) => (int)Math.Ceiling(MeasureCachedTextWidth(graphics, device, _font!));
            int deviceWidth = _showHeaders ? Math.Max(DeviceWidth("CPU"), DeviceWidth("GPU")) : 0;
            if (_showHeaders && !verticalLayout && cells.Count > 0)
                labelColW = deviceWidth;

            for (int i = 0; i < cells.Count; i++)
            {
                var cell = cells[i];
                var (metric, isGpu) = ResolveSlotMetric(cell.Slot);
                if (showMetricLabels)
                {
                    string label = DescriptiveLabel(metric, isGpu);
                    int labelWidth = (int)Math.Ceiling(MeasureCachedTextWidth(graphics, label, _font!));
                    labelColW = Math.Max(labelColW, labelWidth);
                }

                var metricText = GetMetricText(metric, isGpu);
                float totalWidth = MeasureMetricWidth(graphics, metricText, out float unitOffset);
                _cachedCellTexts[i] = metricText;
                _cachedCellValueWidths[i] = totalWidth;
                _cachedCellUnitOffsets[i] = unitOffset;
                int valueWidth = Math.Max(MetricWidthFloor(graphics, metric), (int)Math.Ceiling(totalWidth));
                int contentWidth = Math.Max(valueWidth, verticalLayout && _showHeaders ? deviceWidth : 0);
                valueWidths[cell.Col] = Math.Max(valueWidths[cell.Col], contentWidth);
            }
        }

        var inlineGraphColumns = new bool[gridCols];
        if (!verticalLayout)
        {
            for (int i = 0; i < cells.Count; i++)
            {
                if (HasGraph(cells[i])) inlineGraphColumns[cells[i].Col] = true;
            }
        }

        int panelGap = Math.Max(bandGap, S(sc, 4));
        // Vertical: FPS is its own top row. Horizontal: FPS is a left column.
        bool fpsAsRows = verticalLayout && showFps;
        bool separateFpsColumn = showFps && !fpsAsRows;
        int fpsPanelWidth = fpsColW + 2 * padsX;
        int metricsOriginX = separateFpsColumn && rowCount > 0 ? fpsPanelWidth + panelGap : 0;

        int leftX;
        int columnsStartX;
        int metricsContentW;
        if (verticalLayout)
        {
            // Per-metric chips: label panel + one panel per value column, with fixed cross-gaps.
            int labelPanelW = labelColW > 0 ? labelColW + 2 * padsX : 0;
            int x = metricsOriginX;
            leftX = labelPanelW > 0 ? x + padsX : x + padsX;
            if (labelPanelW > 0) x += labelPanelW + crossGap;
            columnsStartX = x + padsX;
            for (int c = 0; c < gridCols; c++)
            {
                colWidths[c] = valueWidths[c] + 2 * padsX + (c < gridCols - 1 ? crossGap : 0);
            }
            metricsContentW = (labelPanelW > 0 ? labelPanelW + crossGap : 0);
            for (int c = 0; c < gridCols; c++)
                metricsContentW += valueWidths[c] + 2 * padsX + (c < gridCols - 1 ? crossGap : 0);
        }
        else
        {
            if (labelColW > 0) labelColW += entryGap;
            int totalColsWidth = 0;
            for (int c = 0; c < gridCols; c++)
            {
                colWidths[c] = valueWidths[c] + (c < gridCols - 1 && valueWidths[c] > 0 ? cellGap : 0)
                    + (inlineGraphColumns[c] ? S(sc, GraphWidth) + entryGap : 0);
                totalColsWidth += colWidths[c];
            }
            leftX = metricsOriginX + padsX;
            columnsStartX = leftX + labelColW;
            metricsContentW = (columnsStartX - metricsOriginX) + totalColsWidth + padsX;
        }

        int fpsRowH = Math.Max(rowPanelH, fpsContentH);
        int fpsColumnHeight = showFps && !fpsAsRows ? Math.Max(textPanelH, fpsContentH) : textPanelH;
        int metricsOffsetY = (fpsColumnHeight - textPanelH) / 2;
        int fpsBlockH = fpsAsRows && rowCount > 0 ? fpsRowH + bandGap : 0;

        if (rowCount == 0) metricsContentW = 0;
        if (fpsAsRows)
            metricsContentW = Math.Max(metricsContentW, fpsPanelWidth);
        int textPanelW = metricsOriginX + metricsContentW;
        int metricsTop = fpsBlockH + metricsOffsetY;
        var textPanelRect = new Rectangle(metricsOriginX, metricsTop, metricsContentW, textPanelH);

        var fpsPanelRect = Rectangle.Empty;
        if (fpsAsRows)
        {
            fpsPanelRect = new Rectangle(0, 0, textPanelW, fpsRowH);
        }
        else if (showFps)
        {
            fpsPanelRect = new Rectangle(0, 0, fpsPanelWidth, fpsColumnHeight);
        }

        var textPanelRects = new List<Rectangle>();
        if (verticalLayout)
        {
            int labelPanelW = labelColW > 0 ? labelColW + 2 * padsX : 0;
            // One header chip per device column, centered over values.
            if (deviceHeaderH > 0)
            {
                int hx = metricsOriginX + (labelPanelW > 0 ? labelPanelW + crossGap : 0);
                for (int c = 0; c < gridCols; c++)
                {
                    int panelW = valueWidths[c] + 2 * padsX;
                    textPanelRects.Add(new Rectangle(hx, metricsTop, panelW, rowPanelH));
                    hx += panelW + crossGap;
                }
            }
            // Label chips (one per metric row) + one chip per metric value.
            for (int r = 0; r < rowCount; r++)
            {
                int rowY = metricsTop + rowOffsets[r];
                if (labelPanelW > 0)
                    textPanelRects.Add(new Rectangle(metricsOriginX, rowY, labelPanelW, rowPanelH));
                int mx = metricsOriginX + (labelPanelW > 0 ? labelPanelW + crossGap : 0);
                for (int c = 0; c < gridCols; c++)
                {
                    bool colHasMetric = cells.Exists(cell => cell.Row == r && cell.Col == c);
                    int panelW = valueWidths[c] + 2 * padsX;
                    if (colHasMetric)
                        textPanelRects.Add(new Rectangle(mx, rowY, panelW, rowPanelH));
                    mx += panelW + crossGap;
                }
            }
        }
        else
        {
            if (deviceHeaderH > 0)
                textPanelRects.Add(new Rectangle(metricsOriginX, metricsTop, metricsContentW, rowPanelH));
            for (int r = 0; r < rowCount; r++)
                textPanelRects.Add(new Rectangle(metricsOriginX, metricsTop + rowOffsets[r], metricsContentW,
                    rowPanelH + (rowHasGraph[r] ? graphRowHeight : 0)));
        }

        int totalW = Math.Max(1, Math.Max(textPanelW, fpsPanelRect.Right));
        int totalH = Math.Max(1, Math.Max(metricsTop + textPanelH, fpsPanelRect.Bottom));

        return new(padY, innerPadY, entryGap, rowOffsets, valueWidths,
            showFps, _showHeaders, showMetricLabels, verticalLayout, showFps, cells,
            colWidths, slotsPerRow, rowCount, leftX, columnsStartX, deviceHeaderH, metricsTop,
            fpsPanelRect, textPanelRect, textPanelRects, totalW, totalH);
    }

    public Size CalculateOverlaySize(int scalePercent)
    {
        float sc = BaseScale * (scalePercent / 100f);
        lock (_telemetryLock)
        {
            var layout = ComputeOverlayLayout(sc);
            return new Size(layout.Width, layout.Height);
        }
    }

    private static int ClampToDisplay(int position, int start, int end, int overlayLength)
    {
        const int margin = 5;
        int minimum = start + margin;
        // An oversized overlay cannot fit; keep its leading edge reachable instead of throwing.
        return Math.Clamp(position, minimum, Math.Max(minimum, end - overlayLength - margin));
    }

    private static int S(float sc, int v) => (int)(v * sc);
    private static string FmtTemp(double? t) => TemperatureDisplay.Current.FormatReading(t, allowZero: false);
    private static string FmtPow(double? p) => TelemetryText.Format(p, "W", 1);

    private static string FormatFan(int? fan)
    {
        if (fan is null || fan < 0) return "—";
        return fan.Value.ToString();
    }
}
