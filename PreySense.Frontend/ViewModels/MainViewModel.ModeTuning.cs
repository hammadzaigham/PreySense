using System;
using PreySense.Core.Driver;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    // Per-mode CPU boost and Tau helpers live separately from driver tuning
    // and calibration workflows so mode editing is easier to navigate.
    public static readonly string[] CpuBoostModeNames =
    [
        "Disabled",
        "Enabled",
        "Aggressive",
        "Efficient_Enabled",
        "Efficient_Aggressive",
        "Aggressive_At_Guaranteed",
        "Efficient_Aggressive_At_Guaranteed"
    ];

    public int CpuBoostForMode(byte mode) => mode switch
    {
        0x05 => CustomTurboCpuBoost,
        0x04 => CustomPerfCpuBoost,
        0x01 => CustomBalancedCpuBoost,
        0x06 => CustomEcoCpuBoost,
        _ => CustomQuietCpuBoost
    };

    public int CpuBoostForModeIndex(int modeIndex) => modeIndex switch
    {
        0 => CustomEcoCpuBoost,
        1 => CustomQuietCpuBoost,
        2 => CustomBalancedCpuBoost,
        3 => CustomPerfCpuBoost,
        _ => CustomTurboCpuBoost
    };

    public void SetCpuBoostForModeIndex(int modeIndex, int boostMode)
    {
        int boost = Math.Clamp(boostMode, 0, 6);
        switch (modeIndex)
        {
            case 0: CustomEcoCpuBoost = boost; break;
            case 1: CustomQuietCpuBoost = boost; break;
            case 2: CustomBalancedCpuBoost = boost; break;
            case 3: CustomPerfCpuBoost = boost; break;
            default: CustomTurboCpuBoost = boost; break;
        }
    }

    public int CpuBoostModeForMode(byte mode) => Math.Clamp(CpuBoostForMode(mode), 0, 6);

    public int CpuBoostModeForModeIndex(int index) => Math.Clamp(CpuBoostForModeIndex(index), 0, 6);

    private bool _lastCpuBoostApplySucceeded = true;

    internal Func<int, bool>? CpuBoostWriter { get; set; }

    private bool IsModeCpuBoostTuningEnabled(byte mode)
    {
        var tuning = (TuningConfigurationReader?.Invoke() ?? TuningStore.GetCurrent()).Tuning;
        return ProfileForMode(tuning, mode).ApplyCpuBoost;
    }

    public bool ApplyCpuBoostForMode(byte mode)
    {
        if (!IsModeCpuBoostTuningEnabled(mode)) return true;
        int boost = CpuBoostModeForMode(mode);
        if (_dispatcher == null || _dispatcher.CheckAccess()) CpuBoostMode = boost;
        else _ = _dispatcher.BeginInvoke(() => CpuBoostMode = boost);
        if (CpuBoostWriter is null)
        {
            _lastCpuBoostApplySucceeded = true;
            return true;
        }
        _lastCpuBoostApplySucceeded = CpuBoostWriter(boost);
        if (!_lastCpuBoostApplySucceeded)
        {
            if (_dispatcher == null || _dispatcher.CheckAccess()) DiagnosticMessage = "Could not apply CPU boost.";
            else _ = _dispatcher.BeginInvoke(() => DiagnosticMessage = "Could not apply CPU boost.");
        }
        return _lastCpuBoostApplySucceeded;
    }

    private async System.Threading.Tasks.Task<bool> ApplyCpuBoostForModeAsync(byte mode)
    {
        if (!IsModeCpuBoostTuningEnabled(mode)) return true;
        return await WriteCpuBoostAsync(mode);
    }

    private async System.Threading.Tasks.Task<bool> WriteCpuBoostAsync(byte mode)
    {
        int boost = CpuBoostModeForMode(mode);
        if (_dispatcher == null || _dispatcher.CheckAccess()) CpuBoostMode = boost;
        else _ = _dispatcher.BeginInvoke(() => CpuBoostMode = boost);
        if (CpuBoostWriter is null)
        {
            _lastCpuBoostApplySucceeded = await ApplyCpuProcessorPolicyForModeAsync(mode);
            return _lastCpuBoostApplySucceeded;
        }
        bool applied = await System.Threading.Tasks.Task.Run(() => CpuBoostWriter(boost));
        _lastCpuBoostApplySucceeded = applied;
        if (!applied) DiagnosticMessage = "Could not apply CPU boost.";
        return applied;
    }

    public int TauForMode(byte mode) => Math.Clamp(mode switch
    {
        0x05 => CustomTurboTau,
        0x04 => CustomPerfTau,
        0x01 => CustomBalancedTau,
        0x06 => CustomEcoTau,
        _ => CustomQuietTau
    }, 0, CpuPowerLimitConfiguration.InfiniteTauSliderValue);

    public void SetTauForModeIndex(int modeIndex, int tauSeconds)
    {
        int tau = Math.Clamp(tauSeconds, 0, CpuPowerLimitConfiguration.InfiniteTauSliderValue);
        switch (modeIndex)
        {
            case 0: CustomEcoTau = tau; break;
            case 1: CustomQuietTau = tau; break;
            case 2: CustomBalancedTau = tau; break;
            case 3: CustomPerfTau = tau; break;
            default: CustomTurboTau = tau; break;
        }
        TauSeconds = tau;
    }

    public int EffectivePlatformPl1Limit => CpuPowerLimitConfiguration.MaxPowerLimitWatts;

    public int LimitPl1ToPlatform(int pl1Watts) =>
        CpuPowerLimitConfiguration.ClampPl1Watts(pl1Watts);

    public int LimitPl2(int pl1Watts, int pl2Watts) =>
        CpuPowerLimitConfiguration.ClampPl2Watts(pl2Watts);
}
