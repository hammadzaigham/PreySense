using System;
using System.Linq;
using System.Threading.Tasks;
using PreySense.Core.Driver;
using PreySense.Core.Services;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private static int? ReadGpuBaseline()
    {
        try { return PreySense.Gpu.NvmlHelper.GetGpuDefaultPowerLimitWatts(); }
        catch (Exception ex) { AppLogger.Log($"GPU baseline read failed: {ex.Message}"); return null; }
        finally { PreySense.Gpu.NvmlHelper.Shutdown(); }
    }

    private async Task CaptureGpuBaselineOnceAsync()
    {
        if (_disposed) return;
        try
        {
            var tuning = TuningStore.GetTuningSettings();
            if (!tuning.HasFactoryDefaults) return;

            // Complete legacy factory records distinguish the ERM4 read from the CPU-only fallback.
            bool supported = tuning.HasFactoryGpuProfiles;
            if (tuning.Erm4GpuProfilesSupported != supported
                || (!supported && (tuning.GpuBasePowerWatts.HasValue
                    || tuning.FactoryDefaults.Values.Any(profile => profile.GpuWatts.HasValue))))
            {
                TuningStore.Update(cfg =>
                {
                    cfg.Tuning.Erm4GpuProfilesSupported = supported;
                    if (!supported)
                    {
                        cfg.Tuning.GpuBasePowerWatts = null;
                        foreach (var profile in cfg.Tuning.FactoryDefaults.Values)
                            profile.GpuWatts = null;
                    }
                });
            }

            if (!supported || GpuBasePowerWatts.HasValue) return;
            using var lease = await HardwareOperationGate.EnterGpuBaselineCaptureAsync();
            if (_disposed) return;
            int? baseline = await Task.Run(() =>
                !ShouldDeferBackgroundNvidiaAccessDuringGameExit() &&
                PreySense.Helpers.DeviceHelper.GetDisplayDevicePowerState("VEN_10DE") == 1
                    ? ReadGpuBaseline()
                    : null);
            if (_disposed || baseline is not int watts) return;
            TuningStore.Update(cfg =>
            {
                if (cfg.Tuning.HasFactoryGpuProfiles)
                    cfg.Tuning.GpuBasePowerWatts ??= watts;
            });
            GpuBasePowerWatts = TuningStore.GetTuningSettings().GpuBasePowerWatts;
        }
        catch (Exception ex) { AppLogger.Log($"GPU baseline capture failed: {ex.Message}"); }
    }
}
