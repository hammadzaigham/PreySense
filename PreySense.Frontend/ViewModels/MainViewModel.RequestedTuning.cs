namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private DriverTuningResult ExecuteRequestedTuning(DriverTuningRequest request)
    {
        if (request.ManageGpuPowerCap && (request.GpuPowerCapWatts.HasValue || HasActiveGpuPowerCap))
        {
            if (request.GpuPowerCapWatts.HasValue || request.ApplyGpuLimits || _hw.CurrentPowerMode == request.Mode)
                ApplyModeGpuPowerCap(request.GpuPowerCapWatts);
        }
        bool hasDriverWrites = request.ApplyCpuLimits || request.ApplyGpuLimits;
        if (!hasDriverWrites)
            return new(true, "Applied and read back successfully.");
        return ExecuteDriverTuning(request);
    }
}
