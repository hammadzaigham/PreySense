using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Mode;

namespace PreySense.Core.Hardware;

public readonly record struct CpuThermalLimitStatus(
    int? EffectiveCelsius, int? FactoryCelsius, bool CanWrite, bool Enabled, int? TargetCelsius, bool RequiresReset,
    int MinimumCelsius = CpuThermalLimitController.MinimumTargetCelsius, int? TjMaxCelsius = null);

public readonly record struct CpuThermalLimitResult(bool Succeeded, string Detail, CpuThermalLimitStatus? Status = null);

/// <summary>Owns the package TCC offset and its durable factory restoration state.</summary>
public sealed class CpuThermalLimitController(
    ICpuDriverBackend backend, ConfigurationService store, IntelTccTempMasks readMasks,
    IntelTccTempMasks? writeMasks, Func<string?> hardwareKey, Action<ulong?> publishReadback)
{
    public const int MinimumTargetCelsius = 60;
    private const uint PlatformInfoMsr = 0xCE;
    private const ulong ProgrammableOffsetBit = 1UL << 30;
    private readonly object _gate = new();
    private (bool Enabled, int? TargetCelsius)? _sessionRequest;

    public CpuThermalLimitStatus ReadStatus()
    {
        lock (_gate)
        {
            var saved = store.GetCpuThermalLimit();
            var request = _sessionRequest ?? (saved?.Enabled == true, saved?.TargetCelsius);
            bool requiresReset = request.Item1 || saved is { Enabled: true } or { RestorePending: true };
            var reading = Read(out ulong raw, out bool programmable);
            if (reading is not { } live)
                return new(null, null, false, request.Item1, request.Item2, requiresReset,
                    TjMaxCelsius: IntelCpuTemperature.DecodeTjMaxCelsius(raw));

            string? key = programmable ? hardwareKey() : null;
            var baseline = MatchBaseline(saved?.Baseline, key, live);
            int factory = baseline is null ? live.ActivationTemperatureCelsius : live.TjMaxCelsius - baseline.OffsetCelsius;
            return new(live.ActivationTemperatureCelsius, factory, key is not null,
                request.Item1, request.Item2, requiresReset, GetMinimumCelsius(live), live.TjMaxCelsius);
        }
    }

    public CpuThermalLimitResult Apply(bool enabled, int? targetCelsius, bool persist)
    {
        lock (_gate)
        {
            var saved = store.GetCpuThermalLimit() ?? new();
            return ApplyCore(saved, enabled, targetCelsius, persist, explicitRequest: true);
        }
    }

    public CpuThermalLimitResult? Reconcile()
    {
        lock (_gate)
        {
            var saved = store.GetCpuThermalLimit();
            if (_sessionRequest is null && saved is not { Enabled: true } && saved is not { RestorePending: true })
                return null;

            var request = _sessionRequest ?? (saved!.Enabled, saved.TargetCelsius);
            var result = ApplyCore(saved ?? new(), request.Item1, request.Item2, persist: false, explicitRequest: false);
            if (!result.Succeeded) AppLogger.Log($"CPU thermal limit reconciliation: {result.Detail}");
            return result;
        }
    }

    private CpuThermalLimitResult ApplyCore(CpuThermalLimitSettings saved, bool enabled, int? targetCelsius,
        bool persist, bool explicitRequest)
    {
        var reading = Read(out ulong raw, out bool programmable);
        if (reading is not { } live || !programmable || writeMasks is not { } masks || hardwareKey() is not { } key)
            return new(false, "The CPU thermal limit is not writable on the current hardware.");

        var baseline = MatchBaseline(saved.Baseline, key, live);
        if (baseline is null && enabled && explicitRequest)
            baseline = new(key, live.TjMaxCelsius, live.OffsetCelsius);
        if (baseline is null && !enabled && !saved.Enabled && !saved.RestorePending && _sessionRequest is not { Enabled: true })
        {
            if (persist) Save(new(TargetCelsius: targetCelsius));
            _sessionRequest = null;
            publishReadback(raw);
            return new(true, "The CPU thermal limit is already unmanaged.",
                new(live.ActivationTemperatureCelsius, live.ActivationTemperatureCelsius, true, false, targetCelsius,
                    false, GetMinimumCelsius(live), live.TjMaxCelsius));
        }
        if (baseline is null)
            return new(false, "The verified thermal limit baseline is unavailable for the current firmware.");

        int minimum = GetMinimumCelsius(live);
        if (enabled && (targetCelsius is not int target || target < minimum || target > live.TjMaxCelsius))
            return new(false, $"The CPU thermal limit must be between {minimum} and {live.TjMaxCelsius} °C.");
        int desiredOffset = enabled ? live.TjMaxCelsius - targetCelsius!.Value : baseline.OffsetCelsius;

        // Store the baseline before the first write, including temporary Apply, so startup can recover after an interruption.
        if (enabled && (saved.Baseline != baseline || !saved.RestorePending))
        {
            Save(saved with { Baseline = baseline, RestorePending = true });
            var current = Read(out raw, out programmable);
            if (current is not { } fresh || !programmable || fresh.TjMaxCelsius != live.TjMaxCelsius)
                return new(false, "CPU thermal-limit writability changed before the request was applied.");
            live = fresh;
        }

        var result = SetOffset(raw, live, masks, desiredOffset, baseline.OffsetCelsius);
        if (!result.Succeeded)
            return result;

        try
        {
            if (persist)
                Save(new(enabled, targetCelsius, baseline, RestorePending: enabled));
            else if (!enabled && !saved.Enabled && saved.RestorePending)
                Save(saved with { RestorePending = false });
        }
        catch (Exception ex)
        {
            bool restored = RestoreOffset(Math.Max(live.OffsetCelsius, baseline.OffsetCelsius), live.TjMaxCelsius, masks);
            return new(false, $"CPU thermal limit could not be saved. Rollback {(restored ? "confirmed" : "unverified")}: {ex.Message}");
        }

        if (explicitRequest)
            _sessionRequest = persist ? null : (enabled, targetCelsius);
        publishReadback(EncodeOffset(raw, masks, desiredOffset));
        return result with
        {
            Status = new CpuThermalLimitStatus(live.TjMaxCelsius - desiredOffset,
                live.TjMaxCelsius - baseline.OffsetCelsius, true, enabled, targetCelsius,
                enabled || (!persist && saved.Enabled), minimum, live.TjMaxCelsius)
        };
    }

    private CpuThermalLimitResult SetOffset(ulong raw, CpuProchotReadback.Snapshot live, IntelTccTempMasks masks,
        int desiredOffset, int factoryOffset)
    {
        if (live.OffsetCelsius == desiredOffset)
            return new(true, "CPU thermal limit confirmed.");

        ulong requested = EncodeOffset(raw, masks, desiredOffset);
        bool wrote = backend.WriteMsr(CpuProchotReadback.TemperatureTargetMsr, requested);
        bool verified = backend.ReadMsr(CpuProchotReadback.TemperatureTargetMsr, out ulong confirmed) && confirmed == requested;
        if (wrote && verified)
        {
            AppLogger.Log($"CPU thermal limit set to {live.TjMaxCelsius - desiredOffset} °C (verified).");
            return new(true, "CPU thermal limit applied and verified.");
        }

        bool restored = RestoreOffset(Math.Max(live.OffsetCelsius, factoryOffset), live.TjMaxCelsius, masks);
        return new(false, $"CPU thermal limit write was not verified. Rollback {(restored ? "confirmed" : "unverified")}.");
    }

    private bool RestoreOffset(int offset, int expectedTjMax, IntelTccTempMasks masks)
    {
        var reading = Read(out ulong raw, out bool programmable);
        if (reading is not { } live || live.TjMaxCelsius != expectedTjMax)
        {
            publishReadback(null);
            return false;
        }
        if (live.OffsetCelsius == offset)
        {
            publishReadback(raw);
            return true;
        }

        ulong restored = EncodeOffset(raw, masks, offset);
        if (programmable && backend.WriteMsr(CpuProchotReadback.TemperatureTargetMsr, restored) &&
            backend.ReadMsr(CpuProchotReadback.TemperatureTargetMsr, out ulong confirmed) && confirmed == restored)
        {
            publishReadback(confirmed);
            return true;
        }
        publishReadback(null);
        return false;
    }

    private CpuProchotReadback.Snapshot? Read(out ulong raw, out bool programmable)
    {
        raw = 0;
        programmable = false;
        if (!backend.IsInitialized || !backend.ReadMsr(CpuProchotReadback.TemperatureTargetMsr, out raw))
        {
            raw = 0;
            return null;
        }
        var reading = CpuProchotReadback.TryDecode(raw, readMasks);
        programmable = writeMasks is { } masks && masks == readMasks && reading is { Locked: false } &&
            backend.ReadMsr(PlatformInfoMsr, out ulong info) && (info & ProgrammableOffsetBit) != 0;
        return reading;
    }

    private static CpuThermalLimitBaseline? MatchBaseline(CpuThermalLimitBaseline? baseline, string? key,
        CpuProchotReadback.Snapshot live) => key is not null && baseline is not null && baseline.HardwareKey == key &&
        baseline.TjMaxCelsius == live.TjMaxCelsius && baseline.OffsetCelsius >= 0 &&
        baseline.OffsetCelsius <= live.TccOffsetMask && live.TjMaxCelsius - baseline.OffsetCelsius >= CpuProchotReadback.MinThermalCelsius
        ? baseline : null;

    private static ulong EncodeOffset(ulong raw, IntelTccTempMasks masks, int offset) =>
        (raw & ~((ulong)masks.TccOffset << 24)) | ((ulong)offset << 24);

    private static int GetMinimumCelsius(CpuProchotReadback.Snapshot live) =>
        Math.Max(MinimumTargetCelsius, live.TjMaxCelsius - (int)live.TccOffsetMask);

    private void Save(CpuThermalLimitSettings settings) => store.Update(cfg => cfg.Tuning.CpuThermalLimit = settings);
}
