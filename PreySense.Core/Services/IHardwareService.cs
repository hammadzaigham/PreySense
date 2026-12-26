using System;
using System.Collections.Generic;
using System.Drawing;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Mode;
using PreySense.Rgb;

namespace PreySense.Core.Services
{
    public enum CapabilitySupportState
    {
        Unknown = 0,
        Detecting = 1,
        Supported = 2,
        Unsupported = 3
    }

    public enum PowerSourceKind
    {
        Unknown = 0,
        Battery = 1,
        Ac = 2
    }

    public readonly record struct HardwareTelemetry(
        int CpuTemp,
        int GpuTemp,
        int CpuRpm,
        int GpuRpm,
        int CpuFanMaxRpm,
        int GpuFanMaxRpm,
        float BatteryPercent,
        bool IsAcConnected,
        int BatteryDischargeRateMw,
        float? CpuPkgPowerWatts = null,
        PowerSourceKind PowerSource = PowerSourceKind.Ac,
        ulong? CpuThrottleReasons = null,
        int? CpuTjMaxCelsius = null,
        int? CpuEffectiveThermalLimitC = null,
        PreySense.Gpu.GpuSensorSupply GpuSensorSupply = PreySense.Gpu.GpuSensorSupply.Unknown
    );

    /// <summary>
    /// Unified hardware control and telemetry interface for PreySense.
    /// Cleanly isolates the UI from Acer WMI, NVAPI, ENEK HID, and CPU driver MSR specifics.
    /// </summary>
    public interface IHardwareService
    {
        // Power source state (live AC/battery transitions use Acer APGeEvent via TurboKeyWatcher)
        PowerSourceKind GetPowerSource();

        // Power Profiles
        byte CurrentPowerMode { get; }
        bool TryGetPowerMode(out byte mode) { mode = CurrentPowerMode; return true; }
        bool SetPowerMode(byte mode);
        // A successful request alone is insufficient for mode-specific tuning.
        // Services that already wait for live readback can return that result directly.
        bool TrySetConfirmedPowerMode(byte mode) =>
            SetPowerMode(mode) && TryGetPowerMode(out byte actual) && actual == mode;
        event EventHandler<byte>? PowerModeChanged;
        IReadOnlyList<byte> GetSupportedPowerModes() => ProfileManager.AllModes;
        bool IsPowerModeSupported(byte mode) => GetSupportedPowerModes().Contains(mode);

        // Fan Control
        bool SetFanMode(byte cpuMode, byte gpuMode);
        bool SetFanSpeeds(byte cpuPercentage, byte gpuPercentage);
        bool TrySetFactoryBoost(byte mode, int group, byte cpu, byte gpu) => false;
        void InvalidateFanTargets() { }
        FanReferenceIdentity GetFanReferenceIdentity() => new(null, null, null);
        bool IsCoolBoostSupported => false;
        bool? GetCoolBoostEnabled() => null;
        bool SetCoolBoostEnabled(bool enabled) => false;
        bool IsNativeFanTableSupported => false;
        bool IsZpcFirmwareFanTableSupported => false;
        bool CheckZpcSoftwareTableOwnership() => false;
        bool HasOwnedZpcFanTable => false;
        bool HasOwnedDiscoveryFanTable => false;
        bool CheckDiscoverySoftwareTableOwnership() => false;
        bool TryReadNativeFanStage(out int stage)
        {
            stage = -1;
            return false;
        }
        bool TryReadLiveEcFanTable(byte wmiMode, int variantBit, out PreySense.Mode.FactoryFanTable? table, out string? sourceDetail)
        {
            table = null;
            sourceDetail = null;
            return false;
        }
        bool TryReadEcFanTableVariant(out int variantBit, out string? sourceDetail)
        {
            variantBit = 0;
            sourceDetail = null;
            return false;
        }
        bool IsDirectEcBoostSupported => false;
        bool SupportsManualFanBoost => false;
        bool SetManualFanBoost(byte cpu, byte gpu) => false;
        bool TryQualifyRomBoost() => false;
        CompalFanCurve? GetRomFanCurve(byte mode) => null;
        string ActiveFanBoostTransport => "WMI Boost";
        long WmiFanSpeedCallCount => 0;
        long DirectEcBoostCallCount => 0;
        bool TryApplyNativeEcFanTable(byte wmiMode, ReadOnlySpan<byte> table132, out string detail)
        {
            detail = "Unsupported";
            return false;
        }
        bool TryRestoreNativeEcFactoryTable(byte wmiMode, int variantBit, out string detail)
        {
            detail = "Unsupported";
            return false;
        }
        bool TryVerifyNativeEcFactoryTable(int variantBit, out string detail)
        {
            detail = "Factory table verification unavailable.";
            return false;
        }
        bool VerifyOwnedNativeFanTableAfterResume(byte wmiMode, int variantBit, ReadOnlySpan<byte> expectedOwnedTable132) => false;

        // Battery Control
        int GetBatteryChargeLimit();
        bool SetBatteryChargeLimit(int limitMode);
        PreySense.Battery.BatteryHealthControlReading ReadBatteryHealthControlStatus() =>
            new(PreySense.Battery.BatteryHealthControlState.Unsupported, null, null, false, "BatteryControl WMI unavailable.");

        PreySense.Core.Hardware.CpuThermalLimitStatus ReadCpuThermalLimit() => default;
        PreySense.Core.Hardware.CpuThermalLimitResult ApplyCpuThermalLimit(bool enabled, int? targetCelsius, bool persist) =>
            new(false, "CPU thermal limit control is unavailable.");
        void ReconcileCpuThermalLimit() { }
        int? GetEffectiveCpuThermalLimitCelsius(int? sampledLimit) => sampledLimit;
        PreySense.Battery.BatteryCalibrationCapability GetBatteryCalibrationCapability()
        {
            var reading = ReadBatteryHealthControlStatus();
            return PreySense.Battery.BatteryCalibrationService.EvaluateCapability(reading, reading.IsCalibrationSupported);
        }
        PreySense.Battery.BatteryCalibrationStartResult StartBatteryCalibration(PreySense.Battery.BatteryPowerReading? powerReading)
        {
            var reading = ReadBatteryHealthControlStatus();
            var cap = PreySense.Battery.BatteryCalibrationService.EvaluateCapability(reading, reading.IsCalibrationSupported);
            return new(false, cap, reading, "Battery calibration is unavailable.");
        }
        PreySense.Battery.BatteryCalibrationStartResult StopBatteryCalibration()
        {
            var reading = ReadBatteryHealthControlStatus();
            var cap = PreySense.Battery.BatteryCalibrationService.EvaluateCapability(reading, reading.IsCalibrationSupported);
            return new(false, cap, reading, "Battery calibration stop is unavailable.");
        }

        // GPU Limits (power limits are governed via NVPCF / driver)
        int? GetGpuMuxMode();
        bool SetGpuMuxMode(int muxMode);
        bool IsBiosDiscreteGpuActive { get; }

        // NVIDIA Advanced Optimus (Dynamic Display Switch / DDS - Reboot-Free)
        bool IsDdsAvailable { get; }
        bool IsNvidiaGpuAwake() => false;
        /// <summary>Reads the passive display power state (1 for D0, 2–4 for D1–D3, null if unavailable).</summary>
        int? GetNvidiaDisplayPowerState() => null;
        void RefreshGpuAdapter() { }
        bool TryRefreshGpuAdapter() { RefreshGpuAdapter(); return true; }
        bool? ReadNvidiaDisplayDisabled() => null;
        bool HasSingleNvidiaDisplayAdapter() => false;
        bool SetNvidiaDisplayEnabled(bool enabled) => false;
        bool IsDdsSupported();
        Gpu.DdsStatus? GetDdsStatus();
        bool HasDdsBlockers();
        (bool Success, string Message) SetDdsMode(Gpu.DdsDisplayMode mode);

        // RGB Keyboard Lighting
        bool IsRgbAvailable => true;
        bool RequiresDisplayWakeLightingRecovery => false;
        CapabilitySupportState KeyboardLightingCapabilityState => IsRgbAvailable ? CapabilitySupportState.Supported : CapabilitySupportState.Unsupported;
        RuntimeCapabilityDescriptor KeyboardLightingCapability => KeyboardLightingCapabilityState.ToRuntimeCapability(reason: null);
        IReadOnlyList<LightingDeviceInfo> CachedLightingDevices => Array.Empty<LightingDeviceInfo>();
        Task EnsureLightingCapabilitiesDiscoveredAsync(CancellationToken cancellationToken = default) => Task.CompletedTask;
        event EventHandler? CapabilitiesChanged { add { } remove { } }
        void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4);
        void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4, byte brightness);
        void SetRgbHardwareEffect(int mode, byte r, byte g, byte b, byte brightness, byte speed, byte direction);
        int? TryGetLightingDeviceBrightness(string deviceId) => null;

        // Cover / Top Logo Backlight
        bool IsCoverLightingAvailable => false;
        void SetCoverLogoLighting(int mode, Color color, byte brightness, byte speed, bool enabled = true);

        // Native WMI / platform system controls
        bool TryGetLcdOverdrive(out bool enabled) { enabled = false; return false; }
        bool SetLcdOverdrive(bool enable);
        void SetKbdBacklightTimeoutSeconds(int seconds);
        string BacklightTimeoutOwner => "Firmware";
        bool TryGetKeyboardBacklightStatus(out PreySense.Core.Hardware.AcerEcHidBacklight.Status status) { status = default; return false; }
        void NoteKeyboardBrightness(byte brightness) { }
        int GetUsbChargingLevel();
        void SetUsbChargingLevel(int percent);

        // Display & Vision
        int GetDisplayRefreshRate();
        bool SetDisplayRefreshRate(int hz);
        System.Collections.Generic.List<int> GetSupportedRefreshRates();

    }
}
