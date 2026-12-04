namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private DriverTuningResult ExecuteRequestedTuning(DriverTuningRequest request)
    {
        if (request.ManageGpuPowerCap && (request.GpuPowerCapWatts.HasValue || HasActiveGpuPowerCap))
        {
            if (request.GpuPowerCapWatts.HasValue || _hw.CurrentPowerMode == request.Mode)
                ApplyModeGpuPowerCap(request.GpuPowerCapWatts, request.AllowGpuWake);
        }
        bool hasDriverWrites = request.ApplyCpuLimits;
        if (!hasDriverWrites)
            return new(true, "Applied and read back successfully.");
        return ExecuteDriverTuning(request);
    }
}
