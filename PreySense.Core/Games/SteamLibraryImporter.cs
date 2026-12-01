using Microsoft.Win32;
using PreySense.Mode;

namespace PreySense.Core.Games;

/// <summary>
/// Represents an installed Steam game parsed from Steam library manifests.
/// </summary>
public sealed class SteamGameEntry
{
    public int SteamAppId { get; init; }
    public string Name { get; init; } = string.Empty;
    public string InstallDirectory { get; init; } = string.Empty;
    public string LaunchUri => $"steam://rungameid/{SteamAppId}";
    public string? LocalArtworkPath { get; init; }
    public string? PrimaryExecutablePath { get; init; }
    public IReadOnlyList<string> CandidateExecutables { get; init; } = Array.Empty<string>();
    public bool AlreadyExists { get; init; }
    public string? ExistingProfileId { get; init; }

    public GameProfile ToGameProfile() => new()
    {
        Store = GameStorePlatform.Steam,
        StoreId = SteamAppId.ToString(System.Globalization.CultureInfo.InvariantCulture),
        DisplayName = Name,
        ExecutablePath = PrimaryExecutablePath ?? string.Empty,
        RuntimeExecutables = new List<string>(),
        LaunchTarget = LaunchUri,
        WorkingDirectory = !string.IsNullOrWhiteSpace(PrimaryExecutablePath)
            ? GameMetadataHelper.GetWorkingDirectory(PrimaryExecutablePath)
            : InstallDirectory,
        InstallDirectory = InstallDirectory,
        SteamAppId = SteamAppId,
        CachedArtworkPath = LocalArtworkPath
    };
}

/// <summary>
/// On-demand Steam library importer. Discovers Steam installation, parses
/// libraryfolders.vdf and appmanifest_*.acf, and locates local librarycache artwork.
/// </summary>
public sealed class SteamLibraryImporter
{
    private static readonly int[] IgnoredSteamAppIds =
    [
        228980 // Steamworks Common Redistributables
    ];

    /// <summary>
    /// Discovers the Steam installation directory via registry and common default paths.
    /// </summary>
    public static string? DiscoverSteamPath()
    {
        try
        {
            using var hkcu = Registry.CurrentUser.OpenSubKey(@"Software\Valve\Steam");
            if (hkcu?.GetValue("SteamPath") is string steamPath && Directory.Exists(steamPath))
                return Path.GetFullPath(steamPath);
        }
        catch { }

        try
        {
            using var hklm = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\WOW6432Node\Valve\Steam");
            if (hklm?.GetValue("InstallPath") is string installPath && Directory.Exists(installPath))
                return Path.GetFullPath(installPath);
        }
        catch { }

        string[] defaults =
        [
            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFilesX86), "Steam"),
            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "Steam")
        ];

        foreach (string candidate in defaults)
        {
            if (!string.IsNullOrWhiteSpace(candidate) && Directory.Exists(candidate))
                return Path.GetFullPath(candidate);
        }

        return null;
    }

    /// <summary>
    /// Imports installed Steam games from the discovered (or explicitly provided) Steam directory.
    /// </summary>
    public async Task<IReadOnlyList<SteamGameEntry>> ImportInstalledGamesAsync(
        string? steamPathOverride = null,
        IReadOnlyCollection<GameProfile>? existingProfiles = null,
        CancellationToken cancellationToken = default)
    {
        string? steamPath = !string.IsNullOrWhiteSpace(steamPathOverride)
            ? steamPathOverride
            : DiscoverSteamPath();

        if (string.IsNullOrWhiteSpace(steamPath) || !Directory.Exists(steamPath))
            return Array.Empty<SteamGameEntry>();

        return await Task.Run(() => ImportCore(steamPath, existingProfiles, cancellationToken), cancellationToken)
            .ConfigureAwait(false);
    }

    private static IReadOnlyList<SteamGameEntry> ImportCore(
        string steamPath,
        IReadOnlyCollection<GameProfile>? existingProfiles,
        CancellationToken cancellationToken)
    {
        var libraryPaths = new HashSet<string>(StringComparer.OrdinalIgnoreCase)
        {
            Path.GetFullPath(steamPath)
        };

        string vdfPath = Path.Combine(steamPath, "steamapps", "libraryfolders.vdf");
        if (File.Exists(vdfPath))
        {
            try
            {
                string vdfContent = File.ReadAllText(vdfPath);
                foreach (string lib in ParseLibraryFoldersVdf(vdfContent))
                {
                    if (Directory.Exists(lib))
                        libraryPaths.Add(Path.GetFullPath(lib));
                }
            }
            catch { }
        }

        var existingByAppId = new Dictionary<int, string>();
        var existingByDir = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        if (existingProfiles != null)
        {
            foreach (var p in existingProfiles)
            {
                if (p == null) continue;
                if (p.SteamAppId is int id)
                    existingByAppId.TryAdd(id, p.Id ?? string.Empty);
                if (!string.IsNullOrWhiteSpace(p.InstallDirectory))
                    existingByDir.TryAdd(NormalizeDir(p.InstallDirectory), p.Id ?? string.Empty);
            }
        }

        var seenAppIds = new HashSet<int>();
        var entries = new List<SteamGameEntry>();

        foreach (string libRoot in libraryPaths)
        {
            cancellationToken.ThrowIfCancellationRequested();

            string steamAppsDir = Path.Combine(libRoot, "steamapps");
            if (!Directory.Exists(steamAppsDir))
                continue;

            string[] manifests;
            try
            {
                manifests = Directory.GetFiles(steamAppsDir, "appmanifest_*.acf", SearchOption.TopDirectoryOnly);
            }
            catch
            {
                continue;
            }

            foreach (string manifestPath in manifests)
            {
                cancellationToken.ThrowIfCancellationRequested();
                try
                {
                    string acfContent = File.ReadAllText(manifestPath);
                    var parsed = ParseAppManifestAcf(acfContent, libRoot);
                    if (parsed == null)
                        continue;

                    if (IgnoredSteamAppIds.Contains(parsed.SteamAppId) || !seenAppIds.Add(parsed.SteamAppId))
                        continue;

                    string? artwork = FindLocalLibraryCacheArtwork(steamPath, parsed.SteamAppId);
                    var candidates = DiscoverExecutablesInGameDir(parsed.InstallDirectory, cancellationToken);
                    string? primaryExe = candidates.Count > 0 ? candidates[0] : null;

                    string? existingId = null;
                    if (existingByAppId.TryGetValue(parsed.SteamAppId, out string? byId))
                        existingId = byId;
                    else if (!string.IsNullOrWhiteSpace(parsed.InstallDirectory) &&
                             existingByDir.TryGetValue(NormalizeDir(parsed.InstallDirectory), out string? byDir))
                        existingId = byDir;

                    entries.Add(new SteamGameEntry
                    {
                        SteamAppId = parsed.SteamAppId,
                        Name = parsed.Name,
                        InstallDirectory = parsed.InstallDirectory,
                        LocalArtworkPath = artwork,
                        PrimaryExecutablePath = primaryExe,
                        CandidateExecutables = candidates,
                        AlreadyExists = existingId != null,
                        ExistingProfileId = existingId
                    });
                }
                catch (OperationCanceledException)
                {
                    throw;
                }
                catch { }
            }
        }

        return entries
            .OrderBy(e => e.Name, StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    /// <summary>
    /// Parses Steam's libraryfolders.vdf content and returns all configured library root paths.
    /// </summary>
    public static IReadOnlyList<string> ParseLibraryFoldersVdf(string content)
    {
        if (string.IsNullOrWhiteSpace(content))
            return Array.Empty<string>();

        var paths = new List<string>();
        var root = ParseVdfObject(content);
        if (!TryGetChildObject(root, "libraryfolders", out var foldersObj))
            foldersObj = root;

        foreach (var (key, value) in foldersObj)
        {
            if (value is string directPath)
            {
                if (int.TryParse(key, out _) && !string.IsNullOrWhiteSpace(directPath))
                    paths.Add(UnescapeVdfString(directPath));
            }
            else if (value is Dictionary<string, object> entryObj)
            {
                if (entryObj.TryGetValue("path", out object? pathObj) && pathObj is string pathStr && !string.IsNullOrWhiteSpace(pathStr))
                    paths.Add(UnescapeVdfString(pathStr));
            }
        }

        return paths
            .Select(p => p.Trim())
            .Where(p => p.Length > 0)
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    /// <summary>
    /// Parses an appmanifest_*.acf file and returns basic game metadata, or null if invalid.
    /// </summary>
    public static SteamAppManifest? ParseAppManifestAcf(string content, string? libraryRoot = null)
    {
        if (string.IsNullOrWhiteSpace(content))
            return null;

        var root = ParseVdfObject(content);
        if (!TryGetChildObject(root, "AppState", out var appState))
            appState = root;

        if (!appState.TryGetValue("appid", out object? appIdObj) ||
            appIdObj is not string appIdStr ||
            !int.TryParse(appIdStr.Trim(), out int appId) ||
            appId <= 0)
        {
            return null;
        }

        string name = appState.TryGetValue("name", out object? nameObj) && nameObj is string n
            ? UnescapeVdfString(n).Trim()
            : $"Steam App {appId}";

        string installDirName = appState.TryGetValue("installdir", out object? dirObj) && dirObj is string d
            ? UnescapeVdfString(d).Trim()
            : string.Empty;

        if (string.IsNullOrWhiteSpace(installDirName))
            return null;

        string resolvedInstallDir = !string.IsNullOrWhiteSpace(libraryRoot)
            ? Path.Combine(libraryRoot, "steamapps", "common", installDirName)
            : installDirName;

        return new SteamAppManifest(appId, name, resolvedInstallDir);
    }

    /// <summary>
    /// Checks Steam's local appcache/librarycache for an existing cover/header image for the given AppId.
    /// </summary>
    public static string? FindLocalLibraryCacheArtwork(string? steamPath, int steamAppId)
    {
        if (string.IsNullOrWhiteSpace(steamPath) || steamAppId <= 0)
            return null;

        string cacheDir = Path.Combine(steamPath, "appcache", "librarycache");
        if (!Directory.Exists(cacheDir))
            return null;

        // Prefer higher-resolution landscape headers for PreySense's 16:9 game cards; fall back to portrait covers.
        string appSubDir = Path.Combine(cacheDir, steamAppId.ToString());
        var candidates = new List<string>
        {
            Path.Combine(appSubDir, "library_header_2x.jpg"),
            Path.Combine(appSubDir, "header_2x.jpg"),
            Path.Combine(appSubDir, "capsule_616x353.jpg"),
            Path.Combine(appSubDir, "library_header.jpg"),
            Path.Combine(appSubDir, "header.jpg"),
            Path.Combine(cacheDir, $"{steamAppId}_header.jpg")
        };

        // Modern Steam clients store store assets under appcache/librarycache/<appid>/<content-hash>/.
        if (Directory.Exists(appSubDir))
        {
            try
            {
                foreach (string hashDir in Directory.GetDirectories(appSubDir).OrderBy(d => d, StringComparer.OrdinalIgnoreCase))
                {
                    candidates.Add(Path.Combine(hashDir, "library_header_2x.jpg"));
                    candidates.Add(Path.Combine(hashDir, "header_2x.jpg"));
                    candidates.Add(Path.Combine(hashDir, "capsule_616x353.jpg"));
                    candidates.Add(Path.Combine(hashDir, "library_header.jpg"));
                    candidates.Add(Path.Combine(hashDir, "header.jpg"));
                    candidates.Add(Path.Combine(hashDir, "library_600x900_2x.jpg"));
                    candidates.Add(Path.Combine(hashDir, "library_600x900.jpg"));
                    candidates.Add(Path.Combine(hashDir, "library_capsule.jpg"));
                }
            }
            catch { }
        }

        candidates.AddRange(
        [
            Path.Combine(appSubDir, "library_600x900_2x.jpg"),
            Path.Combine(appSubDir, "library_600x900.jpg"),
            Path.Combine(appSubDir, "library_capsule.jpg"),
            Path.Combine(cacheDir, $"{steamAppId}_library_600x900.jpg"),
            Path.Combine(cacheDir, $"{steamAppId}_icon.jpg")
        ]);

        foreach (string candidate in candidates)
        {
            try
            {
                var fi = new FileInfo(candidate);
                if (fi.Exists && fi.Length > 0)
                    return fi.FullName;
            }
            catch { }
        }

        return null;
    }

    private static IReadOnlyList<string> DiscoverExecutablesInGameDir(string installDir, CancellationToken cancellationToken)
    {
        if (string.IsNullOrWhiteSpace(installDir) || !Directory.Exists(installDir))
            return Array.Empty<string>();

        try
        {
            var scanner = new GameDirectoryScanner();
            var scanned = scanner.ScanAsync([installDir], maxDepth: 3, cancellationToken: cancellationToken)
                .GetAwaiter()
                .GetResult();
            return scanned.SelectMany(s => s.ExecutablePaths).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
        }
        catch (OperationCanceledException)
        {
            throw;
        }
        catch
        {
            return Array.Empty<string>();
        }
    }

    private static Dictionary<string, object> ParseVdfObject(string content)
    {
        int index = 0;
        return ParseVdfBlock(content, ref index);
    }

    private static Dictionary<string, object> ParseVdfBlock(string content, ref int index)
    {
        var result = new Dictionary<string, object>(StringComparer.OrdinalIgnoreCase);

        while (index < content.Length)
        {
            SkipWhitespaceAndComments(content, ref index);
            if (index >= content.Length)
                break;

            if (content[index] == '}')
            {
                index++;
                break;
            }

            string? key = ReadVdfToken(content, ref index);
            if (key == null)
                break;

            SkipWhitespaceAndComments(content, ref index);
            if (index >= content.Length)
                break;

            if (content[index] == '{')
            {
                index++;
                var child = ParseVdfBlock(content, ref index);
                result[key] = child;
            }
            else if (content[index] == '}')
            {
                index++;
                break;
            }
            else
            {
                string? value = ReadVdfToken(content, ref index);
                if (value != null)
                    result[key] = value;
            }
        }

        return result;
    }

    private static void SkipWhitespaceAndComments(string content, ref int index)
    {
        while (index < content.Length)
        {
            char c = content[index];
            if (char.IsWhiteSpace(c))
            {
                index++;
                continue;
            }

            if (c == '/' && index + 1 < content.Length && content[index + 1] == '/')
            {
                index += 2;
                while (index < content.Length && content[index] != '\n')
                    index++;
                continue;
            }

            break;
        }
    }

    private static string? ReadVdfToken(string content, ref int index)
    {
        SkipWhitespaceAndComments(content, ref index);
        if (index >= content.Length)
            return null;

        if (content[index] == '"')
        {
            index++;
            var sb = new System.Text.StringBuilder();
            while (index < content.Length)
            {
                char c = content[index++];
                if (c == '\\' && index < content.Length)
                {
                    char next = content[index++];
                    sb.Append(next);
                }
                else if (c == '"')
                {
                    break;
                }
                else
                {
                    sb.Append(c);
                }
            }
            return sb.ToString();
        }

        int start = index;
        while (index < content.Length && !char.IsWhiteSpace(content[index]) && content[index] != '{' && content[index] != '}')
            index++;

        return index > start ? content[start..index] : null;
    }

    private static bool TryGetChildObject(
        Dictionary<string, object> parent,
        string key,
        out Dictionary<string, object> child)
    {
        if (parent.TryGetValue(key, out object? obj) && obj is Dictionary<string, object> dict)
        {
            child = dict;
            return true;
        }

        child = null!;
        return false;
    }

    private static string UnescapeVdfString(string value)
        => value.Replace("\\\\", "\\", StringComparison.Ordinal);

    private static string NormalizeDir(string path)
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
}

public sealed record SteamAppManifest(int SteamAppId, string Name, string InstallDirectory);
