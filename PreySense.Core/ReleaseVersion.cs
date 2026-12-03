namespace PreySense.Core;

public static class ReleaseVersion
{
    public static Version Normalize(Version version) =>
        new(version.Major, version.Minor, Math.Max(0, version.Build), Math.Max(0, version.Revision));

    public static string Format(Version version)
    {
        var normalized = Normalize(version);
        return normalized.Revision == 0 ? normalized.ToString(3) : normalized.ToString();
    }
}
