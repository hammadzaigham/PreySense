using System;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private Task RunOnDispatcherAsync(Action action)
    {
        if (_dispatcher == null || _dispatcher.CheckAccess())
        {
            action();
            return Task.CompletedTask;
        }

        return _dispatcher.InvokeAsync(action).Task;
    }

    private Task RunOnDispatcherAsync(Func<Task> action)
    {
        if (_dispatcher == null || _dispatcher.CheckAccess())
            return action();

        return _dispatcher.InvokeAsync(action).Task.Unwrap();
    }

    private Task ApplyTemporaryFanModeAsync(
        byte mode,
        FanControlMode fanMode,
        CancellationToken cancellationToken,
        PreySense.Core.Games.GlobalTuningSnapshot? snapshot = null) =>
        Task.Run(() =>
        {
            var profile = FanCurveStorage.Load(mode, GetFanReferenceResolution().TryGetTable(mode));
            profile.ControlMode = fanMode;
            profile.UseSlider = snapshot?.FanCustomUseSlider ?? FanCustomUseSlider;
            if (snapshot is not null)
            {
                profile.ManualCpuBoostPercent = snapshot.ManualCpuFanBoostPercent;
                profile.ManualGpuBoostPercent = snapshot.ManualGpuFanBoostPercent;
            }

            lock (_fanControlGate)
            {
                ApplyRunningFanProfile(mode, profile);
                if (_fanWriteFailed)
                    throw new InvalidOperationException($"Could not apply {fanMode} fan mode.");
            }
        }, cancellationToken);
}
