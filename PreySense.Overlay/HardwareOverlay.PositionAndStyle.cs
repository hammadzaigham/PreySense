using PreySense.Core.Configuration;
using System;
using System.Drawing;
using System.Windows.Forms;

namespace PreySense.Overlay
{
    public partial class HardwareOverlay
    {
        private void UpdateCurrentFps(double sample)
        {
            int fps = double.IsFinite(sample) && sample >= 0 ? (int)Math.Round(sample) : -1;
            _currentFps = fps;

            if (fps > 0)
            {
                _fpsZeroSinceTick = 0;
                if (_fpsPositiveSinceTick == 0)
                    _fpsPositiveSinceTick = Environment.TickCount64;
                if (Environment.TickCount64 - _fpsPositiveSinceTick >= FpsPositiveShowDelayMs)
                    _fpsWasVisible = true;
            }
            else
            {
                _fpsPositiveSinceTick = 0;
                if (_fpsZeroSinceTick == 0)
                    _fpsZeroSinceTick = Environment.TickCount64;
            }
        }

        private bool FpsSampleIsVisible()
        {
            if (_currentFps > 0)
            {
                long positiveSince = _fpsPositiveSinceTick;
                return positiveSince != 0 && Environment.TickCount64 - positiveSince >= FpsPositiveShowDelayMs;
            }
            if (_currentFps < 0) return false;
            long zeroSince = _fpsZeroSinceTick;
            bool linger = zeroSince != 0 &&
                          Environment.TickCount64 - zeroSince < FpsShowDelayMs &&
                          _fpsWasVisible;
            if (!linger)
                _fpsWasVisible = false;
            return linger;
        }

        private bool ShouldShowFps()
        {
            lock (_telemetryLock)
            {
                return _showFps && FpsSampleIsVisible();
            }
        }

        private void ResetFpsDisplayState()
        {
            lock (_telemetryLock)
            {
                _currentFps = -1;
                _fpsZeroSinceTick = 0;
                _fpsPositiveSinceTick = 0;
                _fpsWasVisible = false;
            }
        }

        private void PositionAtTopLeft()
        {
            Screen screen = Screen.PrimaryScreen ?? Screen.AllScreens[0];
            Location = new Point(screen.Bounds.X + MarginFromEdge, screen.Bounds.Y + MarginFromEdge);
        }

        public void SetConfiguredPosition(string horizontal, string vertical, bool persist = true)
        {
            if (string.IsNullOrWhiteSpace(horizontal)) horizontal = "Left";
            if (string.IsNullOrWhiteSpace(vertical)) vertical = "Top";
            PlaceConfiguredPosition(horizontal, vertical);
            if (persist) SavePosition(horizontal: horizontal, vertical: vertical);
        }

        private void PlaceConfiguredPosition(string horizontal, string vertical)
        {
            Screen screen = Screen.PrimaryScreen ?? Screen.AllScreens[0];
            const int edgeMargin = 12;

            int x = horizontal.Trim().ToLowerInvariant() switch
            {
                "center" => screen.Bounds.Left + (screen.Bounds.Width - Width) / 2,
                "right"  => screen.Bounds.Right - Width - edgeMargin,
                _        => screen.Bounds.Left + edgeMargin
            };

            int y = vertical.Trim().ToLowerInvariant() switch
            {
                "center" => screen.Bounds.Top + (screen.Bounds.Height - Height) / 2,
                "bottom" => screen.Bounds.Bottom - Height - edgeMargin,
                _        => screen.Bounds.Top + edgeMargin
            };

            x = ClampToDisplay(x, screen.Bounds.Left, screen.Bounds.Right, Width);
            y = ClampToDisplay(y, screen.Bounds.Top, screen.Bounds.Bottom, Height);

            Location = new Point(x, y);
        }

        private bool AreDragKeysDown() =>
            (NativeMethods.GetAsyncKeyState(NativeMethods.VK_CONTROL) & 0x8000) != 0 &&
            (NativeMethods.GetAsyncKeyState(NativeMethods.VK_SHIFT)   & 0x8000) != 0 &&
            (NativeMethods.GetAsyncKeyState(NativeMethods.VK_MENU)    & 0x8000) != 0;

        private void SetTransparentStyle(bool transparent)
        {
            if (Handle == nint.Zero) return;
            int style = NativeMethods.GetWindowLong(Handle, NativeMethods.GWL_EXSTYLE);
            style = transparent ? (style | NativeMethods.WS_EX_TRANSPARENT) : (style & ~NativeMethods.WS_EX_TRANSPARENT);
            NativeMethods.SetWindowLong(Handle, NativeMethods.GWL_EXSTYLE, style);
        }

        private void ApplyScale(int next)
        {
            next = Math.Clamp(next, MinScalePercent, MaxScalePercent);
            next = (int)Math.Round(next / 5.0) * 5;
            next = Math.Clamp(next, MinScalePercent, MaxScalePercent);
            if (next == _scalePercent && Size == CalculateOverlaySize(next)) return;

            Point center = new Point(Location.X + Width / 2, Location.Y + Height / 2);
            Screen screen = Screen.FromPoint(center);
            bool isRight  = center.X > screen.Bounds.X + screen.Bounds.Width  / 2;
            bool isBottom = center.Y > screen.Bounds.Y + screen.Bounds.Height / 2;
            int rightEdge  = Location.X + Width;
            int bottomEdge = Location.Y + Height;

            _scalePercent = next;

            Size newSize = CalculateOverlaySize(_scalePercent);
            int newX = isRight  ? rightEdge  - newSize.Width  : Location.X;
            int newY = isBottom ? bottomEdge - newSize.Height : Location.Y;

            newX = ClampToDisplay(newX, screen.Bounds.Left, screen.Bounds.Right, newSize.Width);
            newY = ClampToDisplay(newY, screen.Bounds.Top, screen.Bounds.Bottom, newSize.Height);

            SetBounds(newX, newY, newSize.Width, newSize.Height);
            SavePosition(scalePercent: _scalePercent);
        }

        private void SavePosition(string? horizontal = null, string? vertical = null, int? scalePercent = null)
        {
            Point center = new Point(Location.X + Width / 2, Location.Y + Height / 2);
            Screen screen = Screen.FromPoint(center);
            bool isRight  = center.X > screen.Bounds.X + screen.Bounds.Width  / 2;
            bool isBottom = center.Y > screen.Bounds.Y + screen.Bounds.Height / 2;
            int anchor  = (isBottom ? 2 : 0) | (isRight ? 1 : 0);
            int offsetX = isRight  ? screen.Bounds.Right  - Location.X - Width  : Location.X - screen.Bounds.X;
            int offsetY = isBottom ? screen.Bounds.Bottom - Location.Y - Height : Location.Y - screen.Bounds.Y;
            ConfigurationService.Instance.Update(config =>
            {
                var overlay = config.Overlay;
                overlay.Anchor = anchor;
                overlay.OffsetX = offsetX;
                overlay.OffsetY = offsetY;
                if (horizontal != null) overlay.PositionHorizontal = horizontal;
                if (vertical != null) overlay.PositionVertical = vertical;
                if (horizontal == null && vertical == null && !scalePercent.HasValue)
                {
                    overlay.PositionHorizontal = "";
                    overlay.PositionVertical = "";
                }
                if (scalePercent.HasValue) overlay.ScalePercent = scalePercent.Value;
            });
        }

        private readonly SolidBrush _labelBrush = new(Color.White);
        private readonly SolidBrush _accentBrush = new(Color.White);
        private readonly SolidBrush _outlineBrush = new(Color.Black);
        private readonly Pen _outlinePen = new(Color.Black, 2);
        private readonly SolidBrush _cpuGraphBrush = new(Color.FromArgb(0x00, 0xAE, 0xC7));
        private readonly SolidBrush _gpuGraphBrush = new(Color.FromArgb(0xA7, 0x8B, 0xFA));
        private bool _themedColors;
        private bool _outlineText;

        internal void RefreshAppearance()
        {
            ApplyColors(ConfigurationService.Instance.GetCurrent().Overlay);
            Invalidate();
        }

        private void ApplyColors(OverlayConfig config)
        {
            _bgAlpha = (int)Math.Round(config.EffectiveBackgroundAlphaPercent * 2.55);
            int textAlpha = (int)Math.Round(config.TextAlphaPercent * 2.55);
            _cornerRadius = config.CornerRadiusPixels;
            _showBackgroundShading = config.Theme != OverlayTheme.Minimal && config.ShowBackgroundShading;
            var palette = ThemePalettes.Overlay(config.Theme,
                config.Theme == OverlayTheme.MatchApplication ? ConfigurationService.Instance.GetCurrent().General : null);
            _themedColors = palette is not null;
            _outlineText = _themedColors && _bgAlpha < 210;
            Color background = ColorTranslator.FromHtml(palette?.Background ?? config.BackgroundColorHex);
            _cpuBrush.Color = Color.FromArgb(textAlpha, ColorTranslator.FromHtml(palette?.Text ?? config.CpuTextColorHex));
            _gpuBrush.Color = Color.FromArgb(textAlpha, ColorTranslator.FromHtml(palette?.Text ?? config.GpuTextColorHex));
            if (palette is not null)
            {
                _labelBrush.Color = Color.FromArgb(textAlpha, ColorTranslator.FromHtml(palette.Label));
                _accentBrush.Color = Color.FromArgb(textAlpha, ColorTranslator.FromHtml(palette.Accent));
                _outlineBrush.Color = Color.FromArgb(textAlpha, ColorTranslator.FromHtml(palette.Outline));
                _outlinePen.Color = _outlineBrush.Color;
            }
            var (cpuGraph, gpuGraph) = ThemePalettes.OverlayGraphs(config.Theme, palette);
            _cpuGraphBrush.Color = Color.FromArgb(textAlpha, ColorTranslator.FromHtml(cpuGraph));
            _gpuGraphBrush.Color = Color.FromArgb(textAlpha, ColorTranslator.FromHtml(gpuGraph));
            _bgBrush.Color = Color.FromArgb(_bgAlpha, background);
            _dragBgBrush.Color = Color.FromArgb(DragMinAlpha, background);
        }

        /// <summary>Called by MetricsWindow when the user changes settings while the overlay is running.</summary>
        public void RefreshDisplayFlags()
        {
            var config = LoadDisplayConfiguration();
            int configuredScale = Math.Clamp(config.ScalePercent, MinScalePercent, MaxScalePercent);
            if (configuredScale != _scalePercent)
            {
                ApplyScale(configuredScale);
            }
            else
            {
                Size newSize = CalculateOverlaySize(_scalePercent);
                if (Size != newSize)
                {
                    Point center = new Point(Location.X + Width / 2, Location.Y + Height / 2);
                    Screen screen = Screen.FromPoint(center);
                    bool isRight  = center.X > screen.Bounds.X + screen.Bounds.Width  / 2;
                    bool isBottom = center.Y > screen.Bounds.Y + screen.Bounds.Height / 2;
                    int rightEdge  = Location.X + Width;
                    int bottomEdge = Location.Y + Height;

                    int newX = isRight  ? rightEdge  - newSize.Width  : Location.X;
                    int newY = isBottom ? bottomEdge - newSize.Height : Location.Y;

                    newX = ClampToDisplay(newX, screen.Bounds.Left, screen.Bounds.Right, newSize.Width);
                    newY = ClampToDisplay(newY, screen.Bounds.Top, screen.Bounds.Bottom, newSize.Height);

                    SetBounds(newX, newY, newSize.Width, newSize.Height);
                    SavePosition();
                }
            }

            ApplyColors(config);
            EnsureFpsMonitor();

            if (_active)
            {
                _keepOverlayAfterUiHide = false;
                if (_hidden)
                {
                    _hidden = false;
                    if (Handle != nint.Zero)
                        NativeMethods.ShowWindow(Handle, NativeMethods.SW_SHOWNOACTIVATE);
                }
                SyncOverlayTelemetryDemand();
                Invalidate();
            }
        }
    }
}









