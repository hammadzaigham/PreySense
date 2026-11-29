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
    private static readonly Color CpuGraphColor = Color.FromArgb(75, 162, 255);
    private static readonly Color GpuGraphColor = Color.FromArgb(255, 153, 67);

    private (string Metric, bool Gpu)?[] _graphKeys = [];
    private Dictionary<(string Metric, bool Gpu), Queue<float>> _graphHistories = new();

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

    private void DrawGraph(Graphics graphics, Rectangle bounds, IEnumerable<GridCell> cells, Brush panelBrush, float scale)
    {
        if (bounds.Width < 2 || bounds.Height < 2) return;

        using var border = GraphicsExtensions.CreateRoundedRectanglePath(bounds, S(scale, 3));
        graphics.FillPath(panelBrush, border);

        var state = graphics.Save();
        try
        {
            graphics.SetClip(border, CombineMode.Intersect);
            DrawGraphTraces(graphics, bounds, cells, scale);
        }
        finally
        {
            graphics.Restore(state);
        }
    }

    private void DrawGraphTraces(Graphics graphics, Rectangle bounds, IEnumerable<GridCell> cells, float scale)
    {
        float peak = 0;
        foreach (var cell in cells)
        {
            var key = _graphKeys[cell.Slot]!.Value;
            if (key.Metric == "Usage") peak = Math.Max(100, peak);
            foreach (float value in _graphHistories[key])
                if (float.IsFinite(value)) peak = Math.Max(peak, value);
        }

        foreach (var cell in cells)
        {
            var key = _graphKeys[cell.Slot]!.Value;
            var history = _graphHistories[key];
            int opacity = (key.Gpu ? _gpuBrush : _cpuBrush).Color.A;
            Color color = key.Gpu ? GpuGraphColor : CpuGraphColor;
            using var pen = new Pen(Color.FromArgb(opacity, color), Math.Max(1, scale * 0.75f));
            using var fill = new SolidBrush(Color.FromArgb(opacity / 5, color));
            using var outline = new GraphicsPath();
            using var area = new GraphicsPath();
            PointF? previous = null;
            PointF first = default;
            int index = GraphSampleCount - history.Count;
            float baseline = bounds.Bottom;

            void EndSegment()
            {
                if (previous is not { } last) return;
                area.AddLine(last, new PointF(last.X, baseline));
                area.AddLine(new PointF(last.X, baseline), new PointF(first.X, baseline));
                area.CloseFigure();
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
                    outline.AddLine(prior, point);
                    area.AddLine(prior, point);
                }
                else
                {
                    first = new PointF(Math.Max(bounds.Left, x - 0.5f), y);
                    outline.StartFigure();
                    outline.AddLine(first, point);
                    area.StartFigure();
                    area.AddLine(first, point);
                }
                previous = point;
            }
            EndSegment();

            graphics.FillPath(fill, area);
            graphics.DrawPath(pen, outline);
        }
    }
}
