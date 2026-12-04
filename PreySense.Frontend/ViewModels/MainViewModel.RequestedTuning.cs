namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private DriverTuningResult ExecuteRequestedTuning(DriverTuningRequest request)
    {
        if (HasActiveGpuPowerCap && !CanApplyGpuPowerLimitForPowerSource(_currentPowerSource, request.Mode))
            ApplyModeGpuPowerCap(null, request.Mode, allowWake: false);
        else if (request.ManageGpuPowerCap && (request.GpuPowerCapWatts.HasValue || HasActiveGpuPowerCap))
        {
            if (request.GpuPowerCapWatts.HasValue || (_hw.TryGetPowerMode(out byte confirmed) && confirmed == request.Mode))
                ApplyModeGpuPowerCap(request.GpuPowerCapWatts, request.Mode, request.AllowGpuWake);
        }
        bool hasDriverWrites = request.ApplyCpuLimits;
        if (!hasDriverWrites)
            return new(true, "Applied and read back successfully.");
        return ExecuteDriverTuning(request);
    }
}
