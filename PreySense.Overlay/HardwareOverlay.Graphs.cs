using System.Drawing;
using System.Drawing.Drawing2D;
using PreySense.Core.Configuration;

namespace PreySense.Overlay;

public partial class HardwareOverlay
{
    private const int GraphWidth = 64;
    private const int GraphHeight = 18;
    private const int InlineGraphHeight = 9;
    private const int GraphSampleCount = 60;

    private (string Metric, bool Gpu)?[] _graphKeys = [];
    private Dictionary<(string Metric, bool Gpu), Queue<float>> _graphHistories = new();
    private readonly GraphicsPath _graphBorderPath = new();
    private readonly GraphicsPath _graphOutlinePath = new();
    private readonly GraphicsPath _graphAreaPath = new();
    private Pen? _cpuGraphPen;
    private Pen? _gpuGraphPen;
    private Pen? _gpuGraphDashedPen;
    private SolidBrush? _cpuGraphFillBrush;
    private SolidBrush? _gpuGraphFillBrush;
    private float _graphPenScale;
    private Color _cachedCpuGraphColor;
    private Color _cachedGpuGraphColor;

    private void DisposeGraphResources()
    {
        _graphBorderPath.Dispose();
        _graphOutlinePath.Dispose();
        _graphAreaPath.Dispose();
        _cpuGraphPen?.Dispose(); _cpuGraphPen = null;
        _gpuGraphPen?.Dispose(); _gpuGraphPen = null;
        _gpuGraphDashedPen?.Dispose(); _gpuGraphDashedPen = null;
        _cpuGraphFillBrush?.Dispose(); _cpuGraphFillBrush = null;
        _gpuGraphFillBrush?.Dispose(); _gpuGraphFillBrush = null;
    }

    private void EnsureGraphBrushesAndPens(float scale)
    {
        float penWidth = Math.Max(1, scale * 0.75f);
        Color cpuColor = _cpuGraphBrush.Color;
        Color gpuColor = _gpuGraphBrush.Color;

        if (penWidth != _graphPenScale || _cpuGraphPen == null || cpuColor != _cachedCpuGraphColor)
        {
            _cpuGraphPen?.Dispose();
            _cpuGraphPen = new Pen(cpuColor, penWidth);
            _cpuGraphFillBrush?.Dispose();
            _cpuGraphFillBrush = new SolidBrush(Color.FromArgb(cpuColor.A / 5, cpuColor));
            _cachedCpuGraphColor = cpuColor;
        }

        if (penWidth != _graphPenScale || _gpuGraphPen == null || gpuColor != _cachedGpuGraphColor)
        {
            _gpuGraphPen?.Dispose();
            _gpuGraphPen = new Pen(gpuColor, penWidth);
            _gpuGraphDashedPen?.Dispose();
            _gpuGraphDashedPen = new Pen(gpuColor, penWidth) { DashStyle = DashStyle.Dash };
            _gpuGraphFillBrush?.Dispose();
            _gpuGraphFillBrush = new SolidBrush(Color.FromArgb(gpuColor.A / 5, gpuColor));
            _cachedGpuGraphColor = gpuColor;
        }

        _graphPenScale = penWidth;
    }

    private void ConfigureGraphHistories(IReadOnlyList<OverlaySlotConfig> slots)
    {
        _graphKeys = new (string, bool)?[slots.Count];
        var histories = new Dictionary<(string Metric, bool Gpu), Queue<float>>();
        for (int i = 0; i < slots.Count; i++)
        {
            if (!slots[i].ShowGraph) continue;
            var key = ResolveSlotMetric(i);
            if (key.Metric == "None") continue;
            _graphKeys[i] = key;
            if (!histories.ContainsKey(key))
                histories.Add(key, _graphHistories.GetValueOrDefault(key) ?? new Queue<float>(GraphSampleCount));
        }
        _graphHistories = histories;
    }

    private void RecordGraphSamples(PreySense.Core.Services.TelemetrySnapshot snapshot)
    {
        foreach (var (key, history) in _graphHistories)
        {
            if (history.Count == GraphSampleCount) history.Dequeue();
            history.Enqueue(TelemetryGraphValue.Read(snapshot, key.Metric, key.Gpu));
        }
    }

    private bool HasGraph(GridCell cell) => cell.Slot < _graphKeys.Length && _graphKeys[cell.Slot].HasValue;

    private bool HasGraphInRow(List<GridCell> cells, int row)
    {
        for (int i = 0; i < cells.Count; i++)
        {
            if (cells[i].Row == row && HasGraph(cells[i])) return true;
        }
        return false;
    }

    private void DrawGraph(Graphics graphics, Rectangle bounds, GridCell cell, Brush panelBrush, float scale)
        => DrawGraphCore(graphics, bounds, [cell], -1, panelBrush, scale);

    private void DrawGraphRow(Graphics graphics, Rectangle bounds, List<GridCell> cells, int row, Brush panelBrush, float scale)
        => DrawGraphCore(graphics, bounds, cells, row, panelBrush, scale);

    private void DrawGraphCore(Graphics graphics, Rectangle bounds, List<GridCell> cells, int rowFilter, Brush panelBrush, float scale)
    {
        if (bounds.Width < 2 || bounds.Height < 2) return;

        _graphBorderPath.Reset();
        int cornerRadius = S(scale, 3);
        int diameter = cornerRadius * 2;
        if (diameter > bounds.Width) diameter = bounds.Width;
        if (diameter > bounds.Height) diameter = bounds.Height;
        if (diameter <= 0) diameter = 1;
        _graphBorderPath.AddArc(bounds.X, bounds.Y, diameter, diameter, 180, 90);
        _graphBorderPath.AddArc(bounds.Right - diameter, bounds.Y, diameter, diameter, 270, 90);
        _graphBorderPath.AddArc(bounds.Right - diameter, bounds.Bottom - diameter, diameter, diameter, 0, 90);
        _graphBorderPath.AddArc(bounds.X, bounds.Bottom - diameter, diameter, diameter, 90, 90);
        _graphBorderPath.CloseAllFigures();

        graphics.FillPath(panelBrush, _graphBorderPath);

        var state = graphics.Save();
        try
        {
            graphics.SetClip(_graphBorderPath, CombineMode.Intersect);
            DrawGraphTraces(graphics, bounds, cells, rowFilter, scale);
        }
        finally
        {
            graphics.Restore(state);
        }
    }

    private void DrawGraphTraces(Graphics graphics, Rectangle bounds, List<GridCell> cells, int rowFilter, float scale)
    {
        EnsureGraphBrushesAndPens(scale);

        float peak = 0;
        int seriesCount = 0;
        for (int i = 0; i < cells.Count; i++)
        {
            var cell = cells[i];
            if ((rowFilter >= 0 && cell.Row != rowFilter) || !HasGraph(cell)) continue;
            var key = _graphKeys[cell.Slot]!.Value;
            seriesCount++;
            if (key.Metric == "Usage") peak = Math.Max(100, peak);
            foreach (float value in _graphHistories[key])
                if (float.IsFinite(value)) peak = Math.Max(peak, value);
        }

        for (int i = 0; i < cells.Count; i++)
        {
            var cell = cells[i];
            if ((rowFilter >= 0 && cell.Row != rowFilter) || !HasGraph(cell)) continue;
            var key = _graphKeys[cell.Slot]!.Value;
            var history = _graphHistories[key];
            Pen pen = key.Gpu
                ? (seriesCount > 1 ? _gpuGraphDashedPen! : _gpuGraphPen!)
                : _cpuGraphPen!;
            SolidBrush fill = key.Gpu ? _gpuGraphFillBrush! : _cpuGraphFillBrush!;
            _graphOutlinePath.Reset();
            _graphAreaPath.Reset();
            PointF? previous = null;
            PointF first = default;
            int index = GraphSampleCount - history.Count;
            float baseline = bounds.Bottom;

            void EndSegment()
            {
                if (previous is not { } last) return;
                _graphAreaPath.AddLine(last, new PointF(last.X, baseline));
                _graphAreaPath.AddLine(new PointF(last.X, baseline), new PointF(first.X, baseline));
                _graphAreaPath.CloseFigure();
                previous = null;
            }

            foreach (float value in history)
            {
                float x = bounds.Left + index++ * bounds.Width / (GraphSampleCount - 1);
                if (!float.IsFinite(value))
                {
                    EndSegment();
                    continue;
                }

                float y = baseline - (peak > 0 ? value / peak * (bounds.Height - 1) : 0);
                var point = new PointF(x, y);
                if (previous is { } prior)
                {
                    _graphOutlinePath.AddLine(prior, point);
                    _graphAreaPath.AddLine(prior, point);
                }
                else
                {
                    first = new PointF(Math.Max(bounds.Left, x - 0.5f), y);
                    _graphOutlinePath.StartFigure();
                    _graphOutlinePath.AddLine(first, point);
                    _graphAreaPath.StartFigure();
                    _graphAreaPath.AddLine(first, point);
                }
                previous = point;
            }
            EndSegment();

            graphics.FillPath(fill, _graphAreaPath);
            graphics.DrawPath(pen, _graphOutlinePath);
        }
    }
}
