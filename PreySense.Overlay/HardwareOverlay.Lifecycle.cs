using PreySense.Core.Configuration;
using System.Drawing;
using Microsoft.Win32;

namespace PreySense.Overlay;

public partial class HardwareOverlay
{
    private void EnsureFpsMonitor()
    {
        EtwFpsMonitor? oldFps = null;
        EtwFpsMonitor? newFps = null;
        lock (_foregroundGate)
        {
            if (!_showFps || !IsShowing)
            {
                oldFps = _fps;
                _fps = null;
                ResetFpsDisplayState();
            }
            else if (_fps == null && _active)
            {
                ResetFpsDisplayState();
                newFps = new EtwFpsMonitor();
                _fps = newFps;
            }
        }
        oldFps?.Dispose();
        if (newFps is null) return;

        _ = Task.Run(() =>
        {
            lock (_foregroundGate)
            {
                if (!_active || !ReferenceEquals(_fps, newFps)) return;
            }
            newFps.Start(onReady: () =>
            {
                bool active;
                lock (_foregroundGate) active = _active && ReferenceEquals(_fps, newFps);
                if (active)
                    _foregroundEvents?.Refresh();
            });
            bool shouldDispose;
            lock (_foregroundGate) shouldDispose = !_active || !ReferenceEquals(_fps, newFps);
            if (shouldDispose)
                newFps.Dispose();
        });
    }

    private void OnDisplaySettingsChanged(object? sender, EventArgs e)
    {
        if (!_active || IsDisposed || Handle == 0) return;
        if (Interlocked.Exchange(ref _displaySettingsQueued, 1) == 0 &&
            !PostMessage(Handle, DisplaySettingsChangedMessage, 0, 0))
        {
            Interlocked.Exchange(ref _displaySettingsQueued, 0);
        }
    }

    private void OnOverlayPowerModeChanged(object sender, PowerModeChangedEventArgs e)
    {
        if (_active && e.Mode == PowerModes.Resume) _foregroundEvents?.Refresh();
    }

    private void RestorePosition(OverlayConfig? config = null)
    {
        config ??= ConfigurationService.Instance.GetOverlaySettings();
        string hPos = config.PositionHorizontal;
        string vPos = config.PositionVertical;
        if (!string.IsNullOrEmpty(hPos) && !string.IsNullOrEmpty(vPos)) { PlaceConfiguredPosition(hPos, vPos); return; }
        int anchor = config.Anchor;
        if (anchor < 0) { PositionAtTopLeft(); return; }
        int offsetX = config.OffsetX;
        int offsetY = config.OffsetY;
        Screen screen = Screen.PrimaryScreen ?? Screen.AllScreens[0];
        bool isRight = (anchor & 1) != 0, isBottom = (anchor & 2) != 0;
        int x = isRight ? screen.Bounds.Right - Width - offsetX : screen.Bounds.X + offsetX;
        int y = isBottom ? screen.Bounds.Bottom - Height - offsetY : screen.Bounds.Y + offsetY;

        Location = new Point(
            ClampToDisplay(x, screen.Bounds.Left, screen.Bounds.Right, Width),
            ClampToDisplay(y, screen.Bounds.Top, screen.Bounds.Bottom, Height));
    }

    public void StartOverlay()
    {
        var config = LoadDisplayConfiguration();
        lock (_telemetryLock)
        {
            HardwareControl.ResetMetrics();
            foreach (var history in _graphHistories.Values) history.Clear();
        }
        _active = true; _lastFgPid = 0; _hidden = false;
        _shownPid = 0; _classifiedPid = 0; _classifiedProcessName = null; _fgDesktop = false;
        _wasOwnWindow = false; _keepOverlayAfterUiHide = false;
        _scalePercent = Math.Clamp(config.ScalePercent, MinScalePercent, MaxScalePercent);
        ApplyColors(config);
        SystemEvents.DisplaySettingsChanged -= OnDisplaySettingsChanged;
        SystemEvents.DisplaySettingsChanged += OnDisplaySettingsChanged;
        SystemEvents.PowerModeChanged -= OnOverlayPowerModeChanged;
        SystemEvents.PowerModeChanged += OnOverlayPowerModeChanged;
        EtwFpsMonitor? oldFps;
        lock (_foregroundGate)
        {
            oldFps = _fps;
            _fps = null;
            ResetFpsDisplayState();
        }
        oldFps?.Dispose();
        Size = CalculateOverlaySize(_scalePercent);
        RestorePosition(config); base.Show();
        Invalidate();
        EnsureFpsMonitor();
        StartForegroundEvents();
        PreySense.Core.Services.TelemetryCoordinator.ConfigureFrameSampler(SampleFrameTelemetry);
        PreySense.Core.Services.TelemetryCoordinator.Heartbeat -= Tick;
        PreySense.Core.Services.TelemetryCoordinator.Heartbeat += Tick;
        PreySense.Core.Services.TelemetryCoordinator.SnapshotAvailable -= OnTelemetrySnapshot;
        PreySense.Core.Services.TelemetryCoordinator.SnapshotAvailable += OnTelemetrySnapshot;
        SyncOverlayTelemetryDemand();
    }

    private void SyncOverlayTelemetryDemand()
    {
        EnsureFpsMonitor();
        PreySense.Core.Services.TelemetryCoordinator.SetOverlayActive(IsShowing && _showFps);
        PreySense.Core.Services.TelemetryCoordinator.SetDemand(PreySense.Core.Services.TelemetryDemand.Overlay,
            IsShowing && _selectedMetrics != PreySense.Core.Services.TelemetryMetrics.None);
    }

    private OverlayConfig LoadDisplayConfiguration()
    {
        var config = PreySense.Core.Configuration.ConfigurationService.Instance.GetOverlaySettings();
        bool showCpu = config.ShowCpuMetrics;
        bool showGpu = config.ShowGpuMetrics;
        var slots = OverlayMetricCoupling.ExpandForLayout(config.Slots, config.Orientation, showCpu, showGpu);
        PreySense.Core.Services.TelemetryMetrics metrics;
        lock (_telemetryLock)
        {
            _columnCpu = slots.Select(slot => slot.CpuMetric).ToArray();
            _columnGpu = slots.Select(slot => slot.GpuMetric).ToArray();
            _slotRows = slots.Select(slot => slot.Row).ToArray();
            _slotCols = slots.Select(slot => slot.Column).ToArray();
            ConfigureGraphHistories(slots);
            metrics = PreySense.Core.Services.TelemetryMetrics.None;
            for (int i = 0; i < _columnCpu.Length; i++)
                metrics |= PreySense.Core.Services.TelemetrySelection.Cpu(_columnCpu[i]) | PreySense.Core.Services.TelemetrySelection.Gpu(_columnGpu[i]);
            _selectedMetrics = metrics;
            _showFps = config.ShowFps;
            _showHeaders = config.ShowHeaders;
            _showLabels = config.ShowLabels;
            _entryGapPixels = Math.Clamp(config.EntryGapPixels, 0, 24);
            _orientation = config.Orientation;
            int coupledCount = Math.Clamp(config.Slots?.Count ?? config.Columns, 1, OverlayConfig.MaxMetricSlots);
            int deviceBands = (showCpu ? 1 : 0) + (showGpu ? 1 : 0);
            _columns = config.Orientation == OverlayOrientation.Horizontal
                ? coupledCount
                : Math.Max(1, deviceBands);
        }
        PreySense.Core.Services.TelemetryCoordinator.SetOverlayMetrics(metrics);
        return config;
    }

    public void StopOverlay()
    {
        _active = false; SystemEvents.DisplaySettingsChanged -= OnDisplaySettingsChanged;
        SystemEvents.PowerModeChanged -= OnOverlayPowerModeChanged;
        StopForegroundEvents();
        PreySense.Core.Services.TelemetryCoordinator.Heartbeat -= Tick;
        PreySense.Core.Services.TelemetryCoordinator.SetOverlayActive(false);
        PreySense.Core.Services.TelemetryCoordinator.ConfigureFrameSampler(null);
        PreySense.Core.Services.TelemetryCoordinator.SnapshotAvailable -= OnTelemetrySnapshot;
        PreySense.Core.Services.TelemetryCoordinator.SetDemand(PreySense.Core.Services.TelemetryDemand.Overlay, false);
        PreySense.Core.Services.TelemetryCoordinator.SetOverlayMetrics(PreySense.Core.Services.TelemetryMetrics.None);
        EtwFpsMonitor? oldFps;
        lock (_foregroundGate)
        {
            oldFps = _fps;
            _fps = null;
            ResetFpsDisplayState();
        }
        _dragModeActive = false; _dragging = false; oldFps?.Dispose();
        _cachedFpsGlyphs?.Dispose(); _cachedFpsGlyphs = null; _cachedFpsValue = int.MinValue;
        _pendingPaintLayout = null;
        _measuredTextWidths.Clear();
        _font?.Dispose(); _font = null; _rpmFont?.Dispose(); _rpmFont = null; _unitFont?.Dispose(); _unitFont = null;
        _fpsBold?.Dispose(); _fpsBold = null;
        _lastScale = 0f; base.Hide();
    }
}
