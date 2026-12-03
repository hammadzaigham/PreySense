using PreySense.Gpu;

namespace PreySense.Mode;

/// <summary>
/// How Software fan control should treat the GPU temperature channel.
/// Auto and Firmware modes do not use this policy.
/// </summary>
public enum SoftwareGpuThermalPolicy
{
    /// <summary>Use the measured GPU temperature in the cooling-demand calculation.</summary>
    UseMeasuredTemperature = 0,

    /// <summary>
    /// dGPU is confirmed asleep or intentionally idle-suppressed. Exclude GPU temperature from demand;
    /// both fans follow the CPU position on the paired curves.
    /// </summary>
    ExcludeAsleep = 1,

    /// <summary>
    /// GPU temperature is missing while sleep/idle-suppression is not confirmed.
    /// Conservatively substitute the CPU temperature for the GPU channel.
    /// </summary>
    FallbackToCpuTemperature = 2,

    /// <summary>
    /// Active dGPU temperature failed. Software may keep a short grace window, then restore Auto.
    /// </summary>
    ActiveSensorFailed = 3
}

/// <summary>Pure resolution of <see cref="SoftwareGpuThermalPolicy"/> from telemetry and passive power state.</summary>
public static class SoftwareGpuThermalPolicyResolver
{
    /// <summary>
    /// Resolves Software GPU thermal handling from NvidiaGpuControl sensor supply plus optional
    /// passive Windows CM_POWER_DATA (<paramref name="nvidiaDisplayInD0"/>).
    /// </summary>
    public static SoftwareGpuThermalPolicy Resolve(
        int? gpuTemperatureC,
        bool? nvidiaDisplayInD0,
        GpuSensorSupply sensorSupply = GpuSensorSupply.Unknown)
    {
        if (sensorSupply == GpuSensorSupply.ConfirmedAsleep || nvidiaDisplayInD0 == false)
            return SoftwareGpuThermalPolicy.ExcludeAsleep;

        if (sensorSupply == GpuSensorSupply.IdleSuppressed)
            return SoftwareGpuThermalPolicy.ExcludeAsleep;

        if (gpuTemperatureC is > 0 and <= 125 || sensorSupply == GpuSensorSupply.Measured)
            return SoftwareGpuThermalPolicy.UseMeasuredTemperature;

        if (sensorSupply == GpuSensorSupply.ActiveMissingTemperature)
            return SoftwareGpuThermalPolicy.ActiveSensorFailed;

        // Unknown power/API state with missing temperature: conservative CPU fallback, not sleep.
        return SoftwareGpuThermalPolicy.FallbackToCpuTemperature;
    }

    /// <summary>Convenience overload for non-nullable telemetry values such as <c>HardwareTelemetry.GpuTemp</c>.</summary>
    public static SoftwareGpuThermalPolicy Resolve(
        int gpuTemperatureC,
        bool? nvidiaDisplayInD0,
        GpuSensorSupply sensorSupply = GpuSensorSupply.Unknown) =>
        Resolve(gpuTemperatureC > 0 ? gpuTemperatureC : null, nvidiaDisplayInD0, sensorSupply);
}
