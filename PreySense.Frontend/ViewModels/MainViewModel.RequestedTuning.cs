namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private DriverTuningResult ExecuteRequestedTuning(DriverTuningRequest request)
    {
        if (request.ManageGpuPowerCap && (request.GpuPowerCapWatts.HasValue || HasActiveGpuPowerCap))
        {
            if (request.GpuPowerCapWatts.HasValue || _hw.CurrentPowerMode == request.Mode)
                ApplyModeGpuPowerCap(request.GpuPowerCapWatts);
        }
        bool hasDriverWrites = request.ApplyCpuLimits;
        if (!hasDriverWrites)
            return new(true, "Applied and read back successfully.");
        var result = ExecuteDriverTuning(request);
        if (result.Success) NotifyGameBarStateChanged("CpuPowerLimitsChanged");
        return result;
    }
}
