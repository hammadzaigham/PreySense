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
    /// <summary>
    /// Mock hardware service for unit testing, rapid UI development, and XAML designer previews
    /// without sending any real commands to Acer WMI or NVAPI.
    /// </summary>
    public class MockHardwareService : IHardwareService
    {
        private byte _powerMode = 0x01; // Balanced
        private int _batteryLimit = 1;  // 80%

        public byte CurrentPowerMode => _powerMode;

        public event EventHandler<byte>? PowerModeChanged;
        public event EventHandler? CapabilitiesChanged;

        public IReadOnlyList<byte> SupportedPowerModes { get; set; } = ProfileManager.AllModes;

        public virtual IReadOnlyList<byte> GetSupportedPowerModes() => SupportedPowerModes;

        public virtual bool IsPowerModeSupported(byte mode) => SupportedPowerModes.Contains(mode);

        public void RaiseCapabilitiesChanged() => CapabilitiesChanged?.Invoke(this, EventArgs.Empty);

        public virtual PowerSourceKind GetPowerSource() => PowerSourceKind.Ac;

        public HardwareTelemetry GetCurrentTelemetry()
        {
            var telemetry = new HardwareTelemetry(
                CpuTemp: 54,
                GpuTemp: 48,
                CpuRpm: 2400,
                GpuRpm: 2100,
                CpuFanMaxRpm: 5800,
                GpuFanMaxRpm: 5600,
                BatteryPercent: 82.5f,
                IsAcConnected: true,
                BatteryDischargeRateMw: 0
            );
            return telemetry;
        }

        public virtual bool SetPowerMode(byte mode)
        {
            _powerMode = mode;
            PowerModeChanged?.Invoke(this, mode);
            return true;
        }

        public FanReferenceIdentity FanReferenceIdentity { get; set; } =
            new("Predator PHN16S-71", "V1.28", "1.08");
        public bool CoolBoostSupported { get; set; }
        public bool CoolBoostState { get; set; }
        public bool NativeFanTableSupported { get; set; }
        public int? DirectEcFanTableVariant { get; set; }
        public string? DirectEcFanTableDetail { get; set; }

        public FanReferenceIdentity GetFanReferenceIdentity() => FanReferenceIdentity;
        public bool IsCoolBoostSupported => CoolBoostSupported;
        public bool? GetCoolBoostEnabled() => CoolBoostSupported ? CoolBoostState : null;
        public bool SetCoolBoostEnabled(bool enabled)
        {
            if (!CoolBoostSupported) return false;
            CoolBoostState = enabled;
            return true;
        }
        public bool IsNativeFanTableSupported => NativeFanTableSupported;
        public bool TryReadEcFanTableVariant(out int variantBit, out string? sourceDetail)
        {
            if (DirectEcFanTableVariant is int bit and (0 or 1))
            {
                variantBit = bit;
                sourceDetail = DirectEcFanTableDetail ?? $"Mock EC XRAM 0x054E bit 0 = {bit}";
                return true;
            }
            variantBit = 0;
            sourceDetail = null;
            return false;
        }

        public bool SetFanMode(byte cpuMode, byte gpuMode) => true;

        public bool SetFanSpeeds(byte cpuPercentage, byte gpuPercentage) => true;

        public int GetBatteryChargeLimit() => _batteryLimit;

        public bool SetBatteryChargeLimit(int limitMode)
        {
            _batteryLimit = limitMode;
            return true;
        }


        public int SetGpuMuxModeCallCount { get; set; }
        public int LastMuxModeSet { get; set; } = -1;
        public int? GetGpuMuxMode() => LastMuxModeSet >= 0 ? LastMuxModeSet : 1;
        public bool SetGpuMuxMode(int muxMode)
        {
            SetGpuMuxModeCallCount++;
            LastMuxModeSet = muxMode;
            return true;
        }

        public bool IsBiosDiscreteGpuActive { get; set; } = false;

        private Gpu.DdsDisplayMode _mockDdsMode = Gpu.DdsDisplayMode.Automatic;
        public bool IsDdsAvailable => true;
        public bool IsNvidiaGpuAwake() => true;
        public bool IsDdsSupported() => true;
        public Gpu.DdsStatus? GetDdsStatus() => new Gpu.DdsStatus(
            IsSupported: true,
            IsAutomatic: _mockDdsMode == Gpu.DdsDisplayMode.Automatic,
            ActiveMux: _mockDdsMode == Gpu.DdsDisplayMode.NvidiaGpuOnly ? Gpu.DdsActiveMux.dGPU : Gpu.DdsActiveMux.Optimus,
            KmdResponse: 0,
            SrType: 0
        );
        public bool HasDdsBlockers() => false;
        public (bool Success, string Message) SetDdsMode(Gpu.DdsDisplayMode mode)
        {
            _mockDdsMode = mode;
            return (true, $"GPU Display Mode set to {mode}.");
        }

        public bool IsRgbAvailable { get; set; } = true;
        public CapabilitySupportState KeyboardLightingCapabilityState { get; set; } = CapabilitySupportState.Supported;
        public IReadOnlyList<LightingDeviceInfo> CachedLightingDevices { get; set; } = Array.Empty<LightingDeviceInfo>();
        public Task EnsureLightingCapabilitiesDiscoveredAsync(CancellationToken cancellationToken = default) => Task.CompletedTask;
        public int SetRgbAllZonesCount { get; private set; }
        public int SetRgbHardwareEffectCount { get; private set; }
        public bool IsCoverLightingAvailable => true;
        public int SetCoverLogoLightingCount { get; private set; }

        public void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4) => SetRgbAllZonesCount++;
        public void SetRgbAllZones(Color z1, Color z2, Color z3, Color z4, byte brightness) => SetRgbAllZonesCount++;

        public void SetRgbHardwareEffect(int mode, byte r, byte g, byte b, byte brightness, byte speed, byte direction) => SetRgbHardwareEffectCount++;

        public void SetCoverLogoLighting(int mode, Color color, byte brightness, byte speed, bool enabled = true) => SetCoverLogoLightingCount++;

        // Mock WMI / platform system controls
        private bool _mockLcdOverdrive = true;
        private int _mockUsbCharging = 0;

        public bool TryGetLcdOverdrive(out bool enabled) { enabled = _mockLcdOverdrive; return true; }
        public bool SetLcdOverdrive(bool enable)
        {
            _mockLcdOverdrive = enable;
            return true;
        }
        public void SetKbdBacklightTimeoutSeconds(int seconds) { }
        public PreySense.Core.Hardware.AcerEcHidBacklight.Status? MockKeyboardBacklightStatus { get; set; }
        public byte? NotedKeyboardBrightness { get; private set; }
        public bool TryGetKeyboardBacklightStatus(out PreySense.Core.Hardware.AcerEcHidBacklight.Status status)
        {
            if (MockKeyboardBacklightStatus is { } s) { status = s; return true; }
            status = default;
            return false;
        }
        public void NoteKeyboardBrightness(byte brightness) => NotedKeyboardBrightness = brightness;
        public int GetUsbChargingLevel() => _mockUsbCharging;
        public void SetUsbChargingLevel(int percent) => _mockUsbCharging = percent;

        private int _mockRefreshRate = 240;
        public int GetDisplayRefreshRate() => _mockRefreshRate;
        public bool SetDisplayRefreshRate(int hz) { _mockRefreshRate = hz; return true; }
        public System.Collections.Generic.List<int> GetSupportedRefreshRates() => new() { 60, 120, 240 };

    }
}
