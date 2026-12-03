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
    /// dGPU is confirmed asleep. Exclude GPU temperature from demand entirely;
    /// both fans follow the CPU position on the paired curves.
    /// </summary>
    ExcludeAsleep = 1,

    /// <summary>
    /// GPU temperature is missing or failed while sleep is not confirmed.
    /// Conservatively substitute the CPU temperature for the GPU channel.
    /// </summary>
    FallbackToCpuTemperature = 2
}

/// <summary>Pure resolution of <see cref="SoftwareGpuThermalPolicy"/> from telemetry and passive power state.</summary>
public static class SoftwareGpuThermalPolicyResolver
{
    /// <summary>
    /// Resolves Software GPU thermal handling.
    /// <paramref name="nvidiaDisplayInD0"/> comes from passive Windows CM_POWER_DATA
    /// (<c>DeviceHelper.GetDisplayDevicePowerState</c>): <c>false</c> means confirmed not D0 (asleep),
    /// <c>true</c> means D0, and <c>null</c> means the adapter/power state is unavailable.
    /// </summary>
    public static SoftwareGpuThermalPolicy Resolve(int? gpuTemperatureC, bool? nvidiaDisplayInD0)
    {
        // Only confirmed non-D0 counts as asleep. A null power state must not be treated as sleep
        // (never use a raw `powerState != 1` check that collapses unknown into asleep).
        if (nvidiaDisplayInD0 == false)
            return SoftwareGpuThermalPolicy.ExcludeAsleep;

        if (gpuTemperatureC is > 0 and <= 125)
            return SoftwareGpuThermalPolicy.UseMeasuredTemperature;

        return SoftwareGpuThermalPolicy.FallbackToCpuTemperature;
    }

    /// <summary>Convenience overload for non-nullable telemetry values such as <c>HardwareTelemetry.GpuTemp</c>.</summary>
    public static SoftwareGpuThermalPolicy Resolve(int gpuTemperatureC, bool? nvidiaDisplayInD0) =>
        Resolve(gpuTemperatureC > 0 ? gpuTemperatureC : null, nvidiaDisplayInD0);
}
