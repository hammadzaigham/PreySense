using System.Threading.Tasks;
using PreySense.Core.Hardware;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    internal Task<CpuThermalLimitStatus> ReadCpuThermalLimitAsync() => Task.Run(_hw.ReadCpuThermalLimit);

    internal async Task<CpuThermalLimitResult> ApplyCpuThermalLimitAsync(bool enabled, int? targetCelsius, bool persist)
    {
        if (!await TryEnterModeSwitchGateAsync())
            return new(false, "The application is busy or shutting down.");
        try
        {
            return await Task.Run(() => _hw.ApplyCpuThermalLimit(enabled, targetCelsius, persist));
        }
        finally
        {
            ExitModeSwitchGate();
        }
    }
}
