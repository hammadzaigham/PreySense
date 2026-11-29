using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Text;
using System.Windows.Forms;

namespace PreySense.Overlay
{
    public partial class HardwareOverlay
    {
        protected override void PerformPaint(PaintEventArgs e)
        {
            lock (_telemetryLock)
            {
                float sc = GetScale();

                int padX = S(sc, BasePadX);
                int padY = S(sc, BasePadY);
                int lineH = S(sc, BaseLineHeight);
                int lineGap = S(sc, BaseLineSpacing);
                int fpsColW = S(sc, BaseFpsColWidth);
                int innerPadX = S(sc, BaseInnerPadX);
                int innerPadY = S(sc, BaseInnerPadY);
                int innerH = lineH * 2 + lineGap;
                int totalH = padY * 2 + innerH;
                int labelColW = S(sc, 18);
                int colGap = 0;

                bool showFps = ShouldShowFps();
                int cursor = padX + innerPadX;
                if (showFps)
                    cursor += fpsColW + colGap;

                int leftX = cursor;
                cursor += labelColW + colGap;

                // Compute dynamic columns positions to determine form size beforehand
                int columnsStartX = cursor;
                for (int i = 1; i <= _columnCpu.Length; i++)
                {
                    int colW = ColumnWidth(i - 1, sc);
                    if (colW <= 0) continue;

                    if (colW > 0)
                    {
                        cursor += colW + colGap;
                        bool hasGraph = _columnGraphs[i - 1];
                        if (hasGraph)
                        {
                            cursor += S(sc, 6) + S(sc, 72) + colGap;
                        }
                    }
                }

                int width = cursor + RightInset(sc);

                if (Size.Width != width || Size.Height != totalH)
                    _size = new Size(width, totalH);

                int radius = Math.Min(S(sc, _cornerRadius), Math.Min(width, totalH) / 2);
                var g = e.Graphics;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                // ClearType assumes an opaque backdrop and corrupts glyph alpha on a layered window.
                g.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;

                SolidBrush fillBrush = _dragModeActive && _bgAlpha < DragMinAlpha ? _dragBgBrush : _bgBrush;

                if (radius > 0)
                {
                    g.FillRoundedRectangle(fillBrush, Bound, radius);
                    _clipPath.Reset();
                    int diameter = Math.Max(1, radius * 2);
                    Rectangle bounds = Bound;
                    _clipPath.AddArc(bounds.X, bounds.Y, diameter, diameter, 180, 90);
                    _clipPath.AddArc(bounds.Right - diameter, bounds.Y, diameter, diameter, 270, 90);
                    _clipPath.AddArc(bounds.Right - diameter, bounds.Bottom - diameter, diameter, diameter, 0, 90);
                    _clipPath.AddArc(bounds.X, bounds.Bottom - diameter, diameter, diameter, 90, 90);
                    _clipPath.CloseAllFigures();
                    g.SetClip(_clipPath);
                    // Keep the clip for all text and graphs: layered-window corner pixels stay transparent.
                }
                else
                {
                    g.FillRectangle(fillBrush, Bound);
                }

                if (_showBackgroundShading)
                {
                    g.FillRectangle(_topGlowBrush, Bound.X + 1, Bound.Y + 1, Bound.Width - 2, Math.Max(1, Bound.Height / 3));
                    g.FillRectangle(_bottomGlowBrush, Bound.X + 1, Bound.Bottom - Math.Max(2, Bound.Height / 4), Bound.Width - 2, Math.Max(2, Bound.Height / 4));
                }

                if (sc != _lastScale)
                {
                    _lastScale = sc;
                    _font?.Dispose();     _font     = new Font("Bahnschrift SemiBold", BaseFontSize * sc, FontStyle.Regular, GraphicsUnit.Pixel);
                    _rpmFont?.Dispose();  _rpmFont  = new Font("Bahnschrift", BaseRpmFontSize * sc, FontStyle.Regular, GraphicsUnit.Pixel);
                    _unitFont?.Dispose(); _unitFont = new Font("Bahnschrift SemiBold", (BaseFontSize - 1f) * sc, FontStyle.Regular, GraphicsUnit.Pixel);
                    _fpsBold?.Dispose();  _fpsBold  = new Font("Bahnschrift", innerH / 1.15f, FontStyle.Bold, GraphicsUnit.Pixel);
                }

                var font    = _font!;
                var rpmFont = _rpmFont!;
                var unitFont = _unitFont!;
                var fpsBold = _fpsBold!;
                var sf = StringFormat.GenericTypographic;

                float charW = g.MeasureString("XX", font).Width - g.MeasureString("X", font).Width;

                int topY = padY + innerPadY + 2;
                int textY = topY + (int)Math.Round(sc);
                int graphH = Math.Max(1, textY + lineH + lineGap + (int)Math.Round(8f * sc) - topY);

                // FPS
                if (showFps)
                {
                    string fpsStr = _currentFps >= 0 ? _currentFps.ToString() : "â€”";
                    float fpsX = padX + innerPadX - S(sc, 4);
                    float fpsW = g.MeasureString(fpsStr, fpsBold).Width;
                    g.DrawString(fpsStr, fpsBold, _gpuBrush, new PointF(fpsX + (fpsColW - fpsW) / 2f, topY));
                }

                // Headers are always visible.
                g.DrawString("CPU", font, _cpuBrush, new PointF(leftX, textY), sf);
                g.DrawString("GPU", font, _gpuBrush, new PointF(leftX, textY + lineH + lineGap), sf);

                // Columns
                int colCursor = columnsStartX;

                for (int i = 1; i <= _columnCpu.Length; i++)
                {
                    int colW = ColumnWidth(i - 1, sc);
                    if (colW <= 0) continue;

                    string cpuMetric = _columnCpu[i - 1];
                    string gpuMetric = _columnGpu[i - 1];
                    DrawMetricColumn(g, font, _unitFont!, rpmFont, sc, cpuMetric, gpuMetric, colCursor, colW, textY, lineH, lineGap);
                    colCursor += colW + colGap;

                    if (_columnGraphs[i - 1])
                    {
                        int graphGap = S(sc, 6);
                        int graphW = S(sc, 72);
                        OverlayChartRenderer.DrawHistoryChart(g, colCursor + graphGap, topY + 1, graphW, graphH, HistoryFor(cpuMetric, false), HistoryFor(gpuMetric, true), _historyHead, HistoryLength, _basePts, _gpuPts, _cpuPts, _graphGpuBrush, _graphGpuPen, _graphCpuBrush, _graphCpuPen, drawCpu: cpuMetric != "None", drawGpu: gpuMetric != "None");
                        colCursor += graphGap + graphW + colGap;
                    }
                }
            }
        }

        private static void DrawMemGb(Graphics g, Font font, Font unitFont, int x, int colW, int y, int? usedMb, SolidBrush brush)
        {
            double? gb = usedMb.HasValue ? usedMb.Value / 1024.0 : null;
            string s = TelemetryText.Format(gb, "GB", 1);
            DrawTextWithUnit(g, font, unitFont, s, brush, new PointF(x + colW, y), alignRight: true);
        }

        private static readonly string[] Units = { "GHz", "MHz", "mV", "GB", "W", "%", "v", "Â°C", "Â°" };

        private static float DrawTextWithUnit(Graphics g, Font mainFont, Font unitFont, string text, Brush brush, PointF pos, bool alignRight = false)
        {
            if (string.IsNullOrEmpty(text)) return 0f;

            string matchedUnit = "";
            string trimmed = text.Trim();
            foreach (var u in Units)
            {
                if (trimmed.EndsWith(u))
                {
                    matchedUnit = u;
                    break;
                }
            }

            var sf = StringFormat.GenericTypographic;
            if (matchedUnit.Length > 0)
            {
                string valuePart = trimmed.Substring(0, trimmed.Length - matchedUnit.Length);
                
                float valW = g.MeasureString(valuePart, mainFont, 1000, sf).Width;
                float unitW = g.MeasureString(matchedUnit, unitFont, 1000, sf).Width;
                
                float gap = 0.5f * mainFont.Size / 11f; // proportional to font size
                float totalW = valW + unitW + gap;

                float x = alignRight ? pos.X - totalW : pos.X;
                g.DrawString(valuePart, mainFont, brush, new PointF(x, pos.Y), sf);
                g.DrawString(matchedUnit, unitFont, brush, new PointF(x + valW + gap, pos.Y), sf);
                
                return totalW;
            }
            else
            {
                float totalW = g.MeasureString(text, mainFont, 1000, sf).Width;
                if (alignRight)
                {
                    g.DrawString(text, mainFont, brush, new PointF(pos.X - totalW, pos.Y), sf);
                }
                else
                {
                    g.DrawString(text, mainFont, brush, pos, sf);
                }
                return totalW;
            }
        }

        private void DrawMetricColumn(Graphics g, Font font, Font unitFont, Font rpmFont, float sc, string cpuMetric, string gpuMetric, float colX, float colW, int textY, int lineH, int lineGap)
        {
            DrawMetricValue(g, font, unitFont, rpmFont, sc, cpuMetric, false, colX, colW, textY);
            DrawMetricValue(g, font, unitFont, rpmFont, sc, gpuMetric, true, colX, colW, textY + lineH + lineGap);
        }

        private void DrawMetricValue(Graphics g, Font font, Font unitFont, Font rpmFont, float sc, string metric, bool gpu, float colX, float colW, int y)
        {
            if (metric == "None")
                return;

            SolidBrush brush = gpu ? _gpuBrush : _cpuBrush;
            switch (metric)
            {
                case "Usage":
                    DrawTextWithUnit(g, font, unitFont, TelemetryText.Format(gpu ? HardwareControl.gpuUsage : HardwareControl.cpuUsage, "%"), brush, new PointF(colX + colW, y), alignRight: true);
                    break;
                case "Temperature":
                    DrawTextWithUnit(g, font, unitFont, FmtTemp(gpu ? HardwareControl.gpuTemp : HardwareControl.cpuTemp), brush, new PointF(colX + colW, y), alignRight: true);
                    break;
                case "Hotspot":
                    DrawTextWithUnit(g, font, unitFont, FmtTemp(HardwareControl.gpuHotspotTemp), brush, new PointF(colX + colW, y), alignRight: true);
                    break;
                case "Memory Temperature":
                    DrawTextWithUnit(g, font, unitFont, FmtTemp(HardwareControl.gpuMemoryTemp), brush, new PointF(colX + colW, y), alignRight: true);
                    break;
                case "Clock":
                case "Active Clock":
                    DrawTextWithUnit(g, font, unitFont, TelemetryText.Format(gpu ? HardwareControl.gpuActiveMhz : HardwareControl.cpuActiveMhz, "MHz"), brush, new PointF(colX + colW, y), alignRight: true);
                    break;
                case "Effective Clock":
                    DrawTextWithUnit(g, font, unitFont, TelemetryText.Format(gpu ? null : HardwareControl.cpuEffectiveMhz, "MHz"), brush, new PointF(colX + colW, y), alignRight: true);
                    break;
                case "Power Limit":
                    DrawTextWithUnit(g, font, unitFont, FmtPow(gpu ? HardwareControl.gpuPowerLimit : HardwareControl.cpuPl1Watts), brush, new PointF(colX + colW, y), alignRight: true);
                    break;
                case "PerfCap Reason":
                    DrawTextWithUnit(g, font, unitFont, GpuThrottleReasonText.Format(HardwareControl.gpuThrottleReasons), brush, new PointF(colX + colW, y), alignRight: true);
                    break;
                case "Voltage":
                    float? voltage = gpu ? HardwareControl.gpuVoltage : HardwareControl.cpuVoltage;
                    string volts = TelemetryText.Format(voltage, "v", 3);
                    DrawTextWithUnit(g, font, unitFont, volts, brush, new PointF(colX + colW, y), alignRight: true);
                    break;
                case "Power":
                    DrawTextWithUnit(g, font, unitFont, FmtPow(gpu ? HardwareControl.gpuPower : HardwareControl.cpuPower), brush, new PointF(colX + colW, y), alignRight: true);
                    break;
                case "Memory":
                    DrawMemGb(g, font, unitFont, (int)colX, (int)colW, y, gpu ? HardwareControl.vramUsedMb : HardwareControl.ramUsedMb, brush);
                    break;
                case "Memory Speed":
                    int? speed = gpu ? HardwareControl.vramSpeedMhz : HardwareControl.ramSpeedMhz;
                    DrawTextWithUnit(g, font, unitFont, TelemetryText.Format(speed, "MHz"), brush, new PointF(colX + colW, y), alignRight: true);
                    break;
                case "Fan Speed":
                    int? fan = gpu ? HardwareControl.gpuFanRPM : HardwareControl.cpuFanRPM;
                    DrawFanSpeed(g, font, rpmFont, FormatFan(fan), brush, colX, colW, y, sc);
                    break;
            }
        }

        private static void DrawFanSpeed(Graphics g, Font font, Font rpmFont, string fanNum, SolidBrush brush, float colX, float colW, int y, float sc)
        {
            var sf = StringFormat.GenericTypographic;
            if (fanNum == "â€”")
            {
                DrawTextWithUnit(g, font, rpmFont, fanNum, brush, new PointF(colX + colW, y), alignRight: true);
                return;
            }
            float rpmW = g.MeasureString("RPM", rpmFont, 1000, sf).Width;
            float rpmX = colX + colW - rpmW;
            g.DrawString("RPM", rpmFont, brush, new PointF(rpmX, y), sf);
            
            float numW = g.MeasureString(fanNum, font, 1000, sf).Width;
            float numX = rpmX - numW - 2f * sc;
            g.DrawString(fanNum, font, brush, new PointF(numX, y), sf);
        }

        private int ColumnWidth(int index, float sc)
        {
            int width = Math.Max(MetricWidth(_columnCpu[index]), MetricWidth(_columnGpu[index]));
            return width == 0 ? 0 : S(sc, width);
        }

        private static int MetricWidth(string metric) => metric switch
        {
            "Usage" => 22,
            "Temperature" or "Hotspot" or "Memory Temperature" => 32,
            "Clock" or "Active Clock" or "Effective Clock" or "Voltage" or "Memory Speed" => 44,
            "Power" or "Power Limit" => 38,
            "PerfCap Reason" => 32,
            "Memory" => 32,
            "Fan Speed" => 50,
            _ => 0
        };

        private float[] HistoryFor(string metric, bool gpu) => metric switch
        {
            "Usage" => gpu ? _gpuUsageHistory : _cpuUsageHistory,
            "Temperature" => gpu ? _gpuTempHistory : _cpuTempHistory,
            "Hotspot" => _gpuHotspotHistory,
            "Memory Temperature" => _gpuMemoryTempHistory,
            "Clock" or "Active Clock" => gpu ? _gpuActiveClockHistory : _cpuActiveClockHistory,
            "Effective Clock" => gpu ? EmptyHistory : _cpuEffectiveClockHistory,
            "Voltage" => gpu ? _gpuVoltageHistory : _cpuVoltageHistory,
            "Power" => gpu ? _gpuPowerHistory : _cpuPowerHistory,
            "Power Limit" => gpu ? _gpuPowerLimitHistory : _cpuPowerLimitHistory,
            "Memory" => gpu ? _vramHistory : _ramHistory,
            "Memory Speed" => gpu ? _vramSpeedHistory : _ramSpeedHistory,
            "Fan Speed" => gpu ? _gpuFanHistory : _cpuFanHistory,
            _ => EmptyHistory
        };

        private void ClearGraphHistory()
        {
            lock (_telemetryLock)
            {
                _historyHead = 0;
                _graphMetrics.Clear();
                foreach (float[] history in new[]
                {
                    _cpuUsageHistory, _gpuUsageHistory, _cpuTempHistory, _gpuTempHistory,
                    _gpuActiveClockHistory, _cpuActiveClockHistory, _cpuEffectiveClockHistory,
                    _cpuPowerHistory, _gpuPowerHistory, _ramHistory, _vramHistory,
                    _cpuFanHistory, _gpuFanHistory, _gpuVoltageHistory, _cpuVoltageHistory,
                    _ramSpeedHistory, _vramSpeedHistory, _gpuHotspotHistory, _gpuMemoryTempHistory,
                    _cpuPowerLimitHistory, _gpuPowerLimitHistory
                })
                    Array.Fill(history, float.NaN);
            }
        }
    }
}
