using System;
using System.Drawing;
using System.Diagnostics;
using System.Runtime.Versioning;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Helpers;

namespace PreySense.Rgb
{
    public enum CustomEffectMode
    {
        None = 0,
        RainbowCycle = 8,
        // Retired. Values stay so saved mode indexes do not shift.
        CpuHeatmap = 9,
        BatteryFuelGauge = 10,
        PoliceStrobe = 11,
        FireEmber = 12,
        MatrixCascade = 13,
        CylonScanner = 14,
        AuroraDrift = 15,
        // Retired. Values stay so saved mode indexes do not shift.
        OceanTide = 16,
        Heartbeat = 17,
        LightningStorm = 18,
        Starlight = 19,
        // Retired. Values stay so saved mode indexes do not shift.
        IceCrystal = 20,
        NeonPulse = 21,
        PlasmaOrb = 22,
        GlitchStorm = 23,
        BioHazard = 24,
        SolarFlare = 25
    }

    /// <summary>
    /// Real-time custom software lighting and interactive effects engine.
    /// Drives dynamic, reactive 4-zone lighting across the physical ENEK5130 keyboard
    /// and GUI visualizers with low latency and zero external service dependencies.
    /// </summary>
    [SupportedOSPlatform("windows")]
    public sealed partial class CustomLightingEffectsEngine : IDisposable
    {
        private readonly WmiController _wmi;
        private CancellationTokenSource? _cts;
        private Task? _animationTask;
        private CustomEffectMode _currentMode = CustomEffectMode.None;
        private byte _brightness = 100;
        private int _speed = 50;
        private Color _activeBrushColor = Color.FromArgb(0, 240, 255); // Default Predator
        private readonly Color[] _zoneColors = new Color[4];
        private readonly Random _rng = new();
        private readonly object _lock = new();
        private bool _isDisposed;
        private int _idleTimeoutSeconds;
        private bool _idleDimmed;
        private readonly PreySense.Core.Services.AsyncChangeSignal _idleWake = new();
        private bool _hardwareTimeoutSuppressed;
        private bool _forceHwDispatch;
        private bool _hasLastFrame;
        private readonly Color[] _lastFrame = new Color[4];
        private static readonly Color[] IdleOffFrame =
        {
            Color.Black, Color.Black, Color.Black, Color.Black
        };

        /// <summary>
        /// Fired every frame (~33 FPS) with the current 4-zone colors for UI visualizer preview.
        /// </summary>
        public event Action<Color[]>? FrameUpdated;

        private Action<Color[], bool>? _idleStateChanged;
        private bool? _lastPublishedIdleState;
        /// <summary>Fired on the next frame after subscribing or starting, then only when software idle changes.</summary>
        public event Action<Color[], bool>? IdleStateChanged
        {
            add
            {
                lock (_lock)
                {
                    _idleStateChanged += value;
                    _lastPublishedIdleState = null;
                }
            }
            remove { lock (_lock) _idleStateChanged -= value; }
        }

        internal void PublishIdleStateFrame(Color[] frame, bool idleOff)
        {
            Action<Color[], bool>? changed;
            lock (_lock)
            {
                if (_lastPublishedIdleState == idleOff) return;
                _lastPublishedIdleState = idleOff;
                changed = _idleStateChanged;
            }
            // A subscriber can schedule another lighting write; never invoke it while holding the engine lock.
            changed?.Invoke(frame, idleOff);
        }

        public CustomEffectMode CurrentMode => _currentMode;
        public bool IsRunning => _currentMode != CustomEffectMode.None && _cts != null && !_cts.IsCancellationRequested;
        /// <summary>True while the software idle timeout has forced the keyboard backlight off.</summary>
        public bool IsIdleDimmed
        {
            get { lock (_lock) return _idleDimmed; }
        }

        public Color ActiveBrushColor
        {
            get => _activeBrushColor;
            set => _activeBrushColor = value;
        }

        public CustomLightingEffectsEngine(WmiController wmi)
        {
            _wmi = wmi;
            for (int i = 0; i < 4; i++)
            {
                _zoneColors[i] = _wmi.ZoneColors[i];
            }
        }

        public void SetSpeed(byte speed)
        {
            lock (_lock)
            {
                _speed = Math.Clamp((int)speed, 0, 100);
            }
        }

        /// <summary>
        /// Starts a custom dynamic software effect.
        /// </summary>
        public void StartEffect(CustomEffectMode mode, byte brightness, int speed)
        {
            // Join the previous loop so two writers cannot overlap on the HID gate.
            StopAndWait();

            if (mode is CustomEffectMode.None or CustomEffectMode.CpuHeatmap or CustomEffectMode.BatteryFuelGauge
                or CustomEffectMode.OceanTide or CustomEffectMode.IceCrystal)
                return;

            CancellationTokenSource cts;
            lock (_lock)
            {
                _currentMode = mode;
                _brightness = Math.Clamp(brightness, (byte)0, (byte)100);
                _speed = Math.Clamp(speed, 0, 100);
                _idleDimmed = false;
                _lastPublishedIdleState = null;
                _forceHwDispatch = true;
                _hasLastFrame = false;
                cts = new CancellationTokenSource();
                _cts = cts;
                KeyboardActivity.NoteKeyDown();
                _animationTask = Task.Run(() => AnimationLoopAsync(cts));
            }

            AppLogger.Log($"CustomLightingEffectsEngine: Started effect {mode} (speed={speed}, brightness={brightness}).");
        }

        /// <summary>
        /// Updates the brightness of the active effect.
        /// </summary>
        public void SetBrightness(byte brightness)
        {
            byte scaled = Math.Clamp(brightness, (byte)0, (byte)100);
            Color[] frame;
            bool writeNow;
            lock (_lock)
            {
                _brightness = scaled;
                _forceHwDispatch = !_idleDimmed;
                writeNow = !_idleDimmed && IsRunning && _hasLastFrame;
                frame = writeNow ? (Color[])_lastFrame.Clone() : Array.Empty<Color>();
            }

            if (writeNow)
                _wmi.SetZoneColors(frame, scaled);
        }

        public bool TryCopyLastFrame(Color[] destination)
        {
            if (destination is not { Length: >= 4 })
                return false;

            lock (_lock)
            {
                if (!_hasLastFrame)
                    return false;
                Array.Copy(_lastFrame, destination, 4);
                return true;
            }
        }

        /// <summary>
        /// Seconds without a keypress before the software effect turns the backlight off.
        /// Mouse movement and clicks do not count. The EC timeout stays at 0 while an effect is running so animation frames cannot reset it.
        /// </summary>
        public void SetIdleTimeoutSeconds(int seconds)
        {
            lock (_lock)
            {
                if (_idleTimeoutSeconds == Math.Max(0, seconds)) return;
                _idleTimeoutSeconds = Math.Max(0, seconds);
                if (_idleTimeoutSeconds == 0)
                    _idleDimmed = false;
            }

            _idleWake.Pulse();

            if (IsRunning && seconds > 0)
                SuppressHardwareTimeout();
        }

        /// <summary>
        /// Stops any currently active software lighting effect.
        /// </summary>
        public void Stop()
        {
            lock (_lock)
            {
                _currentMode = CustomEffectMode.None;
                _idleDimmed = false;
                if (_cts != null)
                {
                    try { _cts.Cancel(); }
                    catch { }
                    _cts = null;
                }
            }

            RestoreHardwareTimeout();
        }

        /// <summary>
        /// Background apply/shutdown path only: finish the cancelled animation before
        /// issuing a static write or starting its replacement. Never call from FrameUpdated.
        /// </summary>
        public void StopAndWait()
        {
            Task? animation;
            lock (_lock) animation = _animationTask;
            Stop();
            if (animation is null) return;
            try { animation.GetAwaiter().GetResult(); }
            catch (OperationCanceledException) { }
            catch (Exception ex) { AppLogger.Error($"Lighting animation stopped with an error: {ex}"); }
        }

        private void WakeIdle() => _idleWake.Pulse();

        private void SuppressHardwareTimeout()
        {
            bool suppress;
            lock (_lock)
            {
                suppress = _currentMode != CustomEffectMode.None
                    && _idleTimeoutSeconds > 0
                    && !_hardwareTimeoutSuppressed;
                if (suppress)
                    _hardwareTimeoutSuppressed = true;
            }

            if (suppress)
                _wmi.SetLedTimeoutSeconds(0);
        }

        private void RestoreHardwareTimeout()
        {
            int seconds;
            bool restore;
            lock (_lock)
            {
                restore = _hardwareTimeoutSuppressed;
                _hardwareTimeoutSuppressed = false;
                seconds = _idleTimeoutSeconds;
            }

            if (restore)
                _wmi.SetLedTimeoutSeconds(seconds);
        }

        private async Task AnimationLoopAsync(CancellationTokenSource cts)
        {
            CancellationToken ct = cts.Token;
            double step = 0;
            int frameCount = 0;
            long lastHwDispatch = 0;
            Color[] frame = new Color[4];

            try
            {
                while (!ct.IsCancellationRequested && !_isDisposed)
                {
                    try
                    {
                        // Software-effect loop only (hardware DYN modes do not use this engine).
                        const int frameIntervalMs = 28; // ~35 FPS for preview + zone color generation
                        double speedStep = 0.03 + (_speed / 100.0) * 0.32;
                        step += speedStep;
                        frameCount++;

                        int hwThrottleMs = Math.Max(70, 180 - (int)(_speed * 1.1));

                        switch (_currentMode)
                        {
                            case CustomEffectMode.RainbowCycle:
                                GenerateRainbowCycleFrame(frame, step);
                                break;

                            case CustomEffectMode.PoliceStrobe:
                                GeneratePoliceStrobeFrame(frame, frameCount);
                                hwThrottleMs = Math.Max(80, 220 - (int)(_speed * 1.4));
                                break;

                            case CustomEffectMode.FireEmber:
                                GenerateFireEmberFrame(frame, step);
                                break;

                            case CustomEffectMode.MatrixCascade:
                                GenerateMatrixCascadeFrame(frame, frameCount);
                                break;

                            case CustomEffectMode.CylonScanner:
                                GenerateCylonScannerFrame(frame, frameCount);
                                break;

                            case CustomEffectMode.AuroraDrift:
                                GenerateAuroraDriftFrame(frame, step);
                                break;

                            case CustomEffectMode.Heartbeat:
                                GenerateHeartbeatFrame(frame, step);
                                break;

                            case CustomEffectMode.LightningStorm:
                                GenerateLightningStormFrame(frame, frameCount);
                                hwThrottleMs = Math.Max(50, 140 - (int)(_speed * 0.8));
                                break;

                            case CustomEffectMode.Starlight:
                                GenerateStarlightFrame(frame, step);
                                break;

                            case CustomEffectMode.NeonPulse:
                                GenerateNeonPulseFrame(frame, step);
                                break;

                            case CustomEffectMode.PlasmaOrb:
                                GeneratePlasmaOrbFrame(frame, step);
                                break;

                            case CustomEffectMode.GlitchStorm:
                                GenerateGlitchStormFrame(frame, frameCount);
                                hwThrottleMs = Math.Max(40, 120 - (int)(_speed * 0.8));
                                break;

                            case CustomEffectMode.BioHazard:
                                GenerateBioHazardFrame(frame, step);
                                break;

                            case CustomEffectMode.SolarFlare:
                                GenerateSolarFlareFrame(frame, frameCount);
                                hwThrottleMs = Math.Max(55, 160 - (int)(_speed * 1.0));
                                break;

                            default:
                                for (int i = 0; i < 4; i++) frame[i] = _zoneColors[i];
                                break;
                        }

                        int timeoutSeconds;
                        lock (_lock)
                        {
                            timeoutSeconds = _idleTimeoutSeconds;
                        }

                        if (timeoutSeconds > 0)
                        {
                            SuppressHardwareTimeout();
                            uint lastInputTick = KeyboardActivity.LastKeyTick;
                            if (GetIdleSeconds(lastInputTick) >= timeoutSeconds)
                            {
                                lock (_lock)
                                {
                                    _idleDimmed = true;
                                    Array.Copy(IdleOffFrame, _lastFrame, 4);
                                    _hasLastFrame = true;
                                }

                                _wmi.SetZoneColors(IdleOffFrame, 0);
                                FrameUpdated?.Invoke(IdleOffFrame);
                                PublishIdleStateFrame(IdleOffFrame, idleOff: true);
                                AppLogger.Log($"CustomLightingEffectsEngine: backlight off after {timeoutSeconds}s idle. Animation stopped.");

                                KeyboardActivity.KeyDown += WakeIdle;
                                try
                                {
                                    while (!ct.IsCancellationRequested && !_isDisposed)
                                    {
                                        // Observe first, then inspect state: a key or settings change
                                        // between the check and await cannot be lost.
                                        Task changed = _idleWake.WaitAsync(ct);
                                        int stillTimeout;
                                        lock (_lock) { stillTimeout = _idleTimeoutSeconds; }
                                        bool keyPressed = KeyboardActivity.LastKeyTick != lastInputTick;
                                        if (stillTimeout <= 0 || keyPressed)
                                        {
                                            lock (_lock) { _idleDimmed = false; }
                                            lastHwDispatch = 0;
                                            if (keyPressed)
                                                AppLogger.Log("CustomLightingEffectsEngine: backlight restored after input.");
                                            break;
                                        }
                                        await changed.ConfigureAwait(false);
                                    }
                                }
                                finally { KeyboardActivity.KeyDown -= WakeIdle; }
                                continue;
                            }
                        }

                        // 1. UI / cover-sync preview only when someone is listening
                        var frameUpdated = FrameUpdated;
                        frameUpdated?.Invoke(frame);
                        PublishIdleStateFrame(frame, idleOff: false);

                        byte brightness;
                        bool forceHw;
                        lock (_lock)
                        {
                            brightness = _brightness;
                            forceHw = _forceHwDispatch;
                            _forceHwDispatch = false;
                            Array.Copy(frame, _lastFrame, 4);
                            _hasLastFrame = true;
                        }

                        // 2. Throttled dispatch to physical keyboard via direct ENEK5130 HID / WMI
                        long now = Stopwatch.GetTimestamp();
                        if (forceHw || lastHwDispatch == 0 || Stopwatch.GetElapsedTime(lastHwDispatch, now).TotalMilliseconds >= hwThrottleMs)
                        {
                            lastHwDispatch = now;
                            _wmi.SetZoneColors(frame, brightness);
                        }

                        int delayMs = frameUpdated != null ? frameIntervalMs : hwThrottleMs;
                        await Task.Delay(delayMs, ct);
                    }
                    catch (TaskCanceledException)
                    {
                        break;
                    }
                    catch (Exception ex)
                    {
                        AppLogger.Error($"CustomLightingEffectsEngine stopped after a frame failure: {ex}");
                        Stop(); // This is the animation task itself: never join it from here.
                        break;
                    }
                }
            }
            finally
            {
                try { cts.Dispose(); } catch { }
            }
        }

    }
}
