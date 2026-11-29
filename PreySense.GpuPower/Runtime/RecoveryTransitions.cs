namespace PreySense.GpuPower.Runtime;

public static class RecoveryTransitions
{
    // Only the recovery owner supplies verified observations. No transition dispatches a write.
    public static bool Allows(RuntimeState from, RuntimeState to) => (from, to) switch
    {
        (RuntimeState.PendingRecovery, RuntimeState.Verified) => true,
        (RuntimeState.RecoveryFailed, RuntimeState.RejectedNoMutation) => true,
        (RuntimeState.PendingRecovery, RuntimeState.PendingRecovery) => true,
        (RuntimeState.PendingRecovery, RuntimeState.RecoveryPossible) => true,
        (RuntimeState.PendingRecovery, RuntimeState.RecoveryFailed) => true,
        (RuntimeState.RecoveryPossible, RuntimeState.RecoveryVerifying) => true,
        (RuntimeState.RecoveryVerifying, RuntimeState.RecoveredVerified) => true,
        (RuntimeState.RecoveryVerifying, RuntimeState.RecoveryFailed) => true,
        (RuntimeState.RecoveryFailed, RuntimeState.RecoveryPossible) => true,
        (_, RuntimeState.ExternalStateChanged) => true,
        (_, RuntimeState.ManualIntervention) => true,
        _ => false
    };
}
