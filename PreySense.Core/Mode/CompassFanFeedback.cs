namespace PreySense.Mode;

/// <summary>Offline feedback policy for an already-established OEM Custom session.</summary>
internal static class CompassFanFeedback
{
    internal readonly record struct VerifiedRange(int MinimumPercent, int MaximumPercent,
        int MinimumRpm, int MaximumRpm);

    // Call only after the previous request has settled. A null result relinquishes control.
    internal static int? NextPercent(VerifiedRange range, int previousPercent, int requestedRpm, int? measuredRpm)
    {
        if (range.MinimumPercent < 0 || range.MaximumPercent > 100 ||
            range.MinimumPercent >= range.MaximumPercent || range.MinimumRpm <= 0 ||
            range.MinimumRpm >= range.MaximumRpm ||
            previousPercent < range.MinimumPercent || previousPercent > range.MaximumPercent ||
            requestedRpm < range.MinimumRpm || requestedRpm > range.MaximumRpm ||
            measuredRpm is null or <= 0 or > 10000)
            return null;

        int error = requestedRpm - measuredRpm.Value;
        if (Math.Abs(error) <= 100) return previousPercent;

        int next = previousPercent + Math.Sign(error);
        return next < range.MinimumPercent || next > range.MaximumPercent ? null : next;
    }
}
