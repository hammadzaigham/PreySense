using PreySense.Mode;

namespace PreySense.Core.Games;

/// <summary>
/// Deterministic matcher for resolving a running executable to a GameProfile.
/// Matches full normalized executable path first, then executable filename (across ExecutablePath and RuntimeExecutables),
/// and finally falls back to InstallDirectory path-prefix matching while excluding ignored utility executables.
/// </summary>
public sealed class GameProfileMatcher
{
    private readonly Dictionary<string, GameProfile> _byFullPath;
    private readonly Dictionary<string, GameProfile> _byFileName;
    private readonly List<InstallDirEntry> _byInstallDir;

    public GameProfileMatcher(IEnumerable<GameProfile>? profiles, bool includeUntuned = false)
    {
        _byFullPath = new Dictionary<string, GameProfile>(StringComparer.OrdinalIgnoreCase);
        _byFileName = new Dictionary<string, GameProfile>(StringComparer.OrdinalIgnoreCase);
        _byInstallDir = new List<InstallDirEntry>();

        if (profiles == null)
            return;

        var seenDirs = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        foreach (var profile in profiles)
        {
            if (profile == null || (!includeUntuned && (!profile.Enabled || !ProfileManager.IsSupportedMode(profile.PowerMode))))
                continue;

            RegisterPath(profile.ExecutablePath, profile);

            if (profile.RuntimeExecutables != null)
            {
                foreach (string runtimeExe in profile.RuntimeExecutables)
                {
                    RegisterPath(runtimeExe, profile);
                }
            }

            if (!string.IsNullOrWhiteSpace(profile.InstallDirectory))
            {
                string normalizedDir = GameProfileStore.NormalizeExecutablePath(profile.InstallDirectory);
                if (normalizedDir.Length > 0 && seenDirs.Add(normalizedDir))
                {
                    string prefixWithSep = normalizedDir + Path.DirectorySeparatorChar;
                    _byInstallDir.Add(new InstallDirEntry(prefixWithSep, profile));
                }
            }
        }

        if (_byInstallDir.Count > 1)
        {
            _byInstallDir.Sort((a, b) => b.PrefixWithSeparator.Length.CompareTo(a.PrefixWithSeparator.Length));
        }
    }

    public GameProfile? Match(string? executablePath)
    {
        if (string.IsNullOrWhiteSpace(executablePath))
            return null;

        string trimmed = executablePath.Trim();
        string normalized = GameProfileStore.NormalizeExecutablePath(trimmed);
        if (normalized.Length > 0 && _byFullPath.TryGetValue(normalized, out var fullMatch))
            return fullMatch;

        string fileName = Path.GetFileName(trimmed);
        if (!string.IsNullOrWhiteSpace(fileName) && _byFileName.TryGetValue(fileName, out var nameMatch))
            return nameMatch;

        if (_byInstallDir.Count > 0 && normalized.Length > 0)
        {
            string fileNameNoExt = Path.GetFileNameWithoutExtension(trimmed);
            if (GameDirectoryScanner.IsIgnoredExecutable(fileNameNoExt))
                return null;

            foreach (var entry in _byInstallDir)
            {
                if (normalized.StartsWith(entry.PrefixWithSeparator, StringComparison.OrdinalIgnoreCase))
                    return entry.Profile;
            }
        }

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

    private readonly record struct InstallDirEntry(string PrefixWithSeparator, GameProfile Profile);
}
