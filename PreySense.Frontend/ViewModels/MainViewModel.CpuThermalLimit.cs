using System;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Core.Hardware;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    internal Task<CpuThermalLimitStatus> ReadCpuThermalLimitAsync(CancellationToken cancellationToken) =>
        RunCpuThermalLimitOperationAsync(_hw.ReadCpuThermalLimit, default, cancellationToken);

    internal Task<CpuThermalLimitResult> ApplyCpuThermalLimitAsync(bool enabled, int? targetCelsius, bool persist,
        CancellationToken cancellationToken) => RunCpuThermalLimitOperationAsync(
            () => _hw.ApplyCpuThermalLimit(enabled, targetCelsius, persist),
            new(false, "The application is busy or shutting down."), cancellationToken);

    private async Task<T> RunCpuThermalLimitOperationAsync<T>(Func<T> operation, T unavailable,
        CancellationToken cancellationToken)
    {
        if (!await TryEnterModeSwitchGateAsync(cancellationToken)) return unavailable;
        try
        {
            // Cancel queued work. Once started, let verification and any rollback finish under the gate.
            return await Task.Run(operation, cancellationToken).ConfigureAwait(false);
        }
        finally
        {
            ExitModeSwitchGate();
        }
    }
}
