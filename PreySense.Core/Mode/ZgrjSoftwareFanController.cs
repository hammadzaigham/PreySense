using System;
using System.Collections.Generic;
using PreySense.Core.Hardware;

namespace PreySense.Mode;

/// <summary>
/// Transport abstraction for applying and restoring 11-stage ZGRJ XRAM fan tables.
/// </summary>
public interface IZgrjFanTableTransport
{
    bool EnsureAutoFanMode();
    bool TryApplyStageTargets(byte wmiMode, IReadOnlyList<CompassFanStage> stages, out string detail);
    bool TryRestoreFactoryTable(byte wmiMode, out string detail);
}

/// <summary>
/// Live hardware <see cref="IZgrjFanTableTransport"/> backed by <see cref="CompassFanController"/>
/// and <see cref="CompassFanTableCompiler"/>.
/// </summary>
public sealed class CompassZgrjFanTableTransport : IZgrjFanTableTransport
{
    private readonly Func<PreySenseDriverBackend?> _getBackend;
    private readonly Func<FanReferenceIdentity?> _getIdentity;
    private readonly Func<bool> _ensureAutoFanMode;

    public CompassZgrjFanTableTransport(
        Func<PreySenseDriverBackend?> getBackend,
        Func<FanReferenceIdentity?> getIdentity,
        Func<bool> ensureAutoFanMode)
    {
        _getBackend = getBackend ?? throw new ArgumentNullException(nameof(getBackend));
        _getIdentity = getIdentity ?? throw new ArgumentNullException(nameof(getIdentity));
        _ensureAutoFanMode = ensureAutoFanMode ?? throw new ArgumentNullException(nameof(ensureAutoFanMode));
    }

    public bool EnsureAutoFanMode() => _ensureAutoFanMode();

    public bool TryApplyStageTargets(byte wmiMode, IReadOnlyList<CompassFanStage> stages, out string detail)
    {
        byte[] table110 = CompassFanTableCompiler.Compile(stages);
        bool ok = CompassFanController.TryApplyTable(_getBackend(), _getIdentity(), wmiMode, table110, out var result);
        detail = result.Detail;
        return ok;
    }

    public bool TryRestoreFactoryTable(byte wmiMode, out string detail)
    {
        bool ok = CompassFanController.TryRestoreFactoryTable(_getBackend(), _getIdentity(), wmiMode, out var result);
        detail = result.Detail;
        return ok;
    }
}

public readonly record struct ZgrjSoftwareApplyResult(
    bool Succeeded,
    bool WroteHardware,
    int CpuTargetRpm,
    int GpuTargetRpm,
    int Stage,
    string Detail);

/// <summary>
/// Coordinates PHN16-71 (ZGRJ) Software Custom fan control by evaluating <see cref="FanCurveFollower"/>
/// on the master telemetry tick and regulating absolute RPM via the EC's autonomous closed-loop
/// tachometer feedback in Auto mode (<c>0x0800..0x086D</c>).
/// </summary>
public sealed class ZgrjSoftwareFanController
{
    private readonly object _gate = new();
    private readonly IZgrjFanTableTransport _transport;
    private bool _tableOwned;
    private byte _ownedMode = 0xFF;
    private int? _lastAppliedCpuRpm;
    private int? _lastAppliedGpuRpm;

    public ZgrjSoftwareFanController(IZgrjFanTableTransport transport)
    {
        _transport = transport ?? throw new ArgumentNullException(nameof(transport));
    }

    public bool IsTableOwned
    {
        get { lock (_gate) return _tableOwned; }
    }

    public byte? OwnedMode
    {
        get { lock (_gate) return _tableOwned ? _ownedMode : null; }
    }

    public (int? CpuRpm, int? GpuRpm) LastAppliedTargets
    {
        get { lock (_gate) return (_lastAppliedCpuRpm, _lastAppliedGpuRpm); }
    }

    /// <summary>
    /// Builds an 11-stage ZGRJ table with uniform <paramref name="cpuTargetRpm"/> and
    /// <paramref name="gpuTargetRpm"/> across stages 0..10 while preserving all factory
    /// temperature thresholds and transition counters for <paramref name="wmiMode"/>.
    /// </summary>
    public static IReadOnlyList<CompassFanStage> BuildUniformTargetStages(
        byte wmiMode,
        int cpuTargetRpm,
        int gpuTargetRpm,
        int minCpuRpm,
        int maxCpuRpm,
        int minGpuRpm,
        int maxGpuRpm)
    {
        int clampedCpu = Math.Clamp(cpuTargetRpm, Math.Max(0, minCpuRpm), Math.Max(minCpuRpm, maxCpuRpm));
        int clampedGpu = Math.Clamp(gpuTargetRpm, Math.Max(0, minGpuRpm), Math.Max(minGpuRpm, maxGpuRpm));
        var baseline = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(wmiMode)];
        var stages = new CompassFanStage[baseline.Count];
        for (int i = 0; i < baseline.Count; i++)
        {
            var src = baseline[i];
            stages[i] = src with
            {
                CpuTargetRpm = clampedCpu,
                GpuTargetRpm = clampedGpu
            };
        }
        return Array.AsReadOnly(stages);
    }

    /// <summary>
    /// Evaluates the Software Custom curve and applies the resulting absolute RPM targets to the
    /// live ZGRJ XRAM table only when the active mode or target RPMs have changed.
    /// </summary>
    public ZgrjSoftwareApplyResult ApplyCurveTick(
        byte wmiMode,
        int cpuTemp,
        int gpuTemp,
        FanCurveProfile profile,
        FanCurveFollower follower,
        FanHardwareCapabilities capabilities,
        long nowMs = 0,
        SoftwareGpuThermalPolicy gpuThermalPolicy = SoftwareGpuThermalPolicy.FallbackToCpuTemperature,
        bool preserveCoolingDemand = false)
    {
        ArgumentNullException.ThrowIfNull(profile);
        ArgumentNullException.ThrowIfNull(follower);
        ArgumentNullException.ThrowIfNull(capabilities);

        int minCpu = capabilities.SelectableSoftwareMinRpm(gpu: false);
        int maxCpu = capabilities.SelectableMaxRpm(gpu: false);
        int minGpu = capabilities.SelectableSoftwareMinRpm(gpu: true);
        int maxGpu = capabilities.SelectableMaxRpm(gpu: true);

        var (cpuRpm, gpuRpm, stage) = follower.EvaluateAbsoluteRpmProfile(
            cpuTemp, gpuTemp, profile, minCpu, maxCpu, minGpu, maxGpu, nowMs, gpuThermalPolicy);

        lock (_gate)
        {
            if (_tableOwned && _ownedMode == wmiMode)
            {
                if (preserveCoolingDemand)
                {
                    cpuRpm = Math.Max(cpuRpm, _lastAppliedCpuRpm ?? cpuRpm);
                    gpuRpm = Math.Max(gpuRpm, _lastAppliedGpuRpm ?? gpuRpm);
                }

                if (_lastAppliedCpuRpm == cpuRpm && _lastAppliedGpuRpm == gpuRpm)
                    return new(true, false, cpuRpm, gpuRpm, stage, "Target RPM unchanged; skipped EC write.");
            }

            if (!_transport.EnsureAutoFanMode())
            {
                InvalidateUnsafe();
                return new(false, false, cpuRpm, gpuRpm, stage, "Could not ensure Auto fan mode for ZGRJ closed-loop regulation.");
            }

            var stages = BuildUniformTargetStages(wmiMode, cpuRpm, gpuRpm, minCpu, maxCpu, minGpu, maxGpu);
            if (!_transport.TryApplyStageTargets(wmiMode, stages, out string detail))
            {
                InvalidateUnsafe();
                return new(false, false, cpuRpm, gpuRpm, stage, detail);
            }

            _tableOwned = true;
            _ownedMode = wmiMode;
            _lastAppliedCpuRpm = cpuRpm;
            _lastAppliedGpuRpm = gpuRpm;
            return new(true, true, cpuRpm, gpuRpm, stage, detail);
        }
    }

    /// <summary>
    /// Restores the factory table if Software Custom currently owns the live XRAM table for
    /// <paramref name="currentMode"/>. If the EC has already switched modes, clears stale ownership.
    /// </summary>
    public bool TryReleaseToAutoOrMax(byte currentMode, out string detail)
    {
        lock (_gate)
        {
            if (!_tableOwned)
            {
                detail = "ZGRJ Software Custom does not own the live EC table.";
                return true;
            }

            if (_ownedMode != currentMode)
            {
                InvalidateUnsafe();
                detail = "Power mode changed in firmware; cleared stale ZGRJ Software ownership.";
                return true;
            }

            _ = _transport.EnsureAutoFanMode();
            if (_transport.TryRestoreFactoryTable(currentMode, out detail))
            {
                InvalidateUnsafe();
                return true;
            }

            return false;
        }
    }

    public void OnEnteredFirmwareCustom()
    {
        lock (_gate) InvalidateUnsafe();
    }

    public void OnModeChanged(byte newMode)
    {
        lock (_gate)
        {
            if (_tableOwned && _ownedMode != newMode)
                InvalidateUnsafe();
        }
    }

    public bool OnSuspend(byte currentMode, out string detail) =>
        TryReleaseToAutoOrMax(currentMode, out detail);

    public void OnResume()
    {
        lock (_gate) InvalidateUnsafe();
    }

    public bool OnShutdown(byte currentMode, out string detail) =>
        TryReleaseToAutoOrMax(currentMode, out detail);

    public void Invalidate()
    {
        lock (_gate) InvalidateUnsafe();
    }

    private void InvalidateUnsafe()
    {
        _tableOwned = false;
        _ownedMode = 0xFF;
        _lastAppliedCpuRpm = null;
        _lastAppliedGpuRpm = null;
    }
}
