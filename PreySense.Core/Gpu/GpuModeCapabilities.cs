using System;
using PreySense.Core.Services;

namespace PreySense.Gpu;

/// <summary>
/// Availability state for a user-facing GPU mode control.
/// </summary>
public enum GpuModeAvailability
{
    /// <summary>Capability discovery has not completed yet; briefly disable the control.</summary>
    Pending = 0,
    /// <summary>Supported and currently actionable.</summary>
    Supported = 1,
    /// <summary>Supported by hardware/firmware, but temporarily unavailable (keep visible, disable with tooltip).</summary>
    Unavailable = 2,
    /// <summary>Not supported on this hardware/firmware or invalid in the current boot state (disable control with tooltip).</summary>
    Unsupported = 3
}

/// <summary>
/// Availability and optional explanatory reason (tooltip) for a single GPU mode.
/// </summary>
public sealed record GpuModeState(GpuModeAvailability Availability, string? Reason = null)
{
    public bool IsVisible => true;
    public bool IsEnabled => Availability == GpuModeAvailability.Supported;

    public RuntimeCapabilityState RuntimeState => Availability switch
    {
        GpuModeAvailability.Supported => RuntimeCapabilityState.Available,
        GpuModeAvailability.Pending or GpuModeAvailability.Unavailable => RuntimeCapabilityState.TemporarilyInaccessible,
        _ => RuntimeCapabilityState.Unavailable
    };

    public RuntimeCapabilityDescriptor ToDescriptor(bool isWriteQualified = true) => Availability switch
    {
        GpuModeAvailability.Supported => RuntimeCapabilityDescriptor.Available(isWriteQualified, Reason),
        GpuModeAvailability.Pending => RuntimeCapabilityDescriptor.TemporarilyInaccessible(
            isSupportedHardware: false, isWriteQualified: false, reason: Reason, isDetecting: true),
        GpuModeAvailability.Unavailable => RuntimeCapabilityDescriptor.TemporarilyInaccessible(
            isSupportedHardware: true, isWriteQualified: isWriteQualified, reason: Reason, isDetecting: false),
        _ => RuntimeCapabilityDescriptor.Unavailable(isSupportedHardware: false, isWriteQualified: false, reason: Reason)
    };

    public static GpuModeAvailability FromRuntimeState(RuntimeCapabilityDescriptor descriptor)
    {
        if (descriptor.IsDetecting)
            return GpuModeAvailability.Pending;
        return descriptor.State switch
        {
            RuntimeCapabilityState.Available => GpuModeAvailability.Supported,
            RuntimeCapabilityState.TemporarilyInaccessible => GpuModeAvailability.Unavailable,
            _ => GpuModeAvailability.Unsupported
        };
    }
}

/// <summary>
/// Aggregated capability and availability snapshot for all GPU modes exposed by PreySense.
/// Separates firmware-level BIOS MUX, NVIDIA Advanced Optimus (DDS), and Windows device disabling.
/// </summary>
public sealed record GpuModeCapabilities(
    bool IsPending,
    bool IsBiosDiscreteActive,
    bool? IsBiosMuxSupported,
    bool? IsDdsSupported,
    bool? NvidiaDisplayDisabled,
    bool IsSwitchInProgress,
    uint? DdsKmdResponse,
    GpuModeState Auto,
    GpuModeState IgpuOnly,
    GpuModeState Optimus,
    GpuModeState AdvancedOptimus,
    GpuModeState DgpuOnly)
{
    public bool HasAnySupportedMode =>
        Auto.Availability != GpuModeAvailability.Unsupported
        || IgpuOnly.Availability != GpuModeAvailability.Unsupported
        || Optimus.Availability != GpuModeAvailability.Unsupported
        || AdvancedOptimus.Availability != GpuModeAvailability.Unsupported
        || DgpuOnly.Availability != GpuModeAvailability.Unsupported;

    public string DiagnosticsSummary
    {
        get
        {
            if (IsPending) return "Detecting GPU capabilities";
            if (IsBiosDiscreteActive) return "BIOS MUX (dGPU Only)";
            if (NvidiaDisplayDisabled == true) return "iGPU Only (NVIDIA display adapter disabled)";
            if (IsDdsSupported == true && IsBiosMuxSupported == true) return "NVIDIA DDS + BIOS MUX";
            if (IsDdsSupported == true) return "NVIDIA DDS (no BIOS MUX)";
            if (IsBiosMuxSupported == true)
                return IsDdsSupported == false ? "BIOS MUX only (no DDS)" : "BIOS MUX; DDS support unconfirmed";
            if (IsDdsSupported is null || IsBiosMuxSupported is null) return "GPU MUX/DDS support unconfirmed";
            return "No switchable display MUX";
        }
    }
}

/// <summary>
/// Pure capability evaluator that maps hardware/firmware signals to per-mode availability
/// without waking the dGPU or switching modes.
/// </summary>
public static class GpuModeCapabilityEvaluator
{
    public static GpuModeCapabilities Evaluate(
        bool isPending,
        bool isSwitchInProgress,
        bool isBiosDiscreteActive,
        bool? isBiosMuxSupported,
        bool? isDdsAvailable,
        DdsStatus? ddsStatus,
        bool? wasDdsSupported,
        bool? nvidiaDisplayDisabled,
        bool hasDdsBlockers = false,
        bool nvidiaAdapterPresent = false,
        bool ddsInitializationMayRecover = false)
    {
        bool? effectiveDdsSupported = ddsStatus?.IsSupported ?? (isDdsAvailable == false ? false : wasDdsSupported);
        uint? kmdResponse = ddsStatus?.KmdResponse;

        if (isPending)
        {
            var pending = new GpuModeState(GpuModeAvailability.Pending, "Detecting GPU mode capabilities...");
            return new GpuModeCapabilities(
                IsPending: true,
                IsBiosDiscreteActive: isBiosDiscreteActive,
                IsBiosMuxSupported: isBiosMuxSupported,
                IsDdsSupported: effectiveDdsSupported,
                NvidiaDisplayDisabled: nvidiaDisplayDisabled,
                IsSwitchInProgress: isSwitchInProgress,
                DdsKmdResponse: kmdResponse,
                Auto: pending,
                IgpuOnly: nvidiaDisplayDisabled.HasValue
                    ? pending
                    : new GpuModeState(GpuModeAvailability.Unsupported, "NVIDIA display adapter was not detected on this system."),
                Optimus: pending,
                AdvancedOptimus: pending,
                DgpuOnly: pending);
        }

        if (isBiosDiscreteActive)
        {
            var autoState = isSwitchInProgress
                ? new GpuModeState(GpuModeAvailability.Unavailable, "GPU mode switch in progress.")
                : new GpuModeState(GpuModeAvailability.Supported);
            var biosMuxUnavailable = new GpuModeState(
                GpuModeAvailability.Unavailable,
                "Unavailable while dGPU Only (BIOS MUX) is active. Switch to Auto first.");

            return new GpuModeCapabilities(
                IsPending: false,
                IsBiosDiscreteActive: true,
                IsBiosMuxSupported: true,
                IsDdsSupported: effectiveDdsSupported,
                NvidiaDisplayDisabled: nvidiaDisplayDisabled,
                IsSwitchInProgress: isSwitchInProgress,
                DdsKmdResponse: kmdResponse,
                Auto: autoState,
                IgpuOnly: biosMuxUnavailable,
                Optimus: biosMuxUnavailable,
                AdvancedOptimus: biosMuxUnavailable,
                DgpuOnly: new GpuModeState(GpuModeAvailability.Supported));
        }

        if (nvidiaDisplayDisabled == true)
        {
            var autoState = isSwitchInProgress
                ? new GpuModeState(GpuModeAvailability.Unavailable, "GPU mode switch in progress.")
                : new GpuModeState(GpuModeAvailability.Supported);
            var igpuActiveUnavailable = new GpuModeState(
                GpuModeAvailability.Unavailable,
                "Unavailable while iGPU Only is active. Switch to Auto first.");

            return new GpuModeCapabilities(
                IsPending: false,
                IsBiosDiscreteActive: false,
                IsBiosMuxSupported: isBiosMuxSupported,
                IsDdsSupported: effectiveDdsSupported,
                NvidiaDisplayDisabled: true,
                IsSwitchInProgress: isSwitchInProgress,
                DdsKmdResponse: kmdResponse,
                Auto: autoState,
                IgpuOnly: autoState,
                Optimus: igpuActiveUnavailable,
                AdvancedOptimus: igpuActiveUnavailable,
                DgpuOnly: isBiosMuxSupported == false
                    ? new GpuModeState(GpuModeAvailability.Unsupported, "BIOS discrete GPU MUX is not supported on this hardware.")
                    : igpuActiveUnavailable);
        }

        string? ddsUnavailableReason = null;
        if (isSwitchInProgress)
        {
            ddsUnavailableReason = "GPU mode switch in progress.";
        }
        else if (ddsStatus is { IsSupported: true, HasKnownSelection: false, KmdResponse: not 0 })
        {
            ddsUnavailableReason = $"NVIDIA Advanced Optimus is temporarily unavailable (driver status {ddsStatus.KmdResponse}).";
        }
        else if (ddsStatus == null && wasDdsSupported == true)
        {
            ddsUnavailableReason = "NVIDIA Advanced Optimus status is temporarily unavailable.";
        }
        else if (hasDdsBlockers)
        {
            ddsUnavailableReason = "Close apps using the GPU display before switching.";
        }

        GpuModeState optimusState;
        GpuModeState advOptimusState;
        if (effectiveDdsSupported == false)
        {
            var ddsUnsupported = new GpuModeState(
                GpuModeAvailability.Unsupported,
                "NVIDIA Advanced Optimus (DDS) is not supported on this hardware.");
            optimusState = ddsUnsupported;
            advOptimusState = ddsUnsupported;
        }
        else if (ddsUnavailableReason != null)
        {
            var unavailable = new GpuModeState(GpuModeAvailability.Unavailable, ddsUnavailableReason);
            optimusState = unavailable;
            advOptimusState = unavailable;
        }
        else
        {
            optimusState = new GpuModeState(GpuModeAvailability.Supported);
            advOptimusState = new GpuModeState(GpuModeAvailability.Supported);
        }

        GpuModeState igpuOnlyState;
        if (isSwitchInProgress)
        {
            igpuOnlyState = new GpuModeState(GpuModeAvailability.Unavailable, "GPU mode switch in progress.");
        }
        else if (!nvidiaDisplayDisabled.HasValue && !nvidiaAdapterPresent)
        {
            igpuOnlyState = new GpuModeState(
                GpuModeAvailability.Unsupported,
                "Windows did not confirm a single NVIDIA display adapter.");
        }
        else if (wasDdsSupported != true &&
                 (ddsStatus is { IsSupported: false, KmdResponse: 0 } ||
                  (ddsStatus is null && isDdsAvailable == false && !ddsInitializationMayRecover)))
        {
            igpuOnlyState = new GpuModeState(
                GpuModeAvailability.Unsupported,
                "iGPU Only switching requires NVIDIA Advanced Optimus (DDS) support.");
        }
        else
        {
            igpuOnlyState = new GpuModeState(GpuModeAvailability.Supported);
        }

        GpuModeState dgpuOnlyState;
        if (isBiosMuxSupported == false)
        {
            dgpuOnlyState = new GpuModeState(
                GpuModeAvailability.Unsupported,
                "BIOS discrete GPU MUX is not supported on this hardware.");
        }
        else if (isSwitchInProgress)
        {
            dgpuOnlyState = new GpuModeState(GpuModeAvailability.Unavailable, "GPU mode switch in progress.");
        }
        else
        {
            dgpuOnlyState = new GpuModeState(GpuModeAvailability.Supported);
        }

        GpuModeState autoModeState;
        if (effectiveDdsSupported == false && isBiosMuxSupported == false)
        {
            autoModeState = new GpuModeState(
                GpuModeAvailability.Unsupported,
                "Switchable GPU modes are not supported on this hardware.");
        }
        else if (isSwitchInProgress)
        {
            autoModeState = new GpuModeState(GpuModeAvailability.Unavailable, "GPU mode switch in progress.");
        }
        else if (effectiveDdsSupported == true && isBiosMuxSupported != true && ddsUnavailableReason != null)
        {
            autoModeState = new GpuModeState(GpuModeAvailability.Unavailable, ddsUnavailableReason);
        }
        else
        {
            autoModeState = new GpuModeState(GpuModeAvailability.Supported);
        }

        return new GpuModeCapabilities(
            IsPending: false,
            IsBiosDiscreteActive: false,
            IsBiosMuxSupported: isBiosMuxSupported,
            IsDdsSupported: effectiveDdsSupported,
            NvidiaDisplayDisabled: nvidiaDisplayDisabled,
            IsSwitchInProgress: isSwitchInProgress,
            DdsKmdResponse: kmdResponse,
            Auto: autoModeState,
            IgpuOnly: igpuOnlyState,
            Optimus: optimusState,
            AdvancedOptimus: advOptimusState,
            DgpuOnly: dgpuOnlyState);
    }
}
