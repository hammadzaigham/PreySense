using System;
using System.Collections.Generic;

namespace PreySense.Overlay;

/// <summary>Compact labels for Intel IA32_PACKAGE_THERM_STATUS (0x1B1) live throttle bits.</summary>
public static class CpuThrottleReasonText
{
    private static readonly (ulong Mask, string Label)[] Reasons =
    {
        (0x400, "Pwr"),
        (0x001, "Thrm"),
        (0x004, "PROCHOT"),
        (0x010, "Crit"),
        (0x040, "Thrm1"),
        (0x100, "Thrm2")
    };

    [ThreadStatic] private static ulong? _lastMask;
    [ThreadStatic] private static string? _lastText;

    public static string Format(ulong? mask)
    {
        if (!mask.HasValue) return "-";
        if (_lastText != null && _lastMask == mask) return _lastText;

        string text;
        if (mask.Value == 0) text = "None";
        else
        {
            var labels = new List<string>();
            ulong remaining = mask.Value;
            foreach (var reason in Reasons)
            {
                if ((remaining & reason.Mask) == 0) continue;
                labels.Add(reason.Label);
                remaining &= ~reason.Mask;
            }
            if (remaining != 0) labels.Add("Other");
            text = string.Join("/", labels);
        }
        _lastMask = mask;
        return _lastText = text;
    }
}
