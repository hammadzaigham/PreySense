using System;
using System.Collections.Generic;
using System.Linq;
using PreySense.Core.Configuration;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Frontend.Services;

internal readonly record struct ResolvedSliderBaselineDisplay(
    int DisplayValue,
    string ValueText,
    string StateText,
    bool IsOverridden,
    bool CanReset,
    string? ToolTip,
    int? StaticBaselineForAutoClear);

internal readonly record struct ResolvedDropdownBaselineDisplay(
    int SelectedIndex,
    string StateText,
    bool IsOverridden,
    bool CanReset,
    string? ToolTip);

internal static class ProcessorPolicyDisplayHelper
{
    public static string FormatFrequencyMhz(int mhz) =>
        mhz <= 0
            ? LocalizationService.Get("Frequency_Unlimited")
            : $"{mhz} MHz";

    public static string FormatEppPercent(int percent) =>
        $"{Math.Clamp(percent, 0, 100)}%";

    public static string FormatSchedulingPolicy(int? policy)
    {
        int idx = MainViewModel.SchedulingPolicyToDropdownIndex(policy);
        string key = MainViewModel.SchedulingPolicyOptionKeys[idx];
        return LocalizationService.Get(key);
    }

    public static string FormatBoostMode(int? mode)
    {
        if (mode is < 0 or > 6 || mode is null)
            return LocalizationService.Get("Policy_Unmodified");
        string key = MainViewModel.CpuBoostModeNames[mode.Value];
        return LocalizationService.Get(key);
    }

    public static ResolvedSliderBaselineDisplay ResolveModeSlider(
        ProcessorPolicyControlBaseline? control,
        int? explicitValue,
        int fallbackValue,
        Func<int, string> formatValue)
    {
        var (baselineVal, stateText, isDynamic, tooltip) = ResolveSystemBaseline(control, fallbackValue, formatValue);
        int? autoClear = isDynamic ? null : baselineVal;

        if (explicitValue is int overridden)
        {
            return new(
                DisplayValue: overridden,
                ValueText: formatValue(overridden),
                StateText: LocalizationService.Get("Baseline_Override"),
                IsOverridden: true,
                CanReset: true,
                ToolTip: tooltip,
                StaticBaselineForAutoClear: autoClear);
        }

        return new(
            DisplayValue: baselineVal,
            ValueText: formatValue(baselineVal),
            StateText: stateText,
            IsOverridden: false,
            CanReset: false,
            ToolTip: tooltip,
            StaticBaselineForAutoClear: autoClear);
    }

    public static ResolvedSliderBaselineDisplay ResolveGameSlider(
        ProcessorPolicyControlBaseline? control,
        byte gameMode,
        ModeTuningConfig? modeProfile,
        int? modeValue,
        int? gameValue,
        int fallbackValue,
        Func<int, string> formatValue)
    {
        bool inheritsMode = modeProfile is { ApplyCpuProcessorPolicy: true } && modeValue.HasValue;
        int baselineVal;
        string stateText;
        bool isDynamic = false;
        string? tooltip = null;

        if (inheritsMode)
        {
            baselineVal = modeValue!.Value;
            string modeName = LocalizationService.Get(ProfileManager.ModeToProfileName(gameMode));
            stateText = LocalizationService.Format("Baseline_Inherited_From_0", modeName);
        }
        else
        {
            (baselineVal, stateText, isDynamic, tooltip) = ResolveSystemBaseline(control, fallbackValue, formatValue);
        }

        int? autoClear = isDynamic ? null : baselineVal;

        if (gameValue is int overridden)
        {
            return new(
                DisplayValue: overridden,
                ValueText: formatValue(overridden),
                StateText: LocalizationService.Get("Baseline_Override"),
                IsOverridden: true,
                CanReset: true,
                ToolTip: tooltip,
                StaticBaselineForAutoClear: autoClear);
        }

        return new(
            DisplayValue: baselineVal,
            ValueText: formatValue(baselineVal),
            StateText: stateText,
            IsOverridden: false,
            CanReset: false,
            ToolTip: tooltip,
            StaticBaselineForAutoClear: autoClear);
    }

    public static ResolvedDropdownBaselineDisplay ResolveModeBoost(
        ProcessorPolicyControlBaseline? control,
        bool applyBoost,
        int? explicitValue,
        int fallbackValue)
    {
        var (baselineVal, stateText, _, tooltip) = ResolveSystemBaseline(
            control,
            fallbackValue,
            v => FormatBoostMode(v));

        if (applyBoost && explicitValue is int overridden and >= 0 and <= 6)
        {
            return new(
                SelectedIndex: overridden,
                StateText: LocalizationService.Get("Baseline_Override"),
                IsOverridden: true,
                CanReset: true,
                ToolTip: tooltip);
        }

        int displayIdx = Math.Clamp(explicitValue ?? baselineVal, 0, 6);
        return new(
            SelectedIndex: displayIdx,
            StateText: stateText,
            IsOverridden: false,
            CanReset: explicitValue.HasValue,
            ToolTip: tooltip);
    }

    public static ResolvedDropdownBaselineDisplay ResolveModeScheduling(
        ProcessorPolicyControlBaseline? control,
        int? explicitValue)
    {
        string tooltip = LocalizationService.Get("Core_Scheduling_Long_Threads_Tooltip");
        if (explicitValue is int overridden and >= 0 and <= 5)
        {
            return new(
                SelectedIndex: MainViewModel.SchedulingPolicyToDropdownIndex(overridden),
                StateText: LocalizationService.Get("Baseline_Override"),
                IsOverridden: true,
                CanReset: true,
                ToolTip: tooltip);
        }

        string baselineSuffix = control?.WindowsBaselineAc is uint wb and <= 5
            ? $" ({FormatSchedulingPolicy((int)wb)})"
            : string.Empty;

        return new(
            SelectedIndex: 0, // Policy_Unmodified (distinct from Sched_Automatic = 5)
            StateText: LocalizationService.Get("Baseline_System_Managed") + baselineSuffix,
            IsOverridden: false,
            CanReset: false,
            ToolTip: tooltip);
    }

    public static ResolvedDropdownBaselineDisplay ResolveGameScheduling(
        ProcessorPolicyControlBaseline? control,
        byte gameMode,
        ModeTuningConfig? modeProfile,
        int? gameValue)
    {
        string tooltip = LocalizationService.Get("Core_Scheduling_Long_Threads_Tooltip");
        if (gameValue is int overridden and >= 0 and <= 5)
        {
            return new(
                SelectedIndex: MainViewModel.SchedulingPolicyToDropdownIndex(overridden),
                StateText: LocalizationService.Get("Baseline_Override"),
                IsOverridden: true,
                CanReset: true,
                ToolTip: tooltip);
        }

        if (modeProfile is { ApplyCpuProcessorPolicy: true } && modeProfile.CpuSchedulingPolicy is int mv and >= 0 and <= 5)
        {
            string modeName = LocalizationService.Get(ProfileManager.ModeToProfileName(gameMode));
            string inherited = LocalizationService.Format("Baseline_Inherited_From_0", modeName);
            return new(
                SelectedIndex: 0,
                StateText: $"{inherited} ({FormatSchedulingPolicy(mv)})",
                IsOverridden: false,
                CanReset: false,
                ToolTip: tooltip);
        }

        string baselineSuffix = control?.WindowsBaselineAc is uint wb and <= 5
            ? $" ({FormatSchedulingPolicy((int)wb)})"
            : string.Empty;

        return new(
            SelectedIndex: 0,
            StateText: LocalizationService.Get("Baseline_System_Managed") + baselineSuffix,
            IsOverridden: false,
            CanReset: false,
            ToolTip: tooltip);
    }

    private static (int Value, string StateText, bool IsDynamic, string? ToolTip) ResolveSystemBaseline(
        ProcessorPolicyControlBaseline? control,
        int fallbackValue,
        Func<int, string> formatValue)
    {
        if (control is not null &&
            control.BaselineSource is ProcessorPolicyBaselineSource.IntelEpoStatic or ProcessorPolicyBaselineSource.IntelEpoDynamic &&
            control.OemEpoReference is { } epo)
        {
            int resolved = epo.AcValue
                ?? (int?)(control.WindowsBaselineAc ?? control.EffectiveAc)
                ?? fallbackValue;

            bool isDynamic = epo.IsDynamic &&
                (epo.AcMin != epo.AcMax || epo.AcDistinctValues.Count > 1);
            string stateText = LocalizationService.Get(
                isDynamic ? "Baseline_OEM_Default_Dynamic" : "Baseline_OEM_Default");
            string? tooltip = isDynamic ? FormatDynamicEpoTooltip(epo, formatValue) : null;
            return (resolved, stateText, isDynamic, tooltip);
        }

        int winBaseline = (int?)(control?.WindowsBaselineAc ?? control?.EffectiveAc) ?? fallbackValue;
        return (winBaseline, LocalizationService.Get("Baseline_System_Managed"), false, null);
    }

    private static string? FormatDynamicEpoTooltip(IntelEpoControlReference epo, Func<int, string> formatValue)
    {
        var nonZero = epo.AcDistinctValues.Where(v => v > 0).OrderBy(v => v).ToArray();
        var parts = new List<string>();
        if (epo.ContainsUnlimited)
            parts.Add(LocalizationService.Get("Frequency_Unlimited"));
        if (nonZero.Length == 1)
            parts.Add(formatValue(nonZero[0]));
        else if (nonZero.Length > 1)
            parts.Add($"{formatValue(nonZero[0])}–{formatValue(nonZero[^1])}");
        else if (epo.AcMin is int min && epo.AcMax is int max)
            parts.Add(min == max ? formatValue(min) : $"{formatValue(min)}–{formatValue(max)}");

        if (parts.Count == 0)
            return null;

        return LocalizationService.Format("Intel_EPO_Dynamic_Range_Tooltip_0", string.Join(" / ", parts));
    }
}
