using System;
using System.Collections.Generic;
using System.Linq;
using PreySense.Core.Configuration;
using PreySense.Frontend.Controls;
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
    string? ToolTip,
    int? InheritedValue);

internal static class ProcessorPolicyDisplayHelper
{
    private const int UnlimitedSliderStep = 50;
    private const int MaximumWindowsFrequencyPolicyMhz = 10000;

    public static void ApplyFrequencyDisplay(SettingSliderRow row, ProcessorPolicyControlBaseline? control, ResolvedSliderBaselineDisplay resolved)
    {
        int maximum = control?.HardwareMaximumMhz is > 0 and <= MaximumWindowsFrequencyPolicyMhz
            ? control.HardwareMaximumMhz.Value
            : MaximumWindowsFrequencyPolicyMhz;
        int minimum = control?.HardwareMinimumMhz is > 0 and <= MaximumWindowsFrequencyPolicyMhz
            ? Math.Min(control.HardwareMinimumMhz.Value, maximum)
            : 400;
        row.IsEnabled = true;
        row.Minimum = minimum;
        row.Maximum = maximum + UnlimitedSliderStep;
        bool effectivelyUnlimited = resolved.DisplayValue == 0 || resolved.DisplayValue > maximum;
        row.Value = effectivelyUnlimited ? row.Maximum : Math.Clamp(resolved.DisplayValue, minimum, maximum);
        row.ValueText = effectivelyUnlimited ? LocalizationService.Get("Frequency_Unlimited") : resolved.ValueText;
        row.StateText = string.Empty;
        row.IsOverridden = resolved.IsOverridden;
        row.CanReset = false;
        row.ResetToolTip = resolved.StaticBaselineForAutoClear is int baselineMhz
            ? $"{LocalizationService.Get("Reset_To_Default")} ({FormatFrequencyMhz(baselineMhz)})"
            : LocalizationService.Get("Reset_To_Default");
        row.ToolTip = resolved.ToolTip;
    }

    public static int FrequencyFromSlider(SettingSliderRow row, double value) =>
        value >= row.Maximum ? 0 : Math.Clamp((int)Math.Round(value), (int)row.Minimum, (int)row.Maximum - UnlimitedSliderStep);

    public static int? FrequencyOverride(int mhz, int? baseline) => mhz == baseline ? null : mhz;

    public static string FormatFrequencyMhz(int mhz) =>
        mhz <= 0
            ? LocalizationService.Get("Frequency_Unlimited")
            : $"{mhz} MHz";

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
        var (baselineVal, isDynamic, tooltip) = ResolveSystemBaseline(control, fallbackValue, formatValue);
        int? autoClear = isDynamic ? null : baselineVal;

        if (explicitValue is int overridden)
        {
            return new(
                DisplayValue: overridden,
                ValueText: formatValue(overridden),
                StateText: string.Empty,
                IsOverridden: true,
                CanReset: true,
                ToolTip: tooltip,
                StaticBaselineForAutoClear: autoClear);
        }

        return new(
            DisplayValue: baselineVal,
            ValueText: formatValue(baselineVal),
            StateText: string.Empty,
            IsOverridden: false,
            CanReset: false,
            ToolTip: tooltip,
            StaticBaselineForAutoClear: autoClear);
    }

    public static ResolvedSliderBaselineDisplay ResolveGameSlider(
        ProcessorPolicyControlBaseline? control,
        ModeTuningConfig? modeProfile,
        int? modeValue,
        int? gameValue,
        int fallbackValue,
        Func<int, string> formatValue)
    {
        bool inheritsMode = modeProfile is { ApplyCpuProcessorPolicy: true } && modeValue.HasValue;
        int baselineVal;
        bool isDynamic = false;
        string? tooltip = null;

        if (inheritsMode)
        {
            baselineVal = modeValue!.Value;
        }
        else
        {
            (baselineVal, isDynamic, tooltip) = ResolveSystemBaseline(control, fallbackValue, formatValue);
        }

        int? autoClear = isDynamic ? null : baselineVal;

        if (gameValue is int overridden)
        {
            return new(
                DisplayValue: overridden,
                ValueText: formatValue(overridden),
                StateText: string.Empty,
                IsOverridden: true,
                CanReset: true,
                ToolTip: tooltip,
                StaticBaselineForAutoClear: autoClear);
        }

        return new(
            DisplayValue: baselineVal,
            ValueText: formatValue(baselineVal),
            StateText: string.Empty,
            IsOverridden: false,
            CanReset: false,
            ToolTip: tooltip,
            StaticBaselineForAutoClear: autoClear);
    }

    public static ResolvedDropdownBaselineDisplay ResolveModeBoost(
        ProcessorPolicyControlBaseline? control,
        bool applyBoost,
        int? explicitValue)
    {
        int? baseline = ReadWindowsDropdownBaseline(control, 6);
        bool overridden = applyBoost && explicitValue.HasValue;
        return new(
            SelectedIndex: (applyBoost ? explicitValue ?? baseline : baseline) ?? -1,
            StateText: string.Empty,
            IsOverridden: overridden,
            CanReset: explicitValue.HasValue,
            ToolTip: null,
            InheritedValue: baseline);
    }

    private static int? ReadWindowsDropdownBaseline(ProcessorPolicyControlBaseline? control, uint maximum) =>
        control?.WindowsBaselineAc is uint value && value <= maximum ? (int)value : null;

    private static (int Value, bool IsDynamic, string? ToolTip) ResolveSystemBaseline(
        ProcessorPolicyControlBaseline? control,
        int fallbackValue,
        Func<int, string> formatValue)
    {
        if (control is not null &&
            control.BaselineSource is ProcessorPolicyBaselineSource.IntelEpoStatic or ProcessorPolicyBaselineSource.IntelEpoDynamic &&
            control.OemEpoReference is { } epo)
        {
            int resolved = (int?)(control.EffectiveAc ?? control.WindowsBaselineAc)
                ?? epo.AcValue
                ?? fallbackValue;

            bool isDynamic = epo.IsDynamic &&
                (epo.AcMin != epo.AcMax || epo.AcDistinctValues.Count > 1);
            return (resolved, isDynamic, null);
        }

        int winBaseline = (int?)(control?.WindowsBaselineAc ?? control?.EffectiveAc) ?? fallbackValue;
        return (winBaseline, false, null);
    }
}
