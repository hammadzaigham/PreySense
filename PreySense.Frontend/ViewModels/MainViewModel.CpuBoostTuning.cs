namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private async Task<bool> ApplyCpuBoostOnlyAsync(byte mode, bool persist, bool persistApplySwitches)
    {
        if (mode is not (0 or 1 or 4 or 5 or 6))
        {
            DiagnosticMessage = "Invalid power mode.";
            return false;
        }
        if (!await TryEnterModeSwitchGateAsync()) return false;
        IsBusy = true;
        try
        {
            // A draft for an inactive mode is saved without changing the current Windows policy.
            // Mode switches restore it later when this independent section is enabled.
            bool active = await Task.Run(() => _hw.CurrentPowerMode == mode);
            if (persist)
            {
                int boost = CpuBoostModeForMode(mode);
                var store = TuningStore;
                await Task.Run(() => store.Update(config =>
                {
                    var profile = ProfileForMode(config.Tuning, mode);
                    profile.ApplyCpuBoost = persistApplySwitches;
                    if (persistApplySwitches)
                    {
                        profile.CpuBoostMode = boost;
                        profile.CpuBoost = boost > 0;
                    }
                    profile.ApplyCpuLimits = profile.ApplyGpuLimits = false;
                }));
            }
            if (active)
            {
                if (CpuBoostWriter is not null)
                {
                    if (!await WriteCpuBoostAsync(mode)) return false;
                }
                else if (persist)
                {
                    if (!await ApplyCpuProcessorPolicyForModeAsync(mode)) return false;
                }
                else
                {
                    var profile = SavedTuningMode(ModeByteToIndex(mode)).Clone();
                    profile.ApplyCpuBoost = persistApplySwitches;
                    profile.CpuBoostMode = CpuBoostModeForMode(mode);
                    if (!await ApplyProcessorPolicyDraftAsync(profile)) return false;
                }
            }
            DiagnosticMessage = persist ? "CPU boost saved." : active ? "CPU boost applied." : "Select this power mode before applying CPU boost.";
            return persist || active;
        }
        catch (Exception ex) { DiagnosticMessage = $"Could not apply CPU boost: {ex.Message}"; return false; }
        finally { IsBusy = false; ExitModeSwitchGate(); }
    }
}
