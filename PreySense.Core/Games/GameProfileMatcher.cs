using PreySense.Mode;

namespace PreySense.Core.Games;

/// <summary>
/// Deterministic dictionary-based matcher for resolving a running executable to a GameProfile.
/// Matches full normalized executable path first, then executable filename (across ExecutablePath and RuntimeExecutables).
/// </summary>
public sealed class GameProfileMatcher
{
    private readonly Dictionary<string, GameProfile> _byFullPath;
    private readonly Dictionary<string, GameProfile> _byFileName;

    public GameProfileMatcher(IEnumerable<GameProfile>? profiles)
    {
        _byFullPath = new Dictionary<string, GameProfile>(StringComparer.OrdinalIgnoreCase);
        _byFileName = new Dictionary<string, GameProfile>(StringComparer.OrdinalIgnoreCase);

        if (profiles == null)
            return;

        foreach (var profile in profiles)
        {
            if (profile == null || !profile.Enabled || !ProfileManager.IsSupportedMode(profile.PowerMode))
                continue;

            RegisterPath(profile.ExecutablePath, profile);

            if (profile.RuntimeExecutables != null)
            {
                foreach (string runtimeExe in profile.RuntimeExecutables)
                {
                    RegisterPath(runtimeExe, profile);
                }
            }
        }
    }

    public GameProfile? Match(string? executablePath)
    {
        if (string.IsNullOrWhiteSpace(executablePath))
            return null;

        string normalized = GameProfileStore.NormalizeExecutablePath(executablePath);
        if (normalized.Length > 0 && _byFullPath.TryGetValue(normalized, out var fullMatch))
            return fullMatch;

        string fileName = Path.GetFileName(executablePath.Trim());
        if (!string.IsNullOrWhiteSpace(fileName) && _byFileName.TryGetValue(fileName, out var nameMatch))
            return nameMatch;

        return null;
    }

    public static GameProfile? Match(string? executablePath, IEnumerable<GameProfile>? profiles)
        => new GameProfileMatcher(profiles).Match(executablePath);

    private void RegisterPath(string? rawPath, GameProfile profile)
    {
        if (string.IsNullOrWhiteSpace(rawPath))
            return;

        string normalized = GameProfileStore.NormalizeExecutablePath(rawPath);
        if (normalized.Length > 0)
            _byFullPath.TryAdd(normalized, profile);

        string fileName = Path.GetFileName(rawPath.Trim());
        if (!string.IsNullOrWhiteSpace(fileName))
            _byFileName.TryAdd(fileName, profile);
    }
}
