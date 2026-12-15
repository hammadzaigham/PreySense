using System;

namespace PreySense.Core.Hardware;

/// <summary>
/// Pure selection rules for Direct EC thermal telemetry versus MSR/NVIDIA/WMI fallbacks.
/// Keeps factory/reference concerns out of the hot path: EC CTMP/RPM are preferred when coherent;
/// WMI <c>GetGamingSysInfo</c> is only used for missing fan channels.
/// </summary>
public static class EcThermalTelemetrySelection
{
    /// <summary>Prefer MSR Intel CPU package temperature; fall back to verified ERAM CTMP, then WMI telemetry when unavailable.</summary>
    public static int? PreferCpuTemperature(EcThermalTelemetry? ec, int? packageTemperatureC, Func<int?>? wmiFallback = null)
    {
        if (packageTemperatureC is int packageTemp)
            return packageTemp;

        if (ec?.CpuTempC is int ecTemp)
            return ecTemp;

        if (wmiFallback is not null && wmiFallback() is int wmiTemp and > 0 and <= 125)
            return wmiTemp;

        return null;
    }

    /// <summary>
    /// Prefer NVIDIA GPU temperature when present. Fall back to EC GTMP only when the Direct EC
    /// snapshot already reported VGAF-active GTMP (EC zeroes GTMP while the dGPU sleeps).
    /// </summary>
    public static int? PreferGpuTemperature(int? nvidiaTemperatureC, EcThermalTelemetry? ec)
    {
        if (nvidiaTemperatureC is int nvidia and > 0)
            return nvidia;
        if (ec is { DgpuActive: true, GpuTempC: int gtmp and > 0 })
            return gtmp;
        return null;
    }

    /// <summary>
    /// Resolves whether a temperature-only GPU telemetry request can be satisfied directly from a
    /// firmware-qualified EC thermal snapshot without treating <c>VGAF=false</c> alone as
    /// <c>ConfirmedAsleep</c>. Returns <c>false</c> when the caller must fall back to passive
    /// Windows <c>CM_POWER_DATA</c> and native NVIDIA metrics.
    /// </summary>
    public static bool TrySelectQualifiedEcGpuTemperature(
        bool ecGpuTempQualified,
        bool gpuTemperatureOnly,
        EcThermalTelemetry? ec,
        out int gpuTempC)
    {
        if (ecGpuTempQualified &&
            gpuTemperatureOnly &&
            ec is { DgpuActive: true, GpuTempC: int gtmp and > 0 })
        {
            gpuTempC = gtmp;
            return true;
        }

        gpuTempC = 0;
        return false;
    }

    /// <summary>
    /// Resolve CPU/GPU fan RPMs from a coherent EC snapshot, calling <paramref name="wmiFallback"/>
    /// only for channels that remain missing. Returns whether any EC channel was used and whether
    /// WMI was invoked.
    /// </summary>
    public static FanRpmSelection PreferFanRpms(
        EcThermalTelemetry? ec,
        bool wantCpu,
        bool wantGpu,
        Func<bool, bool, (int? Cpu, int? Gpu)> wmiFallback)
    {
        ArgumentNullException.ThrowIfNull(wmiFallback);

        int? cpu = null;
        int? gpu = null;
        bool usedEc = false;

        if (ec is { } thermal)
        {
            if (wantCpu && thermal.CpuRpm is int cpuRpm)
            {
                cpu = cpuRpm;
                usedEc = true;
            }

            if (wantGpu && thermal.GpuRpm is int gpuRpm)
            {
                gpu = gpuRpm;
                usedEc = true;
            }
        }

        bool needCpu = wantCpu && cpu is null;
        bool needGpu = wantGpu && gpu is null;
        bool usedWmi = false;
        if (needCpu || needGpu)
        {
            var wmi = wmiFallback(needCpu, needGpu);
            if (needCpu)
                cpu = wmi.Cpu;
            if (needGpu)
                gpu = wmi.Gpu;
            usedWmi = true;
        }

        return new FanRpmSelection(cpu, gpu, usedEc, usedWmi);
    }

    public readonly record struct FanRpmSelection(int? CpuRpm, int? GpuRpm, bool UsedEc, bool UsedWmi);
}
