using System;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private bool CanDispatchToUi() =>
        _dispatcher is not null &&
        !_dispatcher.HasShutdownStarted &&
        !_dispatcher.HasShutdownFinished &&
        System.Windows.Application.Current is { } app &&
        ReferenceEquals(_dispatcher, app.Dispatcher);

    private Task RunOnDispatcherAsync(Action action)
    {
        if (!CanDispatchToUi() || _dispatcher!.CheckAccess())
        {
            action();
            return Task.CompletedTask;
        }

        return _dispatcher.InvokeAsync(action).Task;
    }

    private Task RunOnDispatcherAsync(Func<Task> action)
    {
        if (!CanDispatchToUi() || _dispatcher!.CheckAccess())
            return action();

        return _dispatcher.InvokeAsync(action).Task.Unwrap();
    }

    private async Task ApplyTemporaryFanModeAsync(
        byte mode,
        FanControlMode fanMode,
        CancellationToken cancellationToken,
        PreySense.Core.Games.GlobalTuningSnapshot? snapshot = null)
    {
        if (fanMode == FanControlMode.Custom)
            await EnsureFanCapabilitiesProbedAsync().WaitAsync(cancellationToken);

        await Task.Run(() =>
        {
            lock (_fanControlGate)
            {
                if (_resumeRequiresFanOwnershipProof || _resumeFanRecoveryPending)
                    throw new InvalidOperationException("Fan ownership recovery is pending.");
                PrepareFanProfileForMode(mode);
                var profile = LoadFanProfile(mode);
                profile.ControlMode = fanMode;
                ApplyRunningFanProfile(mode, profile);
                if (_fanWriteFailed)
                    throw new InvalidOperationException($"Could not apply {fanMode} fan mode.");
            }
        }, cancellationToken);
    }
}
