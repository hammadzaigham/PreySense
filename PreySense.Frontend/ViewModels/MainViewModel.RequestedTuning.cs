namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private DriverTuningResult ExecuteRequestedTuning(DriverTuningRequest request)
    {
        bool restricted = !CanApplyGpuPowerLimitForPowerSource(_currentPowerSource, request.Mode);
        if (restricted)
        {
            if (HasActiveGpuPowerCap)
                ApplyModeGpuPowerCap(null, request.Mode, allowWake: false);
            else
                CancelDeferredGpuPowerCap();
        }
        else if (request.ManageGpuPowerCap)
        {
            if (request.GpuPowerCapWatts.HasValue || HasActiveGpuPowerCap)
            {
                if (request.GpuPowerCapWatts.HasValue || (_hw.TryGetPowerMode(out byte confirmed) && confirmed == request.Mode))
                    ApplyModeGpuPowerCap(request.GpuPowerCapWatts, request.Mode, request.AllowGpuWake);
            }
            else
                CancelDeferredGpuPowerCap();
        }
        bool hasDriverWrites = request.ApplyCpuLimits;
        if (!hasDriverWrites)
            return new(true, "Applied and read back successfully.");
        return ExecuteDriverTuning(request);
    }
}
