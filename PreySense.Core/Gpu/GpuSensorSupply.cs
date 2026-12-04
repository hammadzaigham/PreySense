namespace PreySense.Gpu;

/// <summary>
/// Why GPU temperature is present or absent for Software fan demand.
/// Distinguishes confirmed sleep, intentional idle D0 sensor suppression, and genuine failure.
/// </summary>
public enum GpuSensorSupply
{
    /// <summary>Adapter/power/NVAPI state unavailable; do not treat as sleep or failure.</summary>
    Unknown = 0,

    /// <summary>A usable GPU temperature sample was obtained.</summary>
    Measured = 1,

    /// <summary>Passive Windows power data (or NVAPI) confirmed the dGPU is not in D0.</summary>
    ConfirmedAsleep = 2,

    /// <summary>
    /// dGPU is in D0 but NvidiaGpuControl intentionally skipped sensors (idle P-state, no user client).
    /// Missing temperature alone must not be treated as a sensor failure.
    /// </summary>
    IdleSuppressed = 3,

    /// <summary>dGPU is active for sampling but temperature could not be read.</summary>
    ActiveMissingTemperature = 4,

    /// <summary>Temperature-only EC source. An absent value does not establish GPU power state.</summary>
    EcTemperatureOnly = 5
}
