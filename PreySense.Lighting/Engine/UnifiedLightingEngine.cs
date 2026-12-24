// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Collections.Concurrent;
using System.Diagnostics;
using PreySense.Lighting.Audio;
using PreySense.Lighting.Input;

namespace PreySense.Lighting.Engine;

/// <summary>
/// Transport-agnostic multi-target lighting engine.
/// Provides a single authoritative render loop with per-sink rate limiting, unchanged-frame suppression,
/// outdated-frame coalescing, zero continuous loop when static/hardware-driven/idle-off,
/// lazy audio capture, lazy key-press hook binding, multi-sink synchronization, and zero-allocation preview copying.
/// </summary>
public sealed class UnifiedLightingEngine : IDisposable
{
    static readonly Rgb[] BlackSingleLed = [Rgb.Black];

    internal Func<IScreenCapture>? ScreenCaptureFactory { get; init; }
    ScreenGrid? _screen;
    bool _displayOff;

    readonly Func<IAudioSpectrum> _audioFactory;
    readonly Func<IKeyPressSource> _keySourceFactory;
    readonly Func<double> _clockSeconds;
    readonly Func<long>? _idleDurationMsProvider;

    readonly object _stateLock = new();
    readonly object _frameLock = new();
    readonly object _lazyLock = new();

    readonly Frame _latestFrame = new();
    readonly Frame _workingFrame = new();
    readonly Frame _overlayFrame = new();
    readonly Frame _sinkWorkingFrame = new();
    readonly EffectSettings _tickSettingsSnapshot = new();
    readonly EffectSettings _tickOverlaySettingsSnapshot = new();
    readonly List<SinkEntry> _tickSinksScratch = [];
    readonly Rgb[] _singleStaticScratch = new Rgb[1];
    readonly ConcurrentQueue<int> _pendingPresses = new();
    readonly List<int> _pressesScratch = new(16);
    readonly AutoResetEvent _wake = new(false);
    int _pendingWakeFromIdleNotification;

    readonly Dictionary<string, SinkEntry> _sinks = new(StringComparer.Ordinal);
    readonly List<SinkEntry> _sinkSnapshot = [];
    bool _sinkSnapshotDirty = true;

    readonly EffectSettings _settings = new();
    readonly EffectSettings _overlaySettings = new();
    IEffect _effect = Effects.Static;
    IEffect? _overlay;
    IAudioSpectrum? _overrideAudio;
    IAudioSpectrum? _ownedAudio;
    IKeyPressSource? _ownedKeySource;

    int _brightnessPercent = 100;
    int _targetFps = 60;
    readonly HashSet<object> _livePreviewOwners = [];
    bool _previewDemandChanged;
    int _idleTimeoutSeconds;
    bool _outputEnabled = true;
    bool _isIdleDimmed;
    bool _lastHardwareTimeoutSuppressed;
    int _hardwareDirection;
    bool _hardwareRandomColors;
    TimeSpan _keepAliveInterval = TimeSpan.Zero;
    bool _dispatchSynchronously;

    Thread? _thread;
    volatile bool _running;
    volatile bool _loopActive;
    volatile bool _disposed;
    long _stateVersion = 1;

    double _lastClockSeconds;
    double _phaseSeconds;
    bool _clockInitialized;
    double _statsStartSeconds;
    int _statsFrames;
    string _status = "Stopped";

    public UnifiedLightingEngine(
        Func<IAudioSpectrum>? audioFactory = null,
        Func<IKeyPressSource>? keySourceFactory = null,
        Func<double>? clockSeconds = null,
        Func<long>? idleDurationMsProvider = null,
        bool enableScreenCapture = false)
    {
        _audioFactory = audioFactory ?? (static () => new LoopbackSpectrum());
        _keySourceFactory = keySourceFactory ?? (static () => new WindowsKeyHook());
        _clockSeconds = clockSeconds ?? DefaultClockSeconds;
        _idleDurationMsProvider = idleDurationMsProvider;
        if (enableScreenCapture) ScreenCaptureFactory = static () => new WindowsScreenCapture();
    }

    static double DefaultClockSeconds() => Stopwatch.GetTimestamp() / (double)Stopwatch.Frequency;

    /// <summary>Raised on the engine/render thread after a new frame has been written for <see cref="CopyLatestFrame"/>.</summary>
    public event Action? FrameRendered;

    public event Action<string>? StatusChanged;

    /// <summary>Raised when software idle dimming transitions (true = dimmed off, false = awake).</summary>
    public event Action<bool>? IdleDimmedChanged;

    /// <summary>Raised when continuous software effects require suppressing (true) or restoring (false) EC hardware backlight timeout.</summary>
    public event Action<bool>? HardwareTimeoutSuppressionChanged;

    public EffectSettings Settings
    {
        get
        {
            lock (_stateLock) return _settings;
        }
    }

    /// <summary>Independent settings used when rendering the active typing <see cref="Overlay"/>.</summary>
    public EffectSettings OverlaySettings
    {
        get
        {
            lock (_stateLock) return _overlaySettings;
        }
    }

    public IEffect Effect
    {
        get { lock (_stateLock) return _effect; }
        set
        {
            ArgumentNullException.ThrowIfNull(value);
            lock (_stateLock)
            {
                if (ReferenceEquals(_effect, value)) return;
                _effect = value;
                _stateVersion++;
            }
            ReconcileLazyResources();
            Wake();
        }
    }

    /// <summary>Optional typing overlay rendered on top of <see cref="Effect"/> (brightest wins). Ignored when idle-dimmed or on built-in hardware effects.</summary>
    public IEffect? Overlay
    {
        get { lock (_stateLock) return _overlay; }
        set
        {
            lock (_stateLock)
            {
                if (ReferenceEquals(_overlay, value)) return;
                _overlay = value;
                _stateVersion++;
            }
            ReconcileLazyResources();
            Wake();
        }
    }

    /// <summary>Global brightness percentage (0..100).</summary>
    public int BrightnessPercent
    {
        get { lock (_stateLock) return _brightnessPercent; }
        set
        {
            int clamped = Math.Clamp(value, 0, 100);
            lock (_stateLock)
            {
                if (_brightnessPercent == clamped) return;
                _brightnessPercent = clamped;
                _stateVersion++;
            }
            Wake();
        }
    }

    public int TargetFps
    {
        get { lock (_stateLock) return _targetFps; }
        set
        {
            int clamped = Math.Clamp(value, 1, 240);
            lock (_stateLock)
            {
                if (_targetFps == clamped) return;
                _targetFps = clamped;
            }
            Wake();
        }
    }

    /// <summary>True while at least one visible UI preview consumer requests full render FPS.</summary>
    public bool HasLivePreviewDemand
    {
        get { lock (_stateLock) return _livePreviewOwners.Count > 0; }
    }

    public void SetDisplayOff(bool off)
    {
        lock (_stateLock)
        {
            if (_displayOff == off) return;
            _displayOff = off;
            if (_effect.Category != EffectCategory.Screen && !HasIndependentSoftwareEffect_NoLock(false)) return;
        }
        Wake();
    }

    /// <summary>Current effective render FPS used by the worker loop.</summary>
    public int EffectiveRenderFps
    {
        get { lock (_stateLock) return ResolveEffectiveRenderFps_NoLock(); }
    }

    /// <summary>Tracks whether a visible UI preview needs full render FPS vs sink-paced software FPS.</summary>
    public void SetLivePreviewDemand(object owner, bool active)
    {
        ArgumentNullException.ThrowIfNull(owner);
        bool changed;
        lock (_stateLock)
        {
            changed = active ? _livePreviewOwners.Add(owner) : _livePreviewOwners.Remove(owner);
            if (changed) _previewDemandChanged = true;
        }
        if (changed) Wake();
    }

    /// <summary>When false, frames still update <see cref="CopyLatestFrame"/> for preview without writing physical sinks.</summary>
    public bool OutputEnabled
    {
        get { lock (_stateLock) return _outputEnabled; }
        set
        {
            lock (_stateLock)
            {
                if (_outputEnabled == value) return;
                _outputEnabled = value;
                _stateVersion++;
                if (value) InvalidateAllSinks_NoLock();
            }
            Wake();
        }
    }

    /// <summary>When true, all synced sinks are dimmed off once and the render loop parks.</summary>
    public bool IsIdleDimmed
    {
        get { lock (_stateLock) return _isIdleDimmed; }
        set
        {
            bool changed;
            lock (_stateLock)
            {
                changed = _isIdleDimmed != value;
                if (!changed) return;
                _isIdleDimmed = value;
                _stateVersion++;
                InvalidateAllSinks_NoLock();
            }
            ReconcileLazyResources();
            IdleDimmedChanged?.Invoke(value);
            Wake();
        }
    }

    /// <summary>Software idle timeout in seconds (0 disables automatic software dimming).</summary>
    public int IdleTimeoutSeconds
    {
        get { lock (_stateLock) return _idleTimeoutSeconds; }
        set
        {
            int clamped = Math.Max(0, value);
            bool wakeFromIdle = false;
            lock (_stateLock)
            {
                if (_idleTimeoutSeconds == clamped) return;
                _idleTimeoutSeconds = clamped;
                if (clamped == 0 && _isIdleDimmed)
                {
                    _isIdleDimmed = false;
                    InvalidateAllSinks_NoLock();
                    wakeFromIdle = true;
                }
                _stateVersion++;
            }
            ReconcileHardwareTimeoutSuppression();
            if (wakeFromIdle)
            {
                Interlocked.Exchange(ref _pendingWakeFromIdleNotification, 1);
            }
            Wake();
        }
    }

    /// <summary>Wakes the engine if it was parked in software idle-dimmed state.</summary>
    public void WakeFromInput() => TryWakeFromInput();

    /// <summary>
    /// Wakes the engine if it was parked in software idle-dimmed state, returning true when
    /// it transitioned from idle-dimmed back to active.
    /// </summary>
    public bool TryWakeFromInput()
    {
        bool woke = false;
        lock (_stateLock)
        {
            if (_isIdleDimmed)
            {
                _isIdleDimmed = false;
                _stateVersion++;
                InvalidateAllSinks_NoLock();
                woke = true;
            }
        }
        if (woke)
        {
            // Never instantiate lazy audio/hook resources or raise events synchronously on the WH_KEYBOARD_LL thread;
            // RunLoop/StepOnce reconciles resources and fires IdleDimmedChanged(false) on the engine/caller thread.
            Interlocked.Exchange(ref _pendingWakeFromIdleNotification, 1);
            Wake();
        }
        return woke;
    }

    public int HardwareDirection
    {
        get { lock (_stateLock) return _hardwareDirection; }
        set
        {
            lock (_stateLock)
            {
                if (_hardwareDirection == value) return;
                _hardwareDirection = value;
                _stateVersion++;
            }
            Wake();
        }
    }

    public bool HardwareRandomColors
    {
        get { lock (_stateLock) return _hardwareRandomColors; }
        set
        {
            lock (_stateLock)
            {
                if (_hardwareRandomColors == value) return;
                _hardwareRandomColors = value;
                _stateVersion++;
            }
            Wake();
        }
    }

    /// <summary>Optional re-send interval for unchanged frames. Zero (default) suppresses all unchanged frames.</summary>
    public TimeSpan KeepAliveInterval
    {
        get { lock (_stateLock) return _keepAliveInterval; }
        set
        {
            lock (_stateLock) _keepAliveInterval = value < TimeSpan.Zero ? TimeSpan.Zero : value;
            Wake();
        }
    }

    /// <summary>Optional injected audio spectrum (e.g. <see cref="DemoAudio"/>); suppresses starting WASAPI loopback.</summary>
    public IAudioSpectrum? OverrideAudio
    {
        get { lock (_stateLock) return _overrideAudio; }
        set
        {
            lock (_stateLock)
            {
                if (ReferenceEquals(_overrideAudio, value)) return;
                _overrideAudio = value;
                _stateVersion++;
            }
            ReconcileLazyResources();
            Wake();
        }
    }

    /// <summary>When true, sink writes run inline on the calling thread instead of the per-sink coalescing dispatcher.</summary>
    public bool DispatchSynchronously
    {
        get { lock (_stateLock) return _dispatchSynchronously; }
        set { lock (_stateLock) _dispatchSynchronously = value; }
    }

    public bool IsRunning => _running;

    /// <summary>True only while a continuous effect or overlay requires timed ticks; false when parked on Static/Hardware/Idle-off.</summary>
    public bool IsLoopActive => _loopActive;

    /// <summary>True while running and a continuous software effect/overlay is selected for the keyboard (even if currently idle-dimmed).</summary>
    public bool IsContinuousEffectSelected
    {
        get { lock (_stateLock) return _running && HasKeyboardContinuousWork_NoLock(); }
    }

    /// <summary>True when any non-keyboard sink is running an independent software effect.</summary>
    public bool HasIndependentSoftwareSinks
    {
        get { lock (_stateLock) return HasIndependentSoftwareEffect_NoLock(includeStatic: true); }
    }

    public bool NeedsAudio
    {
        get
        {
            lock (_stateLock) return NeedsAudio_NoLock();
        }
    }

    public bool NeedsKeys
    {
        get
        {
            lock (_stateLock) return NeedsKeys_NoLock();
        }
    }

    public bool HasActiveAudioCapture
    {
        get { lock (_lazyLock) return _ownedAudio is not null; }
    }

    public bool HasActiveKeySource
    {
        get { lock (_lazyLock) return _ownedKeySource is not null; }
    }

    public double RenderFps { get; private set; }

    public string Status
    {
        get => _status;
        private set
        {
            if (string.Equals(_status, value, StringComparison.Ordinal)) return;
            _status = value;
            StatusChanged?.Invoke(value);
        }
    }

    public string? LastError { get; private set; }

    public IReadOnlyList<ILightingTransportSink> Sinks
    {
        get
        {
            lock (_stateLock)
            {
                EnsureSinkSnapshot_NoLock();
                var list = new ILightingTransportSink[_sinkSnapshot.Count];
                for (int i = 0; i < _sinkSnapshot.Count; i++) list[i] = _sinkSnapshot[i].Sink;
                return list;
            }
        }
    }

    /// <summary>Atomically updates <see cref="Settings"/> and triggers re-render/dispatch.</summary>
    public void UpdateSettings(Action<EffectSettings> update)
    {
        ArgumentNullException.ThrowIfNull(update);
        lock (_stateLock)
        {
            update(_settings);
            _settings.Speed = double.IsFinite(_settings.Speed) ? Math.Clamp(_settings.Speed, 0.1, 10.0) : 1.0;
            _settings.ZoneCount = Math.Clamp(_settings.ZoneCount, 1, 16);
            _stateVersion++;
        }
        Wake();
    }

    /// <summary>Atomically updates <see cref="OverlaySettings"/> and triggers re-render/dispatch.</summary>
    public void UpdateOverlaySettings(Action<EffectSettings> update)
    {
        ArgumentNullException.ThrowIfNull(update);
        lock (_stateLock)
        {
            update(_overlaySettings);
            _overlaySettings.Speed = _settings.Speed;
            _overlaySettings.ZoneCount = _settings.ZoneCount;
            _stateVersion++;
        }
        Wake();
    }

    /// <summary>Call after mutating <see cref="PaintedEffect"/> or <see cref="AnimationEffect"/> externally to push updates immediately.</summary>
    public void NotifyEffectContentChanged()
    {
        lock (_stateLock) _stateVersion++;
        ReconcileLazyResources();
        Wake();
    }

    public void AddSink(ILightingTransportSink sink, LightingSinkConfig? config = null)
    {
        ArgumentNullException.ThrowIfNull(sink);
        ObjectDisposedException.ThrowIf(_disposed, this);
        lock (_stateLock)
        {
            _sinks[sink.DeviceId] = new SinkEntry(this, sink, config ?? new LightingSinkConfig());
            _sinkSnapshotDirty = true;
            _stateVersion++;
        }
        Wake();
    }

    public bool RemoveSink(string deviceId)
    {
        if (string.IsNullOrEmpty(deviceId)) return false;
        SinkEntry? removed;
        lock (_stateLock)
        {
            if (!_sinks.Remove(deviceId, out removed)) return false;
            _sinkSnapshotDirty = true;
        }
        removed.CancelPending();
        return true;
    }

    public void ReplaceSinks(IEnumerable<ILightingTransportSink> sinks)
    {
        ArgumentNullException.ThrowIfNull(sinks);
        ObjectDisposedException.ThrowIf(_disposed, this);
        var next = sinks.ToList();
        lock (_stateLock)
        {
            var nextIds = new HashSet<string>(next.Select(s => s.DeviceId), StringComparer.Ordinal);
            foreach (var existingId in _sinks.Keys.Where(id => !nextIds.Contains(id)).ToList())
            {
                if (_sinks.Remove(existingId, out var old)) old.CancelPending();
            }

            foreach (var sink in next)
            {
                if (_sinks.TryGetValue(sink.DeviceId, out var existing) && ReferenceEquals(existing.Sink, sink))
                    continue;
                var config = existing?.Config ?? new LightingSinkConfig();
                existing?.CancelPending();
                _sinks[sink.DeviceId] = new SinkEntry(this, sink, config);
            }

            _sinkSnapshotDirty = true;
            _stateVersion++;
        }
        Wake();
    }

    public void SetSinkConfig(string deviceId, LightingSinkConfig config)
    {
        ArgumentNullException.ThrowIfNull(config);
        lock (_stateLock)
        {
            if (_sinks.TryGetValue(deviceId, out var entry))
            {
                entry.Config = config;
                entry.Invalidate();
                _stateVersion++;
            }
        }
        Wake();
    }

    public LightingSinkConfig GetSinkConfig(string deviceId)
    {
        lock (_stateLock)
            return _sinks.TryGetValue(deviceId, out var entry) ? entry.Config : new LightingSinkConfig();
    }

    public void InvalidateSink(string deviceId)
    {
        lock (_stateLock)
        {
            if (_sinks.TryGetValue(deviceId, out var entry))
            {
                entry.Invalidate();
                _stateVersion++;
            }
        }
        Wake();
    }

    public void InvalidateAllSinks()
    {
        lock (_stateLock)
        {
            InvalidateAllSinks_NoLock();
            _stateVersion++;
        }
        Wake();
    }

    /// <summary>Queues a cell press (0..127) for reactive effects. Thread-safe and non-blocking.</summary>
    public void NotifyKeyPress(int cell)
    {
        if ((uint)cell >= Frame.CellCount) return;
        _pendingPresses.Enqueue(cell);
        Wake();
    }

    /// <summary>Copies the most recently rendered 128-cell frame into <paramref name="target"/> without allocations.</summary>
    public void CopyLatestFrame(Frame target)
    {
        ArgumentNullException.ThrowIfNull(target);
        lock (_frameLock) _latestFrame.CopyTo(target);
    }

    /// <summary>Copies the most recently rendered 128-cell frame into <paramref name="destination"/> without allocations.</summary>
    public void CopyLatestFrame(Span<Rgb> destination)
    {
        lock (_frameLock)
        {
            int count = Math.Min(destination.Length, _latestFrame.Cells.Length);
            _latestFrame.Cells[..count].CopyTo(destination);
        }
    }

    public void Start()
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        lock (_stateLock)
        {
            if (_running) return;
            _running = true;
            _clockInitialized = false;
            _phaseSeconds = 0;
            _statsFrames = 0;
            _statsStartSeconds = _clockSeconds();
            _stateVersion++;
        }
        ReconcileLazyResources();
        ReconcileHardwareTimeoutSuppression();
        _thread = new Thread(RunLoop)
        {
            IsBackground = true,
            Name = "PreySense unified lighting engine",
            Priority = ThreadPriority.AboveNormal,
        };
        _thread.Start();
        Status = "Running";
    }

    public void Stop()
    {
        if (!_running && _thread is null)
        {
            ReleaseLazyResources();
            return;
        }
        _running = false;
        _loopActive = false;
        Wake();
        var t = _thread;
        bool joined = t is null || Thread.CurrentThread == t || t.Join(2000);
        _thread = null;
        if (joined)
            ReleaseLazyResources();
        ReconcileHardwareTimeoutSuppression();
        FlushSinks(2000);
        RenderFps = 0;
        Status = "Stopped";
    }

    /// <summary>
    /// Renders one frame and dispatches to any rate-limit-ready sinks.
    /// Useful for deterministic unit testing without starting background threads.
    /// </summary>
    public void StepOnce(double? deltaSeconds = null)
    {
        ReconcileLazyResources();
        ExecuteTick(deltaSeconds);
    }

    /// <summary>Waits for all in-flight asynchronous sink writes to complete.</summary>
    public bool FlushSinks(int timeoutMs = 2000)
    {
        List<SinkEntry> entries;
        lock (_stateLock)
        {
            EnsureSinkSnapshot_NoLock();
            entries = [.. _sinkSnapshot];
        }

        long startMs = Environment.TickCount64;
        foreach (var entry in entries)
        {
            int elapsed = (int)(Environment.TickCount64 - startMs);
            int remaining = Math.Max(0, timeoutMs - elapsed);
            if (!entry.WaitIdle(remaining)) return false;
        }
        return true;
    }

    void RunLoop()
    {
        using var timer = new PreciseTimer();
        double nextFrameAt = _clockSeconds();

        while (_running)
        {
            ReconcileLazyResources();
            var (hasContinuous, minNextRetrySeconds) = ExecuteTick(forcedDeltaSeconds: null);
            _loopActive = hasContinuous && _running;

            if (!_running) break;

            if (hasContinuous)
            {
                int fps;
                bool demandChanged;
                lock (_stateLock)
                {
                    fps = ResolveEffectiveRenderFps_NoLock();
                    demandChanged = _previewDemandChanged;
                    _previewDemandChanged = false;
                }
                double frameInterval = 1.0 / Math.Max(1, fps);
                double now = _clockSeconds();
                if (demandChanged)
                    nextFrameAt = Math.Min(nextFrameAt, now + frameInterval);
                nextFrameAt = Math.Max(nextFrameAt + frameInterval, now - 0.1);
                double waitSeconds = nextFrameAt - now;
                if (waitSeconds > 0) timer.Wait(TimeSpan.FromSeconds(waitSeconds));
            }
            else
            {
                // Static / hardware-driven / idle-off: zero continuous timer loop.
                // If a rate-limited sink still owes a pending final frame, wait only until its rate window opens
                // (or continue immediately if the window already elapsed while ExecuteTick ran),
                // otherwise park indefinitely until woken by a state or key event.
                try
                {
                    if (minNextRetrySeconds is double retryAt)
                    {
                        double now = _clockSeconds();
                        if (retryAt > now)
                        {
                            int waitMs = Math.Clamp((int)Math.Ceiling((retryAt - now) * 1000.0), 1, 5000);
                            _wake.WaitOne(waitMs);
                        }
                    }
                    else
                    {
                        _wake.WaitOne(Timeout.Infinite);
                    }
                }
                catch (ObjectDisposedException)
                {
                    break;
                }
                // Reset delta baseline across parked idle intervals so resuming does not jump effect phase.
                _clockInitialized = false;
                nextFrameAt = _clockSeconds();
            }
        }

        ReleaseScreen();
        _loopActive = false;
    }

    void ReleaseScreen()
    {
        _screen?.Dispose();
        _screen = null;
    }

    (bool HasContinuousWork, double? MinNextRetrySeconds) ExecuteTick(double? forcedDeltaSeconds)
    {
        double now = _clockSeconds();
        double delta;
        if (forcedDeltaSeconds.HasValue)
        {
            delta = Math.Max(0, forcedDeltaSeconds.Value);
            now = _clockInitialized ? _lastClockSeconds + delta : now;
            _lastClockSeconds = now;
            _clockInitialized = true;
        }
        else if (!_clockInitialized)
        {
            _lastClockSeconds = now;
            _clockInitialized = true;
            delta = 0;
        }
        else
        {
            delta = Math.Max(0, now - _lastClockSeconds);
            _lastClockSeconds = now;
        }

        IEffect currentEffect;
        IEffect? currentOverlay;
        EffectSettings settingsSnapshot;
        EffectSettings overlaySettingsSnapshot;
        int brightness;
        int screenFps;
        bool outputEnabled;
        bool idleDimmed;
        int hwDirection;
        bool hwRandom;
        TimeSpan keepAlive;
        bool syncDispatch;
        List<SinkEntry> sinks;
        long stateVersion;

        bool transitionedToIdle = false;
        lock (_stateLock)
        {
            currentEffect = _effect;
            currentOverlay = _overlay;
            _tickSettingsSnapshot.Color = _settings.Color;
            _tickSettingsSnapshot.Color2 = _settings.Color2;
            _tickSettingsSnapshot.Color3 = _settings.Color3;
            _tickSettingsSnapshot.Color4 = _settings.Color4;
            _tickSettingsSnapshot.Speed = _settings.Speed;
            _tickSettingsSnapshot.AutoColor = _settings.AutoColor;
            _tickSettingsSnapshot.ZoneCount = _settings.ZoneCount;
            settingsSnapshot = _tickSettingsSnapshot;
            _tickOverlaySettingsSnapshot.Color = _overlaySettings.Color;
            _tickOverlaySettingsSnapshot.Color2 = _overlaySettings.Color2;
            _tickOverlaySettingsSnapshot.Color3 = _overlaySettings.Color3;
            _tickOverlaySettingsSnapshot.Color4 = _overlaySettings.Color4;
            _tickOverlaySettingsSnapshot.Speed = _settings.Speed;
            _tickOverlaySettingsSnapshot.AutoColor = _overlaySettings.AutoColor;
            _tickOverlaySettingsSnapshot.ZoneCount = _settings.ZoneCount;
            overlaySettingsSnapshot = _tickOverlaySettingsSnapshot;
            brightness = _brightnessPercent;
            outputEnabled = _outputEnabled;
            if (!_isIdleDimmed
                && _idleTimeoutSeconds > 0
                && _idleDurationMsProvider is not null
                && HasAnyContinuousWork_NoLock(idleDimmed: false)
                && _idleDurationMsProvider() >= _idleTimeoutSeconds * 1000L)
            {
                _isIdleDimmed = true;
                _stateVersion++;
                InvalidateAllSinks_NoLock();
                transitionedToIdle = true;
            }
            idleDimmed = _isIdleDimmed;
            screenFps = ScreenFps_NoLock();
            hwDirection = _hardwareDirection;
            hwRandom = _hardwareRandomColors;
            keepAlive = _keepAliveInterval;
            syncDispatch = _dispatchSynchronously;
            stateVersion = _stateVersion;
            EnsureSinkSnapshot_NoLock();
            _tickSinksScratch.Clear();
            _tickSinksScratch.AddRange(_sinkSnapshot);
            sinks = _tickSinksScratch;
        }

        if (Interlocked.Exchange(ref _pendingWakeFromIdleNotification, 0) != 0)
            IdleDimmedChanged?.Invoke(false);

        if (transitionedToIdle)
        {
            ReconcileLazyResources();
            IdleDimmedChanged?.Invoke(true);
        }

        _phaseSeconds += delta * settingsSnapshot.Speed;

        _pressesScratch.Clear();
        while (_pendingPresses.TryDequeue(out int cell)) _pressesScratch.Add(cell);

        IAudioSpectrum? activeAudio = GetActiveAudio();
        if (activeAudio is DemoAudio demoAudio)
            demoAudio.Time += delta;
        if (screenFps > 0)
        {
            _screen ??= new ScreenGrid();
            try { _screen.Update(now, screenFps, ScreenCaptureFactory!); }
            catch (Exception ex) { LastError = $"Screen Mirror: {ex.Message}"; }
        }
        else if (_screen != null) ReleaseScreen();

        var ctx = new EffectContext(_phaseSeconds, now, delta, settingsSnapshot, activeAudio, _pressesScratch)
            { Screen = _screen ?? (ScreenCaptureFactory != null ? ScreenGrid.Dark : null) };

        if (idleDimmed)
        {
            _workingFrame.Fill(Rgb.Black);
        }
        else
        {
            _workingFrame.Fill(Rgb.Black);
            try { currentEffect.Render(_workingFrame, ctx); }
            catch (Exception ex) { LastError = ex.Message; Status = $"Effect error: {ex.Message}"; }

            if (currentOverlay is not null && !ReferenceEquals(currentOverlay, currentEffect) && currentEffect is not KeyboardEffect)
            {
                _overlayFrame.Fill(Rgb.Black);
                try
                {
                    var overlayCtx = new EffectContext(_phaseSeconds, now, delta, overlaySettingsSnapshot, activeAudio, _pressesScratch);
                    currentOverlay.Render(_overlayFrame, overlayCtx);
                    var w = _workingFrame.MutableCells;
                    var o = _overlayFrame.Cells;
                    for (int c = 0; c < Frame.CellCount; c++) w[c] = EffectMath.Max(w[c], o[c]);
                }
                catch (Exception ex) { LastError = ex.Message; Status = $"Overlay error: {ex.Message}"; }
            }
        }

        lock (_frameLock) _workingFrame.CopyTo(_latestFrame);
        FrameRendered?.Invoke();

        _statsFrames++;
        if (now - _statsStartSeconds >= 1.0)
        {
            RenderFps = _statsFrames / (now - _statsStartSeconds);
            _statsFrames = 0;
            _statsStartSeconds = now;
        }

        double? minRetryAt = null;
        if (outputEnabled)
        {
            for (int i = 0; i < sinks.Count; i++)
            {
                double? sinkRetry = DispatchToSink(
                    sinks[i],
                    currentEffect,
                    settingsSnapshot,
                    brightness,
                    idleDimmed,
                    hwDirection,
                    hwRandom,
                    keepAlive,
                    now,
                    delta,
                    activeAudio,
                    ctx.Screen,
                    stateVersion,
                    syncDispatch);

                if (sinkRetry.HasValue && (!minRetryAt.HasValue || sinkRetry.Value < minRetryAt.Value))
                    minRetryAt = sinkRetry.Value;
            }
        }

        bool hasContinuous;
        lock (_stateLock)
            hasContinuous = HasAnyContinuousWork_NoLock(idleDimmed)
                && !(ScreenCaptureFactory != null && _effect.Category == EffectCategory.Screen
                     && _overlay == null && !HasIndependentSoftwareEffect_NoLock(false) && ScreenFps_NoLock() == 0);
        return (hasContinuous, minRetryAt);
    }

    double? DispatchToSink(
        SinkEntry entry,
        IEffect currentEffect,
        EffectSettings settings,
        int engineBrightness,
        bool idleDimmed,
        int hwDirection,
        bool hwRandom,
        TimeSpan keepAlive,
        double now,
        double delta,
        IAudioSpectrum? activeAudio,
        ScreenGrid? screen,
        long stateVersion,
        bool syncDispatch)
    {
        var config = entry.Config;
        if (config.SyncMode == LightingSinkSyncMode.External)
            return null;
        int effectiveBrightness = Math.Clamp(config.BrightnessPercent ?? engineBrightness, 0, 100);

        if (config.SyncMode == LightingSinkSyncMode.Off)
        {
            return entry.TryQueueOff(now, stateVersion, syncDispatch);
        }

        if (config.SyncMode == LightingSinkSyncMode.IndependentStatic)
        {
            IReadOnlyList<Rgb> colors;
            if (config.StaticLedColors is { } staticList)
            {
                colors = staticList;
            }
            else
            {
                _singleStaticScratch[0] = config.StaticColor;
                colors = _singleStaticScratch;
            }
            return entry.TryQueueStatic(colors, effectiveBrightness, now, stateVersion, syncDispatch);
        }

        if (config.SyncMode == LightingSinkSyncMode.IndependentHardwareEffect)
        {
            if (entry.Sink.SupportsHardwareEffects)
            {
                return entry.TryQueueHardware(
                    config.HardwareModeId,
                    isBuiltInEffect: false,
                    config.HardwareColor,
                    Math.Clamp(config.HardwareSpeedPercent, 0, 100),
                    effectiveBrightness,
                    config.HardwareDirection,
                    config.HardwareRandomColors,
                    now,
                    stateVersion,
                    syncDispatch);
            }
            _singleStaticScratch[0] = config.HardwareColor;
            return entry.TryQueueStatic(_singleStaticScratch, effectiveBrightness, now, stateVersion, syncDispatch);
        }

        if (config.SyncMode == LightingSinkSyncMode.IndependentSoftwareEffect && config.SoftwareEffect is { } sinkEffect)
        {
            if (idleDimmed)
                return entry.TryQueueOff(now, stateVersion, syncDispatch);

            var sinkSettings = config.SoftwareEffectSettings ?? settings;
            double sinkSpeed = double.IsFinite(sinkSettings.Speed) ? Math.Clamp(sinkSettings.Speed, 0.1, 4.0) : 1.0;
            double sinkPhase = entry.AdvanceIndependentPhase(delta, sinkSpeed);
            _sinkWorkingFrame.Fill(Rgb.Black);
            try
            {
                sinkEffect.Render(_sinkWorkingFrame, new EffectContext(sinkPhase, now, delta, sinkSettings, activeAudio, _pressesScratch) { Screen = screen });
            }
            catch (Exception ex) { LastError = ex.Message; }
            return entry.TryQueueFrame(_sinkWorkingFrame.Cells, effectiveBrightness, now, keepAlive, stateVersion, syncDispatch);
        }

        // SyncWithKeyboard
        if (idleDimmed)
        {
            return entry.TryQueueFrame(_workingFrame.Cells, brightnessPercent: 0, now, keepAlive, stateVersion, syncDispatch);
        }

        if (currentEffect is KeyboardEffect kbEffect && entry.Sink.SupportsHardwareEffects)
        {
            int speedPct = Math.Clamp((int)Math.Round((settings.Speed - 0.1) / 3.9 * 100.0), 0, 100);
            var hwColor = kbEffect.UsesColor ? settings.Color : Rgb.Black;
            return entry.TryQueueHardware(
                (int)kbEffect.Effect,
                isBuiltInEffect: true,
                hwColor,
                speedPct,
                effectiveBrightness,
                hwDirection,
                hwRandom,
                now,
                stateVersion,
                syncDispatch);
        }

        return entry.TryQueueFrame(_workingFrame.Cells, effectiveBrightness, now, keepAlive, stateVersion, syncDispatch);
    }

    bool HasKeyboardSinkDrivingEffect_NoLock()
    {
        if (_sinks.Count == 0) return true;
        foreach (var entry in _sinks.Values)
        {
            if (entry.Config.SyncMode == LightingSinkSyncMode.SyncWithKeyboard)
                return true;
        }
        return false;
    }

    bool HasIndependentSoftwareEffect_NoLock(bool includeStatic)
    {
        foreach (var entry in _sinks.Values)
        {
            if (entry.Config.SyncMode != LightingSinkSyncMode.IndependentSoftwareEffect
                || entry.Config.SoftwareEffect is not { } fx)
                continue;
            if (includeStatic || HasContinuousEffect(fx))
                return true;
        }
        return false;
    }

    bool HasKeyboardContinuousWork_NoLock() =>
        HasKeyboardSinkDrivingEffect_NoLock() && HasContinuousWork(_effect, _overlay, false);

    bool HasAnyContinuousWork_NoLock(bool idleDimmed)
    {
        if (idleDimmed) return false;
        if (HasKeyboardSinkDrivingEffect_NoLock() && HasContinuousWork(_effect, _overlay, false))
            return true;
        return HasIndependentSoftwareEffect_NoLock(includeStatic: false);
    }

    int ScreenFps_NoLock()
    {
        if (ScreenCaptureFactory == null || _displayOff || !_outputEnabled || _isIdleDimmed) return 0;
        int fps = 0;
        foreach (var entry in _sinks.Values)
        {
            var config = entry.Config;
            if ((config.BrightnessPercent ?? _brightnessPercent) <= 0) continue;
            var effect = config.SyncMode switch
            {
                LightingSinkSyncMode.SyncWithKeyboard => _effect,
                LightingSinkSyncMode.IndependentSoftwareEffect => config.SoftwareEffect,
                _ => null
            };
            if (effect?.Category == EffectCategory.Screen)
                fps = Math.Max(fps, entry.Sink.MaxTargetFps);
        }
        return Math.Min(fps, Math.Min(ScreenGrid.MaxFps, _targetFps));
    }

    int ResolveEffectiveRenderFps_NoLock()
    {
        int fps = _targetFps;
        if (_effect.Category == EffectCategory.Screen && _overlay == null && !HasIndependentSoftwareEffect_NoLock(false))
        {
            int screenFps = ScreenFps_NoLock();
            if (screenFps == 0) return Math.Min(fps, ScreenGrid.MaxFps);
            return _screen?.IsStill == true ? Math.Min(ScreenGrid.StillFps, screenFps) : screenFps;
        }
        if (_livePreviewOwners.Count > 0 || !_outputEnabled)
            return fps;

        // When no live UI preview is visible, cap render FPS to the fastest actively
        // software-streaming sink (keeping 60 FPS for per-key USB keyboards).
        int maxActiveSinkFps = 0;
        bool keyboardStreaming = HasContinuousWork(_effect, _overlay, _isIdleDimmed);

        foreach (var entry in _sinks.Values)
        {
            bool isStreaming = entry.Config.SyncMode switch
            {
                LightingSinkSyncMode.SyncWithKeyboard => keyboardStreaming,
                LightingSinkSyncMode.IndependentSoftwareEffect =>
                    !_isIdleDimmed && entry.Config.SoftwareEffect is { } fx && HasContinuousEffect(fx),
                _ => false
            };

            if (isStreaming && entry.Sink.MaxTargetFps > maxActiveSinkFps)
                maxActiveSinkFps = entry.Sink.MaxTargetFps;
        }

        return maxActiveSinkFps > 0 ? Math.Min(fps, maxActiveSinkFps) : fps;
    }

    static bool HasContinuousEffect(IEffect effect)
    {
        if (effect is KeyboardEffect) return false;
        if (effect is StaticEffect or PaintedEffect) return false;
        if (effect is AnimationEffect anim && (anim.PinnedFrame >= 0 || anim.Animation is null)) return false;
        return true;
    }

    static bool HasContinuousWork(IEffect effect, IEffect? overlay, bool idleDimmed)
    {
        if (idleDimmed) return false;
        if (overlay is not null && effect is not KeyboardEffect) return true;
        return HasContinuousEffect(effect);
    }

    bool NeedsAudio_NoLock()
    {
        if (_isIdleDimmed) return false;
        if (HasKeyboardSinkDrivingEffect_NoLock())
        {
            bool effectNeeds = _effect.UsesAudio && _effect is not KeyboardEffect;
            bool overlayNeeds = _overlay?.UsesAudio == true && _effect is not KeyboardEffect;
            if (effectNeeds || overlayNeeds) return true;
        }
        foreach (var entry in _sinks.Values)
        {
            if (entry.Config.SyncMode == LightingSinkSyncMode.IndependentSoftwareEffect
                && entry.Config.SoftwareEffect is { UsesAudio: true } and not KeyboardEffect)
                return true;
        }
        return false;
    }

    bool NeedsKeys_NoLock()
    {
        if (_isIdleDimmed) return false;
        if (HasKeyboardSinkDrivingEffect_NoLock())
        {
            bool effectNeeds = _effect.UsesKeys && _effect is not KeyboardEffect;
            bool overlayNeeds = _overlay?.UsesKeys == true && _effect is not KeyboardEffect;
            if (effectNeeds || overlayNeeds) return true;
        }
        foreach (var entry in _sinks.Values)
        {
            if (entry.Config.SyncMode == LightingSinkSyncMode.IndependentSoftwareEffect
                && entry.Config.SoftwareEffect is { UsesKeys: true } and not KeyboardEffect)
                return true;
        }
        return false;
    }

    IAudioSpectrum? GetActiveAudio()
    {
        lock (_stateLock)
        {
            if (_overrideAudio is not null) return _overrideAudio;
        }
        ReconcileHardwareTimeoutSuppression();
        lock (_lazyLock) return _ownedAudio;
    }

    /// <summary>Rebind typing input after standby, including a fallback Windows hook
    /// that may still exist in memory after Windows stopped delivering events.</summary>
    public void RefreshKeySourceAfterWake()
    {
        if (!_disposed && NeedsKeys)
            ReconcileLazyResources(refreshKeys: true);
    }

    void ReleaseKeySource_NoLock()
    {
        if (_ownedKeySource is null) return;
        _ownedKeySource.CellPressed -= OnKeySourceCellPressed;
        try { _ownedKeySource.Dispose(); }
        catch { }
        _ownedKeySource = null;
    }

    void ReconcileLazyResources(bool refreshKeys = false)
    {
        bool needAudio, needKeys;
        bool hasOverride;
        lock (_stateLock)
        {
            hasOverride = _overrideAudio is not null;
            needAudio = !hasOverride && NeedsAudio_NoLock();
            needKeys = NeedsKeys_NoLock();
        }

        ReconcileHardwareTimeoutSuppression();
        lock (_lazyLock)
        {
            if (needAudio && _ownedAudio is null)
            {
                try { _ownedAudio = _audioFactory(); }
                catch (Exception ex) { LastError = ex.Message; }
            }
            else if (!needAudio && _ownedAudio is not null)
            {
                try { _ownedAudio.Dispose(); }
                catch { }
                _ownedAudio = null;
            }

            if (refreshKeys || !needKeys)
                ReleaseKeySource_NoLock();
            if (needKeys && _ownedKeySource is null)
            {
                try
                {
                    var source = _keySourceFactory();
                    source.CellPressed += OnKeySourceCellPressed;
                    _ownedKeySource = source;
                }
                catch (Exception ex) { LastError = ex.Message; }
            }
        }
    }

    void ReleaseLazyResources()
    {
        ReleaseScreen();
        ReconcileHardwareTimeoutSuppression();
        lock (_lazyLock)
        {
            if (_ownedAudio is not null)
            {
                try { _ownedAudio.Dispose(); }
                catch { }
                _ownedAudio = null;
            }
            ReleaseKeySource_NoLock();
        }
    }

    void ReconcileHardwareTimeoutSuppression()
    {
        bool shouldSuppress;
        bool changed = false;
        lock (_stateLock)
        {
            shouldSuppress = _running && _idleTimeoutSeconds > 0 && HasKeyboardContinuousWork_NoLock();
            if (shouldSuppress != _lastHardwareTimeoutSuppressed)
            {
                _lastHardwareTimeoutSuppressed = shouldSuppress;
                changed = true;
            }
        }
        if (changed)
            HardwareTimeoutSuppressionChanged?.Invoke(shouldSuppress);
    }

    void OnKeySourceCellPressed(int cell)
    {
        WakeFromInput();
        NotifyKeyPress(cell);
    }

    void InvalidateAllSinks_NoLock()
    {
        foreach (var entry in _sinks.Values) entry.Invalidate();
    }

    void EnsureSinkSnapshot_NoLock()
    {
        if (!_sinkSnapshotDirty) return;
        _sinkSnapshot.Clear();
        _sinkSnapshot.AddRange(_sinks.Values);
        _sinkSnapshotDirty = false;
    }

    void Wake()
    {
        if (_disposed) return;
        try { _wake.Set(); }
        catch (ObjectDisposedException) { }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        lock (_stateLock)
        {
            foreach (var entry in _sinks.Values) entry.CancelPending();
        }
        Stop();
        lock (_stateLock)
        {
            _sinks.Clear();
            _sinkSnapshot.Clear();
        }
        _wake.Dispose();
    }

    /// <summary>
    /// Per-sink rate limiter, unchanged-frame filter, and non-blocking latest-frame mailbox.
    /// </summary>
    sealed class SinkEntry
    {
        enum PendingKind { None, Frame, Static, Hardware, Off }

        readonly UnifiedLightingEngine _owner;
        readonly object _mailboxLock = new();
        readonly WaitCallback _drainCallback;
        readonly ManualResetEventSlim _idleEvent = new(true);

        readonly Rgb[] _lastSentCells = new Rgb[Frame.CellCount];
        readonly Rgb[] _stagingCells = new Rgb[Frame.CellCount];
        readonly Rgb[] _workerCells = new Rgb[Frame.CellCount];

        bool _hasLastFrame;
        int _lastBrightness = -1;
        double _lastSendAtSeconds = double.NegativeInfinity;
        double _nextAllowedAtSeconds = double.NegativeInfinity;

        (int ModeId, bool IsBuiltInEffect, Rgb Color, int Speed, int Brightness, int Direction, bool RandomColors)? _lastHardware;
        (int Brightness, Rgb[] Colors)? _lastStatic;
        bool _lastOff;
        double _independentPhaseSeconds;

        PendingKind _pendingKind;
        int _pendingBrightness;
        Rgb[]? _pendingStaticColors;
        (int ModeId, bool IsBuiltInEffect, Rgb Color, int Speed, int Brightness, int Direction, bool RandomColors) _pendingHardware;
        ulong _sendSequence;
        double _dispatchedAtSeconds;
        int _consecutiveFailures;
        bool _workerActive;
        bool _cancelled;

        private const int MaxRetryAttempts = 5;
        private const int MaxSlowRecoveryAttempts = 12;
        private const double SlowRecoveryIntervalSeconds = 5.0;

        public ILightingTransportSink Sink { get; }
        public LightingSinkConfig Config { get; set; }

        public SinkEntry(UnifiedLightingEngine owner, ILightingTransportSink sink, LightingSinkConfig config)
        {
            _owner = owner;
            Sink = sink;
            Config = config;
            _drainCallback = _ => DrainLoop();
        }

        private bool HasAnyLastState => _hasLastFrame || _lastStatic is not null || _lastHardware is not null || _lastOff;

        private bool ShouldRateLimit_NoLock(double now, double minInterval, out double retryAt)
        {
            if (!(HasAnyLastState || (_consecutiveFailures > 0 && _consecutiveFailures <= MaxRetryAttempts + MaxSlowRecoveryAttempts)))
            {
                retryAt = 0;
                return false;
            }

            // Allow sub-tick wakeup/render jitter (15% of interval, up to 2.5 ms) during healthy
            // streaming so an engine running at Sink.MaxTargetFps does not suffer beat-frequency drops.
            double jitterTolerance = _consecutiveFailures == 0
                ? Math.Min(0.0025, minInterval * 0.15)
                : 0.0;
            if (now + jitterTolerance < _nextAllowedAtSeconds)
            {
                retryAt = _nextAllowedAtSeconds;
                return true;
            }

            retryAt = 0;
            return false;
        }

        private void AdvanceRateWindow_NoLock(double now, double minInterval)
        {
            double nextGrid = _nextAllowedAtSeconds + minInterval;
            _nextAllowedAtSeconds = nextGrid >= now + minInterval * 0.25 && nextGrid <= now + minInterval * 1.25
                ? nextGrid
                : now + minInterval;
        }

        public void Invalidate()
        {
            lock (_mailboxLock)
            {
                _hasLastFrame = false;
                _lastBrightness = -1;
                _lastHardware = null;
                _lastStatic = null;
                _lastOff = false;
                _consecutiveFailures = 0;
            }
        }

        public void CancelPending()
        {
            lock (_mailboxLock)
            {
                _cancelled = true;
                _pendingKind = PendingKind.None;
            }
        }

        public bool WaitIdle(int timeoutMs) => _idleEvent.Wait(timeoutMs);

        public double? TryQueueFrame(
            ReadOnlySpan<Rgb> frameCells,
            int brightnessPercent,
            double now,
            TimeSpan keepAlive,
            long stateVersion,
            bool syncDispatch)
        {
            bool shouldSend;
            ulong seq;
            lock (_mailboxLock)
            {
                if (_cancelled) return null;
                bool keepAliveDue = keepAlive > TimeSpan.Zero && (now - _lastSendAtSeconds) >= keepAlive.TotalSeconds;
                bool changed = !_hasLastFrame
                    || _lastBrightness != brightnessPercent
                    || !frameCells.SequenceEqual(_lastSentCells);
                shouldSend = changed || keepAliveDue;
                if (!shouldSend) return null;

                double minInterval = 1.0 / Math.Max(1, Sink.MaxTargetFps);
                if (ShouldRateLimit_NoLock(now, minInterval, out double retryAt))
                    return retryAt;

                // Coalesce: overwrite staging buffer in-place if worker is busy.
                frameCells.CopyTo(_stagingCells);
                _pendingKind = PendingKind.Frame;
                _pendingBrightness = brightnessPercent;

                // Update last-known optimistically so unchanged ticks don't double-queue; reverted if delivery fails.
                frameCells.CopyTo(_lastSentCells);
                _lastBrightness = brightnessPercent;
                _hasLastFrame = true;
                _lastHardware = null;
                _lastStatic = null;
                _lastOff = false;
                _lastSendAtSeconds = now;
                AdvanceRateWindow_NoLock(now, minInterval);
                seq = ++_sendSequence;
                _dispatchedAtSeconds = now;

                if (syncDispatch)
                {
                    _pendingKind = PendingKind.None;
                }
                else if (!_workerActive)
                {
                    _workerActive = true;
                    _idleEvent.Reset();
                    ThreadPool.UnsafeQueueUserWorkItem(_drainCallback, null);
                }
            }

            if (syncDispatch)
            {
                bool ok = false;
                try { ok = Sink.ApplyFrame(frameCells, brightnessPercent); }
                catch (Exception ex) { _owner.LastError = ex.Message; }
                CompleteDelivery(seq, ok, now);
            }
            return null;
        }

        public double AdvanceIndependentPhase(double delta, double speed) =>
            _independentPhaseSeconds += delta * speed;

        private static bool ColorsEqual(Rgb[] cached, IReadOnlyList<Rgb> incoming)
        {
            if (cached.Length != incoming.Count) return false;
            for (int i = 0; i < cached.Length; i++)
            {
                if (cached[i] != incoming[i]) return false;
            }
            return true;
        }

        public double? TryQueueStatic(IReadOnlyList<Rgb> colors, int brightnessPercent, double now, long stateVersion, bool syncDispatch)
        {
            ulong seq;
            Rgb[] copy;
            lock (_mailboxLock)
            {
                if (_cancelled) return null;
                if (_lastStatic is { } prev && prev.Brightness == brightnessPercent && ColorsEqual(prev.Colors, colors))
                    return null;

                double minInterval = 1.0 / Math.Max(1, Sink.MaxTargetFps);
                if (ShouldRateLimit_NoLock(now, minInterval, out double retryAt))
                    return retryAt;

                copy = colors as Rgb[] ?? colors.ToArray();
                if (ReferenceEquals(copy, _owner._singleStaticScratch))
                    copy = [colors[0]];

                _pendingKind = PendingKind.Static;
                _pendingStaticColors = copy;
                _pendingBrightness = brightnessPercent;
                _lastStatic = (brightnessPercent, copy);
                _hasLastFrame = false;
                _lastHardware = null;
                _lastOff = false;
                _lastSendAtSeconds = now;
                AdvanceRateWindow_NoLock(now, minInterval);
                seq = ++_sendSequence;
                _dispatchedAtSeconds = now;

                if (syncDispatch)
                {
                    _pendingKind = PendingKind.None;
                }
                else if (!_workerActive)
                {
                    _workerActive = true;
                    _idleEvent.Reset();
                    ThreadPool.UnsafeQueueUserWorkItem(_drainCallback, null);
                }
            }

            if (syncDispatch)
            {
                bool ok = false;
                try { ok = Sink.ApplyStatic(copy, brightnessPercent); }
                catch (Exception ex) { _owner.LastError = ex.Message; }
                CompleteDelivery(seq, ok, now);
            }
            return null;
        }

        public double? TryQueueHardware(
            int modeId, bool isBuiltInEffect, Rgb color, int speedPercent, int brightnessPercent, int direction, bool randomColors,
            double now, long stateVersion, bool syncDispatch)
        {
            var request = (modeId, isBuiltInEffect, color, speedPercent, brightnessPercent, direction, randomColors);
            ulong seq;
            lock (_mailboxLock)
            {
                if (_cancelled) return null;
                if (_lastHardware == request) return null;

                double minInterval = 1.0 / Math.Max(1, Sink.MaxTargetFps);
                if (ShouldRateLimit_NoLock(now, minInterval, out double retryAt))
                    return retryAt;

                _pendingKind = PendingKind.Hardware;
                _pendingHardware = request;
                _lastHardware = request;
                _hasLastFrame = false;
                _lastStatic = null;
                _lastOff = false;
                _lastSendAtSeconds = now;
                AdvanceRateWindow_NoLock(now, minInterval);
                seq = ++_sendSequence;
                _dispatchedAtSeconds = now;

                if (syncDispatch)
                {
                    _pendingKind = PendingKind.None;
                }
                else if (!_workerActive)
                {
                    _workerActive = true;
                    _idleEvent.Reset();
                    ThreadPool.UnsafeQueueUserWorkItem(_drainCallback, null);
                }
            }

            if (syncDispatch)
            {
                bool ok = false;
                try
                {
                    ok = isBuiltInEffect
                        ? Sink.ApplyBuiltInHardwareEffect((BuiltInEffect)modeId, color, speedPercent, brightnessPercent, direction, randomColors)
                        : Sink.ApplyHardwareEffect(modeId, color, speedPercent, brightnessPercent, direction, randomColors);
                }
                catch (Exception ex) { _owner.LastError = ex.Message; }
                CompleteDelivery(seq, ok, now);
            }
            return null;
        }

        public double? TryQueueOff(double now, long stateVersion, bool syncDispatch)
        {
            ulong seq;
            lock (_mailboxLock)
            {
                if (_cancelled || _lastOff) return null;
                double minInterval = 1.0 / Math.Max(1, Sink.MaxTargetFps);
                if (ShouldRateLimit_NoLock(now, minInterval, out double retryAt))
                    return retryAt;

                _pendingKind = PendingKind.Off;
                _lastOff = true;
                _hasLastFrame = false;
                _lastHardware = null;
                _lastStatic = null;
                _lastSendAtSeconds = now;
                AdvanceRateWindow_NoLock(now, minInterval);
                seq = ++_sendSequence;
                _dispatchedAtSeconds = now;

                if (syncDispatch)
                {
                    _pendingKind = PendingKind.None;
                }
                else if (!_workerActive)
                {
                    _workerActive = true;
                    _idleEvent.Reset();
                    ThreadPool.UnsafeQueueUserWorkItem(_drainCallback, null);
                }
            }

            if (syncDispatch)
            {
                bool ok = false;
                try { ok = Sink.ApplyStatic(BlackSingleLed, 0); }
                catch (Exception ex) { _owner.LastError = ex.Message; }
                CompleteDelivery(seq, ok, now);
            }
            return null;
        }

        private bool CompleteDelivery(ulong seq, bool ok, double? completedAtSeconds = null)
        {
            bool shouldWake = false;
            lock (_mailboxLock)
            {
                if (_cancelled) return false;
                if (ok)
                {
                    _consecutiveFailures = 0;
                    if (completedAtSeconds is double doneAt && doneAt > _dispatchedAtSeconds)
                    {
                        double minInterval = 1.0 / Math.Max(1, Sink.MaxTargetFps);
                        // Leave a short MCU recovery gap after slow multi-report USB transfers complete.
                        if (doneAt - _dispatchedAtSeconds >= minInterval * 0.5)
                        {
                            double recoveryGap = Math.Max(0.004, minInterval * 0.25);
                            _nextAllowedAtSeconds = Math.Max(_nextAllowedAtSeconds, doneAt + recoveryGap);
                        }
                    }
                    return false;
                }

                if (_pendingKind != PendingKind.None || _sendSequence != seq)
                    return false;

                _consecutiveFailures++;
                _hasLastFrame = false;
                _lastBrightness = -1;
                _lastHardware = null;
                _lastStatic = null;
                _lastOff = false;

                if (_consecutiveFailures <= MaxRetryAttempts)
                {
                    double failureNow = completedAtSeconds ?? _owner._clockSeconds();
                    double backoff = Math.Min(1.0, 0.05 * (1 << (_consecutiveFailures - 1)));
                    _nextAllowedAtSeconds = Math.Max(_nextAllowedAtSeconds, failureNow + backoff);
                    shouldWake = true;
                }
                else if (_consecutiveFailures <= MaxRetryAttempts + MaxSlowRecoveryAttempts)
                {
                    // Continue slow periodic recovery (every 5s up to ~1 min) so non-continuous effects recover after temporary disconnects/sleep.
                    double failureNow = completedAtSeconds ?? _owner._clockSeconds();
                    _nextAllowedAtSeconds = Math.Max(_nextAllowedAtSeconds, failureNow + SlowRecoveryIntervalSeconds);
                    shouldWake = true;
                }
            }

            if (shouldWake)
                _owner.Wake();
            return shouldWake;
        }

        void DrainLoop()
        {
            while (true)
            {
                PendingKind kind;
                int brightness;
                Rgb[]? staticColors;
                (int ModeId, bool IsBuiltInEffect, Rgb Color, int Speed, int Brightness, int Direction, bool RandomColors) hw;
                ulong seq;

                lock (_mailboxLock)
                {
                    if (_cancelled || _pendingKind == PendingKind.None)
                    {
                        _workerActive = false;
                        _idleEvent.Set();
                        return;
                    }

                    kind = _pendingKind;
                    brightness = _pendingBrightness;
                    staticColors = _pendingStaticColors;
                    hw = _pendingHardware;
                    seq = _sendSequence;
                    if (kind == PendingKind.Frame)
                        _stagingCells.CopyTo(_workerCells, 0);

                    _pendingKind = PendingKind.None;
                }

                bool ok = false;
                try
                {
                    ok = kind switch
                    {
                        PendingKind.Frame => Sink.ApplyFrame(_workerCells, brightness),
                        PendingKind.Static => Sink.ApplyStatic(staticColors ?? BlackSingleLed, brightness),
                        PendingKind.Hardware => hw.IsBuiltInEffect
                            ? Sink.ApplyBuiltInHardwareEffect((BuiltInEffect)hw.ModeId, hw.Color, hw.Speed, hw.Brightness, hw.Direction, hw.RandomColors)
                            : Sink.ApplyHardwareEffect(hw.ModeId, hw.Color, hw.Speed, hw.Brightness, hw.Direction, hw.RandomColors),
                        PendingKind.Off => Sink.ApplyStatic(BlackSingleLed, 0),
                        _ => true,
                    };
                }
                catch (Exception ex)
                {
                    _owner.LastError = ex.Message;
                    ok = false;
                }
                CompleteDelivery(seq, ok, _owner._clockSeconds());
            }
        }
    }
}
