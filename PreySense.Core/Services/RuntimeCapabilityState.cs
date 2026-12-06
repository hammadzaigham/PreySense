using PreySense.Core.Diagnostics;

namespace PreySense.Core.Services;

/// <summary>
/// Unified runtime capability availability state across PreySense Core and Frontend.
/// Keeps static hardware support and firmware write-qualification separate from runtime accessibility.
/// </summary>
public enum RuntimeCapabilityState
{
    /// <summary>Hardware/interface is absent or permanently unsupported/unqualified.</summary>
    Unavailable = 0,

    /// <summary>Hardware/interface is supported, but cannot be accessed or actuated right now (e.g., dGPU asleep, driver not ready, battery/inlet restriction, or detection in progress).</summary>
    TemporarilyInaccessible = 1,

    /// <summary>Hardware/interface is supported and currently accessible/actionable.</summary>
    Available = 2
}

/// <summary>
/// Separates (a) static hardware/interface support, (b) current runtime availability,
/// and (c) static firmware write qualification/evidence.
/// </summary>
public sealed record RuntimeCapabilityDescriptor(
    RuntimeCapabilityState State,
    bool IsSupportedHardware,
    bool IsWriteQualified,
    string? Reason = null,
    bool IsDetecting = false)
{
    public bool IsAvailable => State == RuntimeCapabilityState.Available;
    public bool IsTemporarilyInaccessible => State == RuntimeCapabilityState.TemporarilyInaccessible;
    public bool IsUnavailable => State == RuntimeCapabilityState.Unavailable;
    public bool IsPermanentlyUnsupported => !IsSupportedHardware && State == RuntimeCapabilityState.Unavailable && !IsDetecting;

    /// <summary>
    /// True when hardware is known/supported but runtime access failed transiently and should remain retryable.
    /// Permanently unsupported hardware returns false so it is not repeatedly probed.
    /// </summary>
    public bool CanRetryProbe => IsSupportedHardware && State == RuntimeCapabilityState.TemporarilyInaccessible;

    /// <summary>
    /// True only when hardware is supported, currently available, and write-qualified by a verified profile.
    /// </summary>
    public bool CanWrite => State == RuntimeCapabilityState.Available && IsSupportedHardware && IsWriteQualified;

    public static RuntimeCapabilityDescriptor Available(
        bool isWriteQualified = true,
        string? reason = null) =>
        new(RuntimeCapabilityState.Available, IsSupportedHardware: true, IsWriteQualified: isWriteQualified, Reason: reason, IsDetecting: false);

    public static RuntimeCapabilityDescriptor TemporarilyInaccessible(
        bool isSupportedHardware = true,
        bool isWriteQualified = false,
        string? reason = null,
        bool isDetecting = false) =>
        new(RuntimeCapabilityState.TemporarilyInaccessible, IsSupportedHardware: isSupportedHardware, IsWriteQualified: isWriteQualified, Reason: reason, IsDetecting: isDetecting);

    public static RuntimeCapabilityDescriptor Unavailable(
        bool isSupportedHardware = false,
        bool isWriteQualified = false,
        string? reason = null) =>
        new(RuntimeCapabilityState.Unavailable, IsSupportedHardware: isSupportedHardware, IsWriteQualified: isWriteQualified, Reason: reason, IsDetecting: false);
}

public static class RuntimeCapabilityMappings
{
    public static RuntimeCapabilityState ToRuntimeState(this CapabilitySupportState state) => state switch
    {
        CapabilitySupportState.Supported => RuntimeCapabilityState.Available,
        CapabilitySupportState.Unknown or CapabilitySupportState.Detecting => RuntimeCapabilityState.TemporarilyInaccessible,
        _ => RuntimeCapabilityState.Unavailable
    };

    public static RuntimeCapabilityDescriptor ToRuntimeCapability(
        this CapabilitySupportState state,
        bool isWriteQualified = true,
        string? reason = null) => state switch
    {
        CapabilitySupportState.Supported => RuntimeCapabilityDescriptor.Available(isWriteQualified, reason),
        CapabilitySupportState.Detecting => RuntimeCapabilityDescriptor.TemporarilyInaccessible(
            isSupportedHardware: false, isWriteQualified: false, reason: reason ?? "Detecting capability...", isDetecting: true),
        CapabilitySupportState.Unknown => RuntimeCapabilityDescriptor.TemporarilyInaccessible(
            isSupportedHardware: false, isWriteQualified: false, reason: reason ?? "Capability discovery pending.", isDetecting: false),
        _ => RuntimeCapabilityDescriptor.Unavailable(isSupportedHardware: false, isWriteQualified: false, reason: reason)
    };

    public static CapabilitySupportState ToCapabilitySupportState(this RuntimeCapabilityDescriptor descriptor)
    {
        if (descriptor.IsDetecting)
            return CapabilitySupportState.Detecting;
        return descriptor.State switch
        {
            RuntimeCapabilityState.Available => CapabilitySupportState.Supported,
            RuntimeCapabilityState.TemporarilyInaccessible => CapabilitySupportState.Unknown,
            _ => CapabilitySupportState.Unsupported
        };
    }

    public static RuntimeCapabilityState ToRuntimeState(this DiagnosticCapabilityStatus status) => status switch
    {
        DiagnosticCapabilityStatus.Supported => RuntimeCapabilityState.Available,
        DiagnosticCapabilityStatus.Unavailable or DiagnosticCapabilityStatus.Unknown => RuntimeCapabilityState.TemporarilyInaccessible,
        _ => RuntimeCapabilityState.Unavailable
    };

    public static DiagnosticCapabilityStatus ToDiagnosticStatus(this RuntimeCapabilityDescriptor descriptor)
    {
        if (descriptor.IsDetecting)
            return DiagnosticCapabilityStatus.Unknown;
        return descriptor.State switch
        {
            RuntimeCapabilityState.Available => DiagnosticCapabilityStatus.Supported,
            RuntimeCapabilityState.TemporarilyInaccessible => descriptor.IsSupportedHardware
                ? DiagnosticCapabilityStatus.Unavailable
                : DiagnosticCapabilityStatus.Unknown,
            _ => DiagnosticCapabilityStatus.Unsupported
        };
    }
}
