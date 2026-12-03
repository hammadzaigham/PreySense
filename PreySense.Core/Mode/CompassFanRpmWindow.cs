namespace PreySense.Mode;

internal static class CompassFanRpmWindow
{
    internal sealed record Summary(int SampleCount, int Median, int Minimum, int Maximum)
    {
        public bool IsStable => Maximum - Minimum <= 75;
    }

    internal static Summary? Summarize(IReadOnlyList<int> samples)
    {
        const int steadySamples = 5;
        if (samples.Count < steadySamples) return null;
        int[] steady = samples.Skip(samples.Count - steadySamples).Order().ToArray();
        return new(samples.Count, steady[steadySamples / 2], steady[0], steady[^1]);
    }

    internal static bool HasRepeatableRise(Summary? baseline, Summary? modified, Summary? restored) =>
        baseline is { IsStable: true } && modified is { IsStable: true } && restored is { IsStable: true } &&
        Math.Abs(baseline.Median - restored.Median) <= 75 &&
        modified.Minimum - Math.Max(baseline.Maximum, restored.Maximum) >= 150;
}
