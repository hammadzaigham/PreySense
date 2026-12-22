using PreySense.Mode;

namespace PreySense.Core.Games;

/// <summary>
/// Represents a discovered game candidate from scanning a directory.
/// </summary>
public sealed class ScannedGameCandidate
{
    public string DisplayName { get; init; } = string.Empty;
    public string PrimaryExecutablePath { get; init; } = string.Empty;
    public string InstallDirectory { get; init; } = string.Empty;
    public string? WorkingDirectory { get; init; }
    public IReadOnlyList<string> ExecutablePaths { get; init; } = Array.Empty<string>();
    public bool AlreadyExists { get; init; }
    public string? ExistingProfileId { get; init; }
}

/// <summary>
/// On-demand, cancellable game directory scanner with junction/loop safety,
/// utility executable filtering, folder grouping, and duplicate detection.
/// </summary>
public sealed class GameDirectoryScanner
{
    private static readonly string[] ExcludedDirectoryNames =
    [
        "_commonredist",
        "__installer",
        "anticheat",
        "battleye",
        "crashhandler",
        "crashreport",
        "crashreporter",
        "directx",
        "dotnet",
        "easyanticheat",
        "installer",
        "prerequisites",
        "redist",
        "redistributables",
        "support",
        "vcredist"
    ];

    private static readonly string[] IgnoredExecutableSubstrings =
    [
        "unins",
        "uninstall",
        "setup",
        "redist",
        "vcredist",
        "vc_redist",
        "dxsetup",
        "dotnetfx",
        "crashreport",
        "crashhandler",
        "crashpad",
        "unitycrashhandler",
        "ue4prereq",
        "ueprereq",
        "prereq",
        "easyanticheat",
        "eac_",
        "battleye",
        "beservice",
        "updater",
        "autoupdate",
        "configtool",
        "webhelper",
        "cefprocess",
        "telemetry",
        "diagnostics",
        "installer",
        "downloader",
        "bootstrapper",
        "crashreporter",
        "crash_reporter",
        "subprocess",
        "webview",
        "cefsharp",
        "eula"
    ];

    private static readonly string[] DeprioritizedExecutableSubstrings =
    [
        "launcher",
        "settings",
        "config",
        "helper",
        "update",
        "server",
        "dedicated",
        "benchmark",
        "editor"
    ];

    /// <summary>
    /// Scans the specified root directories synchronously on the caller's thread and returns grouped game candidates.
    /// </summary>
    public IReadOnlyList<ScannedGameCandidate> Scan(
        IEnumerable<string> rootDirectories,
        IReadOnlyCollection<GameProfile>? existingProfiles = null,
        int maxDepth = 4,
        CancellationToken cancellationToken = default)
    {
        if (rootDirectories == null)
            return Array.Empty<ScannedGameCandidate>();

        var roots = rootDirectories
            .Where(d => !string.IsNullOrWhiteSpace(d))
            .Select(NormalizePath)
            .Where(d => d.Length > 0 && Directory.Exists(d))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToList();

        if (roots.Count == 0)
            return Array.Empty<ScannedGameCandidate>();

        return ScanCore(roots, existingProfiles, Math.Clamp(maxDepth, 1, 10), cancellationToken);
    }

    /// <summary>
    /// Scans the specified root directories on demand and returns grouped game candidates.
    /// </summary>
    public async Task<IReadOnlyList<ScannedGameCandidate>> ScanAsync(
        IEnumerable<string> rootDirectories,
        IReadOnlyCollection<GameProfile>? existingProfiles = null,
        int maxDepth = 4,
        CancellationToken cancellationToken = default)
    {
        if (rootDirectories == null)
            return Array.Empty<ScannedGameCandidate>();

        var roots = rootDirectories
            .Where(d => !string.IsNullOrWhiteSpace(d))
            .Select(NormalizePath)
            .Where(d => d.Length > 0 && Directory.Exists(d))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToList();

        if (roots.Count == 0)
            return Array.Empty<ScannedGameCandidate>();

        return await Task.Run(() => ScanCore(roots, existingProfiles, Math.Clamp(maxDepth, 1, 10), cancellationToken), cancellationToken)
            .ConfigureAwait(false);
    }

    private static IReadOnlyList<ScannedGameCandidate> ScanCore(
        IReadOnlyList<string> roots,
        IReadOnlyCollection<GameProfile>? existingProfiles,
        int maxDepth,
        CancellationToken cancellationToken)
    {
        var visitedDirs = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var groupedExes = new Dictionary<string, List<ExeEntry>>(StringComparer.OrdinalIgnoreCase);

        foreach (string root in roots)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (IsReparsePoint(root))
                continue;

            ScanDirectoryRecursive(root, root, depth: 0, maxDepth, visitedDirs, groupedExes, cancellationToken);
        }

        var existingByExe = BuildExistingExeLookup(existingProfiles);
        var existingByDir = BuildExistingDirLookup(existingProfiles);

        var results = new List<ScannedGameCandidate>(groupedExes.Count);
        foreach (var (gameFolder, entries) in groupedExes)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (entries.Count == 0)
                continue;

            string folderName = Path.GetFileName(gameFolder);
            var ordered = entries
                .OrderByDescending(e => ScoreExecutable(e, folderName))
                .ThenByDescending(e => e.FileSize)
                .ThenBy(e => e.FullPath, StringComparer.OrdinalIgnoreCase)
                .ToList();

            var primary = ordered[0];
            var allPaths = ordered.Select(e => e.FullPath).Distinct(StringComparer.OrdinalIgnoreCase).ToList();

            string? existingId = FindExistingProfileId(allPaths, gameFolder, existingByExe, existingByDir);
            string displayName = GameMetadataHelper.ExtractDisplayName(primary.FullPath);
            if (string.IsNullOrWhiteSpace(displayName))
                displayName = folderName;

            results.Add(new ScannedGameCandidate
            {
                DisplayName = displayName,
                PrimaryExecutablePath = primary.FullPath,
                InstallDirectory = gameFolder,
                WorkingDirectory = GameMetadataHelper.GetWorkingDirectory(primary.FullPath),
                ExecutablePaths = allPaths,
                AlreadyExists = existingId != null,
                ExistingProfileId = existingId
            });
        }

        return results
            .OrderBy(r => r.DisplayName, StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    private static void ScanDirectoryRecursive(
        string root,
        string currentDir,
        int depth,
        int maxDepth,
        HashSet<string> visitedDirs,
        Dictionary<string, List<ExeEntry>> groupedExes,
        CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();

        string normalized = NormalizePath(currentDir);
        if (normalized.Length == 0 || !visitedDirs.Add(normalized))
            return;

        string[] files;
        try
        {
            files = Directory.GetFiles(normalized, "*.exe", SearchOption.TopDirectoryOnly);
        }
        catch (UnauthorizedAccessException)
        {
            return;
        }
        catch (IOException)
        {
            return;
        }

        string gameGroupFolder = ResolveGameGroupFolder(root, normalized);
        foreach (string file in files)
        {
            cancellationToken.ThrowIfCancellationRequested();

            string fileNameNoExt = Path.GetFileNameWithoutExtension(file);
            if (IsIgnoredExecutable(fileNameNoExt))
                continue;

            long size = 0;
            try
            {
                var fi = new FileInfo(file);
                if (!fi.Exists || (fi.Attributes & FileAttributes.ReparsePoint) != 0)
                    continue;
                size = fi.Length;
            }
            catch (UnauthorizedAccessException)
            {
                continue;
            }
            catch (IOException)
            {
                continue;
            }

            if (!groupedExes.TryGetValue(gameGroupFolder, out var list))
            {
                list = new List<ExeEntry>();
                groupedExes[gameGroupFolder] = list;
            }
            list.Add(new ExeEntry(NormalizePath(file), fileNameNoExt, size));
        }

        if (depth >= maxDepth)
            return;

        string[] subDirs;
        try
        {
            subDirs = Directory.GetDirectories(normalized);
        }
        catch (UnauthorizedAccessException)
        {
            return;
        }
        catch (IOException)
        {
            return;
        }

        foreach (string subDir in subDirs)
        {
            cancellationToken.ThrowIfCancellationRequested();

            string dirName = Path.GetFileName(subDir);
            if (IsExcludedDirectory(dirName) || IsReparsePoint(subDir))
                continue;

            ScanDirectoryRecursive(root, subDir, depth + 1, maxDepth, visitedDirs, groupedExes, cancellationToken);
        }
    }

    private static string ResolveGameGroupFolder(string root, string currentDir)
    {
        if (string.Equals(root, currentDir, StringComparison.OrdinalIgnoreCase))
            return currentDir;

        string relative = Path.GetRelativePath(root, currentDir);
        int sepIdx = relative.IndexOfAny([Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar]);
        string topSubFolder = sepIdx >= 0 ? relative[..sepIdx] : relative;
        return NormalizePath(Path.Combine(root, topSubFolder));
    }

    internal static bool IsIgnoredExecutable(string fileNameWithoutExtension)
    {
        if (string.IsNullOrWhiteSpace(fileNameWithoutExtension))
            return true;

        string lower = fileNameWithoutExtension.ToLowerInvariant();
        foreach (string token in IgnoredExecutableSubstrings)
        {
            if (lower.Contains(token, StringComparison.Ordinal))
                return true;
        }
        return false;
    }

    private static bool IsExcludedDirectory(string directoryName)
    {
        if (string.IsNullOrWhiteSpace(directoryName))
            return true;

        string lower = directoryName.ToLowerInvariant();
        foreach (string excluded in ExcludedDirectoryNames)
        {
            if (lower.Equals(excluded, StringComparison.Ordinal) || lower.Contains(excluded, StringComparison.Ordinal))
                return true;
        }
        return false;
    }

    private static bool IsReparsePoint(string path)
    {
        try
        {
            var attrs = File.GetAttributes(path);
            return (attrs & FileAttributes.ReparsePoint) != 0;
        }
        catch
        {
            return true;
        }
    }

    private static int ScoreExecutable(ExeEntry entry, string gameFolderName)
    {
        int score = 0;
        string name = entry.FileNameWithoutExtension;
        string lower = name.ToLowerInvariant();

        if (!string.IsNullOrWhiteSpace(gameFolderName) &&
            name.Contains(gameFolderName.Replace(" ", string.Empty), StringComparison.OrdinalIgnoreCase))
        {
            score += 50;
        }

        if (lower.Contains("shipping", StringComparison.Ordinal))
            score += 30;

        foreach (string deprio in DeprioritizedExecutableSubstrings)
        {
            if (lower.Contains(deprio, StringComparison.Ordinal))
                score -= 40;
        }

        return score;
    }

    private static Dictionary<string, string> BuildExistingExeLookup(IReadOnlyCollection<GameProfile>? profiles)
    {
        var map = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        if (profiles == null)
            return map;

        foreach (var profile in profiles)
        {
            if (profile == null) continue;
            string id = profile.Id ?? string.Empty;

            if (!string.IsNullOrWhiteSpace(profile.ExecutablePath))
            {
                string norm = GameProfileStore.NormalizeExecutablePath(profile.ExecutablePath);
                if (norm.Length > 0)
                    map.TryAdd(norm, id);
            }

            if (profile.RuntimeExecutables != null)
            {
                foreach (string rt in profile.RuntimeExecutables)
                {
                    if (string.IsNullOrWhiteSpace(rt)) continue;
                    string norm = GameProfileStore.NormalizeExecutablePath(rt);
                    if (norm.Length > 0)
                        map.TryAdd(norm, id);
                }
            }
        }

        return map;
    }

    private static Dictionary<string, string> BuildExistingDirLookup(IReadOnlyCollection<GameProfile>? profiles)
    {
        var map = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        if (profiles == null)
            return map;

        foreach (var profile in profiles)
        {
            if (profile == null || string.IsNullOrWhiteSpace(profile.InstallDirectory))
                continue;

            string norm = NormalizePath(profile.InstallDirectory);
            if (norm.Length > 0)
                map.TryAdd(norm, profile.Id ?? string.Empty);
        }

        return map;
    }

    private static string? FindExistingProfileId(
        IReadOnlyList<string> candidateExes,
        string installDir,
        Dictionary<string, string> existingByExe,
        Dictionary<string, string> existingByDir)
    {
        foreach (string exe in candidateExes)
        {
            if (existingByExe.TryGetValue(exe, out string? id))
                return id;
        }

        if (existingByDir.TryGetValue(installDir, out string? dirId))
            return dirId;

        return null;
    }

    private static string NormalizePath(string path)
    {
        try
        {
            return Path.GetFullPath(path.Trim())
                .TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
        }
        catch
        {
            return string.Empty;
        }
    }

    private readonly record struct ExeEntry(string FullPath, string FileNameWithoutExtension, long FileSize);
}
