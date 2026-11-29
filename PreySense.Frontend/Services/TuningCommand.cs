using System.Collections.Generic;
using System.Diagnostics.CodeAnalysis;
using System.Globalization;

namespace PreySense.Frontend.Services;

internal sealed record TuningCommand(
    int? Pl1Watts,
    int? Pl2Watts,
    int? TauSeconds,
    int? GpuPowerCapWatts,
    bool ClearGpuPowerLimit = false)
{
    internal static bool IsHelpFlag(string arg) =>
        arg.Equals("--help", StringComparison.OrdinalIgnoreCase)
        || arg.Equals("-h", StringComparison.OrdinalIgnoreCase)
        || arg == "-?";

    internal static bool IsVersionFlag(string arg) =>
        arg.Equals("--version", StringComparison.OrdinalIgnoreCase);

    internal static bool IsCliInvocation(string[] args) =>
        args.Length > 0 && (args[0].Equals("--tune", StringComparison.OrdinalIgnoreCase)
            || IsHelpFlag(args[0])
            || IsVersionFlag(args[0]));

    internal static bool IsHelpRequest(string[] args) =>
        (args.Length == 1 && IsHelpFlag(args[0]))
        || (args.Length >= 2 && args[0].Equals("--tune", StringComparison.OrdinalIgnoreCase) && args.Skip(1).Any(IsHelpFlag));

    internal static bool IsVersionRequest(string[] args) =>
        args.Length == 1 && IsVersionFlag(args[0]);

    internal static bool TryParse(string[] args, [NotNullWhen(true)] out TuningCommand? command)
    {
        command = null;
        if (args.Length < 2 || !args[0].Equals("--tune", StringComparison.OrdinalIgnoreCase))
            return false;

        int? pl1 = null;
        int? pl2 = null;
        int? tau = null;
        int? gpuCap = null;
        bool clearGpuCap = false;
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        for (int index = 1; index < args.Length; index++)
        {
            string raw = args[index];
            string option = raw;
            string? inlineValue = null;
            int eq = raw.IndexOf('=');
            if (eq > 0)
            {
                option = raw[..eq];
                inlineValue = raw[(eq + 1)..];
            }

            string normalized = option.ToLowerInvariant();
            if (normalized == "--clear-gpu-power-limit")
            {
                if (inlineValue is not null || !seen.Add("gpu-limit"))
                    return false;
                clearGpuCap = true;
                continue;
            }

            string canonicalKey = normalized == "--gpu-power-limit" ? "gpu-limit" : normalized;
            if (!seen.Add(canonicalKey))
                return false;

            string? value = inlineValue;
            if (value is null)
            {
                if (index + 1 >= args.Length)
                    return false;
                value = args[++index];
            }

            if (!int.TryParse(value, NumberStyles.None, CultureInfo.InvariantCulture, out int number))
                return false;

            switch (normalized)
            {
                case "--pl1" when number is >= 5 and <= 300:
                    pl1 = number;
                    break;
                case "--pl2" when number is >= 5 and <= 300:
                    pl2 = number;
                    break;
                case "--tau" when number is >= 0 and <= 449:
                    tau = number;
                    break;
                case "--gpu-power-limit" when number is >= 5 and <= 999:
                    gpuCap = number;
                    break;
                default:
                    return false;
            }
        }

        if (pl1.HasValue && pl2.HasValue && pl2.Value < pl1.Value)
            return false;
        if (!pl1.HasValue && !pl2.HasValue && !tau.HasValue && !gpuCap.HasValue && !clearGpuCap)
            return false;

        command = new(pl1, pl2, tau, gpuCap, clearGpuCap);
        return true;
    }
}
