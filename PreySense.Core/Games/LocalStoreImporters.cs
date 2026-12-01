using System.Text;
using System.Text.Json;
using System.Xml.Linq;
using Microsoft.Win32;
using PreySense.Mode;

namespace PreySense.Core.Games;

public enum GameStorePlatform
{
    Epic,
    Gog,
    Xbox,
    Steam,
    Standalone
}

/// <summary>
/// Represents an installed game discovered from a local store manifest or registry entry
/// (Epic Games Launcher, GOG Galaxy / standalone, or Xbox / Microsoft Store).
/// </summary>
public sealed class StoreGameEntry
{
    public GameStorePlatform Platform { get; init; }
    public string StoreId { get; init; } = string.Empty;
    public string Name { get; init; } = string.Empty;
    public string InstallDirectory { get; init; } = string.Empty;
    public string LaunchTarget { get; init; } = string.Empty;
    public string? LaunchArguments { get; init; }
    public string? WorkingDirectory { get; init; }
    public string? PrimaryExecutablePath { get; init; }
    public IReadOnlyList<string> CandidateExecutables { get; init; } = Array.Empty<string>();
    public string? LocalArtworkPath { get; init; }
    public bool AlreadyExists { get; init; }
    public string? ExistingProfileId { get; init; }

    public GameProfile ToGameProfile() => new()
    {
        Store = Platform,
        StoreId = StoreId,
        DisplayName = Name,
        ExecutablePath = PrimaryExecutablePath ?? string.Empty,
        RuntimeExecutables = new List<string>(),
        LaunchTarget = !string.IsNullOrWhiteSpace(LaunchTarget) ? LaunchTarget : PrimaryExecutablePath,
        LaunchArguments = LaunchArguments,
        WorkingDirectory = !string.IsNullOrWhiteSpace(WorkingDirectory)
            ? WorkingDirectory
            : (!string.IsNullOrWhiteSpace(PrimaryExecutablePath)
                ? GameMetadataHelper.GetWorkingDirectory(PrimaryExecutablePath)
                : InstallDirectory),
        InstallDirectory = InstallDirectory,
        CachedArtworkPath = LocalArtworkPath
    };
}

internal static class LocalStoreImporterHelper
{
    public static string NormalizeDir(string? path)
    {
        if (string.IsNullOrWhiteSpace(path))
            return string.Empty;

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

    public static (Dictionary<string, string> ByDir, Dictionary<string, string> ByLaunchTarget, Dictionary<string, string> ByExe)
        BuildExistingLookups(IReadOnlyCollection<GameProfile>? existingProfiles)
    {
        var byDir = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var byTarget = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var byExe = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);

        if (existingProfiles == null)
            return (byDir, byTarget, byExe);

        foreach (var profile in existingProfiles)
        {
            if (profile == null)
                continue;

            string id = profile.Id ?? string.Empty;
            string dir = NormalizeDir(profile.InstallDirectory);
            if (dir.Length > 0)
                byDir.TryAdd(dir, id);

            if (!string.IsNullOrWhiteSpace(profile.LaunchTarget))
                byTarget.TryAdd(profile.LaunchTarget.Trim(), id);

            string exe = GameProfileStore.NormalizeExecutablePath(profile.ExecutablePath);
            if (exe.Length > 0)
                byExe.TryAdd(exe, id);
        }

        return (byDir, byTarget, byExe);
    }

    public static string? FindExistingProfileId(
        string? installDir,
        string? launchTarget,
        string? primaryExe,
        Dictionary<string, string> byDir,
        Dictionary<string, string> byTarget,
        Dictionary<string, string> byExe)
    {
        if (!string.IsNullOrWhiteSpace(launchTarget) && byTarget.TryGetValue(launchTarget.Trim(), out string? targetId))
            return targetId;

        string normExe = string.IsNullOrWhiteSpace(primaryExe) ? string.Empty : GameProfileStore.NormalizeExecutablePath(primaryExe);
        if (normExe.Length > 0 && byExe.TryGetValue(normExe, out string? exeId))
            return exeId;

        string normDir = NormalizeDir(installDir);
        if (normDir.Length > 0 && byDir.TryGetValue(normDir, out string? dirId))
            return dirId;

        return null;
    }

    public static IReadOnlyList<string> DiscoverExecutablesInDir(
        string? installDir,
        string? preferredExePath,
        CancellationToken cancellationToken)
    {
        var results = new List<string>();
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        if (!string.IsNullOrWhiteSpace(preferredExePath))
        {
            string normPref = NormalizeDir(preferredExePath);
            if (normPref.Length > 0 && seen.Add(normPref))
                results.Add(normPref);
        }

        if (string.IsNullOrWhiteSpace(installDir) || !Directory.Exists(installDir))
            return results;

        try
        {
            var stack = new Stack<(string Dir, int Depth)>();
            stack.Push((installDir, 0));

            while (stack.Count > 0)
            {
                cancellationToken.ThrowIfCancellationRequested();
                var (dir, depth) = stack.Pop();

                string[] files;
                try
                {
                    files = Directory.GetFiles(dir, "*.exe", SearchOption.TopDirectoryOnly);
                }
                catch
                {
                    continue;
                }

                foreach (string file in files)
                {
                    string nameNoExt = Path.GetFileNameWithoutExtension(file);
                    if (GameDirectoryScanner.IsIgnoredExecutable(nameNoExt))
                        continue;

                    string norm = NormalizeDir(file);
                    if (norm.Length > 0 && seen.Add(norm))
                        results.Add(norm);
                }

                if (depth >= 3)
                    continue;

                try
                {
                    foreach (string subDir in Directory.GetDirectories(dir))
                    {
                        var attrs = File.GetAttributes(subDir);
                        if ((attrs & FileAttributes.ReparsePoint) != 0)
                            continue;
                        stack.Push((subDir, depth + 1));
                    }
                }
                catch { }
            }
        }
        catch (OperationCanceledException)
        {
            throw;
        }
        catch { }

        return results;
    }
}

public sealed record EpicGameManifest(
    string AppName,
    string DisplayName,
    string InstallLocation,
    string? LaunchExecutable,
    string? LaunchCommand,
    string? CatalogNamespace,
    string? CatalogItemId,
    string LaunchUri);

/// <summary>
/// On-demand Epic Games Launcher importer. Parses local *.item JSON manifests under
/// %ProgramData%\Epic\EpicGamesLauncher\Data\Manifests without API keys or polling.
/// </summary>
public sealed class EpicLibraryImporter
{
    public static string DefaultManifestsDirectory => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
        "Epic",
        "EpicGamesLauncher",
        "Data",
        "Manifests");

    public async Task<IReadOnlyList<StoreGameEntry>> ImportInstalledGamesAsync(
        string? manifestsDirectoryOverride = null,
        IReadOnlyCollection<GameProfile>? existingProfiles = null,
        CancellationToken cancellationToken = default)
    {
        string manifestsDir = !string.IsNullOrWhiteSpace(manifestsDirectoryOverride)
            ? manifestsDirectoryOverride
            : DefaultManifestsDirectory;

        if (!Directory.Exists(manifestsDir))
            return Array.Empty<StoreGameEntry>();

        return await Task.Run(() => ImportCore(manifestsDir, existingProfiles, cancellationToken), cancellationToken)
            .ConfigureAwait(false);
    }

    private static IReadOnlyList<StoreGameEntry> ImportCore(
        string manifestsDir,
        IReadOnlyCollection<GameProfile>? existingProfiles,
        CancellationToken cancellationToken)
    {
        string[] itemFiles;
        try
        {
            itemFiles = Directory.GetFiles(manifestsDir, "*.item", SearchOption.TopDirectoryOnly);
        }
        catch
        {
            return Array.Empty<StoreGameEntry>();
        }

        var (byDir, byTarget, byExe) = LocalStoreImporterHelper.BuildExistingLookups(existingProfiles);
        var seenAppNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var entries = new List<StoreGameEntry>();

        foreach (string itemFile in itemFiles)
        {
            cancellationToken.ThrowIfCancellationRequested();
            try
            {
                string json = File.ReadAllText(itemFile);
                var parsed = ParseManifestItem(json);
                if (parsed == null || !seenAppNames.Add(parsed.AppName))
                    continue;

                string? preferredExe = null;
                if (!string.IsNullOrWhiteSpace(parsed.LaunchExecutable) && !string.IsNullOrWhiteSpace(parsed.InstallLocation))
                {
                    string combined = Path.Combine(parsed.InstallLocation, parsed.LaunchExecutable);
                    if (File.Exists(combined))
                        preferredExe = Path.GetFullPath(combined);
                }

                var candidates = LocalStoreImporterHelper.DiscoverExecutablesInDir(
                    parsed.InstallLocation,
                    preferredExe,
                    cancellationToken);

                string? primaryExe = preferredExe ?? (candidates.Count > 0 ? candidates[0] : null);
                string? existingId = LocalStoreImporterHelper.FindExistingProfileId(
                    parsed.InstallLocation,
                    parsed.LaunchUri,
                    primaryExe,
                    byDir,
                    byTarget,
                    byExe);

                entries.Add(new StoreGameEntry
                {
                    Platform = GameStorePlatform.Epic,
                    StoreId = parsed.AppName,
                    Name = parsed.DisplayName,
                    InstallDirectory = parsed.InstallLocation,
                    LaunchTarget = parsed.LaunchUri,
                    LaunchArguments = parsed.LaunchCommand,
                    WorkingDirectory = !string.IsNullOrWhiteSpace(primaryExe)
                        ? GameMetadataHelper.GetWorkingDirectory(primaryExe)
                        : parsed.InstallLocation,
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

        return entries
            .OrderBy(e => e.Name, StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    public static EpicGameManifest? ParseManifestItem(string jsonContent)
    {
        if (string.IsNullOrWhiteSpace(jsonContent))
            return null;

        try
        {
            using var doc = JsonDocument.Parse(jsonContent);
            var root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object)
                return null;

            if (TryGetBool(root, "bIsIncompleteInstall", out bool incomplete) && incomplete)
                return null;

            string? appName = GetString(root, "AppName");
            string? displayName = GetString(root, "DisplayName");
            string? installLocation = GetString(root, "InstallLocation");

            if (string.IsNullOrWhiteSpace(appName) ||
                string.IsNullOrWhiteSpace(displayName) ||
                string.IsNullOrWhiteSpace(installLocation))
            {
                return null;
            }

            string? launchExe = GetString(root, "LaunchExecutable");
            string? launchCmd = GetString(root, "LaunchCommand");
            string? catalogNamespace = GetString(root, "CatalogNamespace");
            string? catalogItemId = GetString(root, "CatalogItemId");

            string launchUri = BuildLaunchUri(catalogNamespace, catalogItemId, appName);

            return new EpicGameManifest(
                appName.Trim(),
                displayName.Trim(),
                LocalStoreImporterHelper.NormalizeDir(installLocation),
                string.IsNullOrWhiteSpace(launchExe) ? null : launchExe.Trim(),
                string.IsNullOrWhiteSpace(launchCmd) ? null : launchCmd.Trim(),
                string.IsNullOrWhiteSpace(catalogNamespace) ? null : catalogNamespace.Trim(),
                string.IsNullOrWhiteSpace(catalogItemId) ? null : catalogItemId.Trim(),
                launchUri);
        }
        catch
        {
            return null;
        }
    }

    public static string BuildLaunchUri(string? catalogNamespace, string? catalogItemId, string appName)
    {
        string escapedApp = Uri.EscapeDataString(appName.Trim());
        if (!string.IsNullOrWhiteSpace(catalogNamespace) && !string.IsNullOrWhiteSpace(catalogItemId))
        {
            string ns = Uri.EscapeDataString(catalogNamespace.Trim());
            string item = Uri.EscapeDataString(catalogItemId.Trim());
            return $"com.epicgames.launcher://apps/{ns}%3A{item}%3A{escapedApp}?action=launch&silent=true";
        }

        return $"com.epicgames.launcher://apps/{escapedApp}?action=launch&silent=true";
    }

    private static string? GetString(JsonElement obj, string propertyName)
    {
        if (obj.TryGetProperty(propertyName, out var prop) && prop.ValueKind == JsonValueKind.String)
            return prop.GetString();
        return null;
    }

    private static bool TryGetBool(JsonElement obj, string propertyName, out bool value)
    {
        value = false;
        if (!obj.TryGetProperty(propertyName, out var prop))
            return false;

        if (prop.ValueKind is JsonValueKind.True or JsonValueKind.False)
        {
            value = prop.GetBoolean();
            return true;
        }

        return false;
    }
}

public sealed record GogGameInfo(
    string GameId,
    string Name,
    string? RelativeExecutablePath,
    string? LaunchArguments,
    string? WorkingDirectory);

/// <summary>
/// On-demand GOG importer. Reads HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\* registry entries
/// and goggame-*.info / .ico metadata files.
/// </summary>
public sealed class GogLibraryImporter
{
    private const string GogWow64RegistryPath = @"SOFTWARE\WOW6432Node\GOG.com\Games";
    private const string GogNativeRegistryPath = @"SOFTWARE\GOG.com\Games";

    public async Task<IReadOnlyList<StoreGameEntry>> ImportInstalledGamesAsync(
        IReadOnlyCollection<GameProfile>? existingProfiles = null,
        CancellationToken cancellationToken = default)
    {
        return await Task.Run(() => ImportFromRegistryCore(existingProfiles, cancellationToken), cancellationToken)
            .ConfigureAwait(false);
    }

    public async Task<IReadOnlyList<StoreGameEntry>> ImportFromDirectoriesAsync(
        IEnumerable<string> gameDirectories,
        IReadOnlyCollection<GameProfile>? existingProfiles = null,
        CancellationToken cancellationToken = default)
    {
        if (gameDirectories == null)
            return Array.Empty<StoreGameEntry>();

        var dirs = gameDirectories
            .Where(d => !string.IsNullOrWhiteSpace(d) && Directory.Exists(d))
            .Select(LocalStoreImporterHelper.NormalizeDir)
            .Where(d => d.Length > 0)
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToList();

        if (dirs.Count == 0)
            return Array.Empty<StoreGameEntry>();

        return await Task.Run(() =>
        {
            var (byDir, byTarget, byExe) = LocalStoreImporterHelper.BuildExistingLookups(existingProfiles);
            var entries = new List<StoreGameEntry>();

            foreach (string dir in dirs)
            {
                cancellationToken.ThrowIfCancellationRequested();
                var entry = TryBuildEntryFromDirectory(dir, byDir, byTarget, byExe, cancellationToken);
                if (entry != null)
                    entries.Add(entry);
            }

            return (IReadOnlyList<StoreGameEntry>)entries
                .OrderBy(e => e.Name, StringComparer.OrdinalIgnoreCase)
                .ToList();
        }, cancellationToken).ConfigureAwait(false);
    }

    private static IReadOnlyList<StoreGameEntry> ImportFromRegistryCore(
        IReadOnlyCollection<GameProfile>? existingProfiles,
        CancellationToken cancellationToken)
    {
        var (byDir, byTarget, byExe) = LocalStoreImporterHelper.BuildExistingLookups(existingProfiles);
        var seenIds = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var entries = new List<StoreGameEntry>();

        ReadRegistryHive(Registry.LocalMachine, GogWow64RegistryPath, seenIds, entries, byDir, byTarget, byExe, cancellationToken);
        ReadRegistryHive(Registry.LocalMachine, GogNativeRegistryPath, seenIds, entries, byDir, byTarget, byExe, cancellationToken);

        return entries
            .OrderBy(e => e.Name, StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    private static void ReadRegistryHive(
        RegistryKey rootKey,
        string subKeyPath,
        HashSet<string> seenIds,
        List<StoreGameEntry> entries,
        Dictionary<string, string> byDir,
        Dictionary<string, string> byTarget,
        Dictionary<string, string> byExe,
        CancellationToken cancellationToken)
    {
        try
        {
            using var gamesKey = rootKey.OpenSubKey(subKeyPath);
            if (gamesKey == null)
                return;

            foreach (string subName in gamesKey.GetSubKeyNames())
            {
                cancellationToken.ThrowIfCancellationRequested();
                try
                {
                    using var gameKey = gamesKey.OpenSubKey(subName);
                    if (gameKey == null)
                        continue;

                    string? gameId = (gameKey.GetValue("gameID") as string)?.Trim();
                    if (string.IsNullOrWhiteSpace(gameId))
                        gameId = subName.Trim();

                    string? gameName = (gameKey.GetValue("gameName") as string)?.Trim();
                    string? installPath = (gameKey.GetValue("path") as string)?.Trim();
                    string? exePath = (gameKey.GetValue("exe") as string)?.Trim();
                    string? launchParam = (gameKey.GetValue("launchParam") as string)?.Trim();
                    string? workingDir = (gameKey.GetValue("workingDir") as string)?.Trim();

                    if (string.IsNullOrWhiteSpace(installPath) || !Directory.Exists(installPath))
                        continue;

                    if (!seenIds.Add(gameId))
                        continue;

                    string normInstallDir = LocalStoreImporterHelper.NormalizeDir(installPath);
                    var info = FindAndParseGogInfo(normInstallDir, gameId);

                    string resolvedName = !string.IsNullOrWhiteSpace(gameName)
                        ? gameName
                        : (info?.Name ?? Path.GetFileName(normInstallDir));

                    string? resolvedExe = ResolveGogExecutablePath(normInstallDir, exePath, info?.RelativeExecutablePath);
                    string? resolvedArgs = !string.IsNullOrWhiteSpace(launchParam) ? launchParam : info?.LaunchArguments;
                    string? resolvedWorkingDir = !string.IsNullOrWhiteSpace(workingDir)
                        ? workingDir
                        : (!string.IsNullOrWhiteSpace(info?.WorkingDirectory)
                            ? Path.Combine(normInstallDir, info.WorkingDirectory)
                            : (!string.IsNullOrWhiteSpace(resolvedExe)
                                ? GameMetadataHelper.GetWorkingDirectory(resolvedExe)
                                : normInstallDir));

                    var candidates = LocalStoreImporterHelper.DiscoverExecutablesInDir(normInstallDir, resolvedExe, cancellationToken);
                    string? primaryExe = resolvedExe ?? (candidates.Count > 0 ? candidates[0] : null);
                    string? iconPath = FindGogIcon(normInstallDir, gameId);

                    string launchTarget = primaryExe ?? string.Empty;
                    string? existingId = LocalStoreImporterHelper.FindExistingProfileId(
                        normInstallDir,
                        launchTarget,
                        primaryExe,
                        byDir,
                        byTarget,
                        byExe);

                    entries.Add(new StoreGameEntry
                    {
                        Platform = GameStorePlatform.Gog,
                        StoreId = gameId,
                        Name = resolvedName,
                        InstallDirectory = normInstallDir,
                        LaunchTarget = launchTarget,
                        LaunchArguments = string.IsNullOrWhiteSpace(resolvedArgs) ? null : resolvedArgs,
                        WorkingDirectory = resolvedWorkingDir,
                        PrimaryExecutablePath = primaryExe,
                        CandidateExecutables = candidates,
                        LocalArtworkPath = iconPath,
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
        catch { }
    }

    private static StoreGameEntry? TryBuildEntryFromDirectory(
        string installDir,
        Dictionary<string, string> byDir,
        Dictionary<string, string> byTarget,
        Dictionary<string, string> byExe,
        CancellationToken cancellationToken)
    {
        var info = FindAndParseGogInfo(installDir, null);
        if (info == null)
            return null;

        string? resolvedExe = ResolveGogExecutablePath(installDir, null, info.RelativeExecutablePath);
        var candidates = LocalStoreImporterHelper.DiscoverExecutablesInDir(installDir, resolvedExe, cancellationToken);
        string? primaryExe = resolvedExe ?? (candidates.Count > 0 ? candidates[0] : null);
        string? iconPath = FindGogIcon(installDir, info.GameId);
        string launchTarget = primaryExe ?? string.Empty;

        string? existingId = LocalStoreImporterHelper.FindExistingProfileId(
            installDir,
            launchTarget,
            primaryExe,
            byDir,
            byTarget,
            byExe);

        return new StoreGameEntry
        {
            Platform = GameStorePlatform.Gog,
            StoreId = info.GameId,
            Name = info.Name,
            InstallDirectory = installDir,
            LaunchTarget = launchTarget,
            LaunchArguments = info.LaunchArguments,
            WorkingDirectory = !string.IsNullOrWhiteSpace(info.WorkingDirectory)
                ? Path.Combine(installDir, info.WorkingDirectory)
                : (!string.IsNullOrWhiteSpace(primaryExe)
                    ? GameMetadataHelper.GetWorkingDirectory(primaryExe)
                    : installDir),
            PrimaryExecutablePath = primaryExe,
            CandidateExecutables = candidates,
            LocalArtworkPath = iconPath,
            AlreadyExists = existingId != null,
            ExistingProfileId = existingId
        };
    }

    internal static void RecoverLegacyStoreIdentity(GameProfile profile)
    {
        // The legacy GOG importer stored the install root and executable but omitted the store ID.
        if (profile.Store.HasValue || profile.EffectiveStore != GameStorePlatform.Standalone ||
            profile.InstallDirectory is not { } installDirectory || !Path.IsPathFullyQualified(installDirectory) ||
            string.IsNullOrEmpty(profile.ExecutablePath) || !Path.IsPathFullyQualified(profile.ExecutablePath) ||
            string.IsNullOrWhiteSpace(profile.LaunchTarget))
            return;

        string executable = GameProfileStore.NormalizeExecutablePath(profile.ExecutablePath);
        if (executable.Length == 0 || !string.Equals(executable,
                GameProfileStore.NormalizeExecutablePath(profile.LaunchTarget), StringComparison.OrdinalIgnoreCase))
            return;

        string? matchedId = null;
        try
        {
            foreach (string file in Directory.EnumerateFiles(installDirectory, "goggame-*.info", SearchOption.TopDirectoryOnly))
            {
                var info = ParseGogInfoJson(File.ReadAllText(file));
                if (info is null ||
                    !string.Equals(Path.GetFileName(file), $"goggame-{info.GameId}.info", StringComparison.OrdinalIgnoreCase) ||
                    !string.Equals(executable, ResolveGogExecutablePath(installDirectory, null, info.RelativeExecutablePath),
                        StringComparison.OrdinalIgnoreCase))
                    continue;

                if (matchedId is not null && !string.Equals(matchedId, info.GameId, StringComparison.OrdinalIgnoreCase))
                    return;
                matchedId = info.GameId;
            }
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or ArgumentException)
        {
            return;
        }

        if (matchedId is not null)
        {
            profile.Store = GameStorePlatform.Gog;
            profile.StoreId = matchedId;
        }
    }

    private static string? ResolveGogExecutablePath(string installDir, string? regExe, string? infoRelExe)
    {
        if (!string.IsNullOrWhiteSpace(regExe))
        {
            string candidate = Path.IsPathRooted(regExe) ? regExe : Path.Combine(installDir, regExe);
            if (File.Exists(candidate))
                return Path.GetFullPath(candidate);
        }

        if (!string.IsNullOrWhiteSpace(infoRelExe))
        {
            string candidate = Path.IsPathRooted(infoRelExe) ? infoRelExe : Path.Combine(installDir, infoRelExe);
            if (File.Exists(candidate))
                return Path.GetFullPath(candidate);
        }

        return null;
    }

    private static GogGameInfo? FindAndParseGogInfo(string installDir, string? gameId)
    {
        try
        {
            if (!string.IsNullOrWhiteSpace(gameId))
            {
                string exactPath = Path.Combine(installDir, $"goggame-{gameId}.info");
                if (File.Exists(exactPath))
                    return ParseGogInfoJson(File.ReadAllText(exactPath));
            }

            foreach (string file in Directory.GetFiles(installDir, "goggame-*.info", SearchOption.TopDirectoryOnly))
            {
                var parsed = ParseGogInfoJson(File.ReadAllText(file));
                if (parsed != null)
                    return parsed;
            }
        }
        catch { }

        return null;
    }

    private static string? FindGogIcon(string installDir, string? gameId)
    {
        try
        {
            if (!string.IsNullOrWhiteSpace(gameId))
            {
                string exactIco = Path.Combine(installDir, $"goggame-{gameId}.ico");
                if (File.Exists(exactIco))
                    return Path.GetFullPath(exactIco);
            }

            string? anyIco = Directory.GetFiles(installDir, "goggame-*.ico", SearchOption.TopDirectoryOnly).FirstOrDefault();
            return anyIco != null ? Path.GetFullPath(anyIco) : null;
        }
        catch
        {
            return null;
        }
    }

    public static GogGameInfo? ParseGogInfoJson(string jsonContent)
    {
        if (string.IsNullOrWhiteSpace(jsonContent))
            return null;

        try
        {
            using var doc = JsonDocument.Parse(jsonContent);
            var root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object)
                return null;

            string? gameId = root.TryGetProperty("gameId", out var idProp) && idProp.ValueKind == JsonValueKind.String
                ? idProp.GetString()?.Trim()
                : null;
            string? name = root.TryGetProperty("name", out var nameProp) && nameProp.ValueKind == JsonValueKind.String
                ? nameProp.GetString()?.Trim()
                : null;

            if (string.IsNullOrWhiteSpace(gameId) || string.IsNullOrWhiteSpace(name))
                return null;

            string? relExe = null;
            string? args = null;
            string? workingDir = null;

            if (root.TryGetProperty("playTasks", out var tasksProp) && tasksProp.ValueKind == JsonValueKind.Array)
            {
                JsonElement? selectedTask = null;
                foreach (var task in tasksProp.EnumerateArray())
                {
                    if (task.ValueKind != JsonValueKind.Object)
                        continue;

                    bool isPrimary = task.TryGetProperty("isPrimary", out var prim) && prim.ValueKind == JsonValueKind.True;
                    string? type = task.TryGetProperty("type", out var typeProp) && typeProp.ValueKind == JsonValueKind.String
                        ? typeProp.GetString()
                        : null;

                    if (string.Equals(type, "FileTask", StringComparison.OrdinalIgnoreCase) || type == null)
                    {
                        if (isPrimary)
                        {
                            selectedTask = task;
                            break;
                        }
                        selectedTask ??= task;
                    }
                }

                if (selectedTask is JsonElement chosen)
                {
                    if (chosen.TryGetProperty("path", out var pathProp) && pathProp.ValueKind == JsonValueKind.String)
                        relExe = pathProp.GetString()?.Trim();
                    if (chosen.TryGetProperty("arguments", out var argsProp) && argsProp.ValueKind == JsonValueKind.String)
                        args = argsProp.GetString()?.Trim();
                    if (chosen.TryGetProperty("workingDir", out var wdProp) && wdProp.ValueKind == JsonValueKind.String)
                        workingDir = wdProp.GetString()?.Trim();
                }
            }

            return new GogGameInfo(
                gameId,
                name,
                string.IsNullOrWhiteSpace(relExe) ? null : relExe,
                string.IsNullOrWhiteSpace(args) ? null : args,
                string.IsNullOrWhiteSpace(workingDir) ? null : workingDir);
        }
        catch
        {
            return null;
        }
    }
}

public sealed record XboxGameConfig(
    string DisplayName,
    string? IdentityName,
    string? ExecutableName,
    string ApplicationId,
    string? LogoRelativePath);

/// <summary>
/// On-demand Xbox / Microsoft Store importer. Scans .GamingRoot / XboxGames folders for
/// MicrosoftGame.Config manifests and resolves AUMIDs for shell:AppsFolder\ launching.
/// </summary>
public sealed class XboxLibraryImporter
{
    public async Task<IReadOnlyList<StoreGameEntry>> ImportInstalledGamesAsync(
        IEnumerable<string>? xboxRootOverrides = null,
        IReadOnlyCollection<GameProfile>? existingProfiles = null,
        CancellationToken cancellationToken = default)
    {
        return await Task.Run(() =>
        {
            var roots = xboxRootOverrides != null
                ? xboxRootOverrides
                    .Where(r => !string.IsNullOrWhiteSpace(r) && Directory.Exists(r))
                    .Select(LocalStoreImporterHelper.NormalizeDir)
                    .Where(r => r.Length > 0)
                    .Distinct(StringComparer.OrdinalIgnoreCase)
                    .ToList()
                : DiscoverXboxGameRoots();

            if (roots.Count == 0)
                return Array.Empty<StoreGameEntry>();

            var familyNamesByDir = BuildInstalledPackageFamilyLookup();
            var (byDir, byTarget, byExe) = LocalStoreImporterHelper.BuildExistingLookups(existingProfiles);
            var seenDirs = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var entries = new List<StoreGameEntry>();

            foreach (string root in roots)
            {
                cancellationToken.ThrowIfCancellationRequested();
                string[] gameDirs;
                try
                {
                    gameDirs = Directory.GetDirectories(root);
                }
                catch
                {
                    continue;
                }

                foreach (string gameDir in gameDirs)
                {
                    cancellationToken.ThrowIfCancellationRequested();
                    string normGameDir = LocalStoreImporterHelper.NormalizeDir(gameDir);
                    if (normGameDir.Length == 0 || !seenDirs.Add(normGameDir))
                        continue;

                    string? configPath = FindMicrosoftGameConfig(normGameDir);
                    if (configPath == null)
                        continue;

                    try
                    {
                        string xml = File.ReadAllText(configPath);
                        var parsed = ParseMicrosoftGameConfig(xml);
                        if (parsed == null)
                            continue;

                        string configDir = Path.GetDirectoryName(configPath) ?? normGameDir;
                        string? preferredExe = null;
                        if (!string.IsNullOrWhiteSpace(parsed.ExecutableName))
                        {
                            string candidate = Path.Combine(configDir, parsed.ExecutableName);
                            if (File.Exists(candidate))
                                preferredExe = Path.GetFullPath(candidate);
                        }

                        var candidates = LocalStoreImporterHelper.DiscoverExecutablesInDir(configDir, preferredExe, cancellationToken);
                        string? primaryExe = preferredExe ?? (candidates.Count > 0 ? candidates[0] : null);

                        string? familyName = ResolvePackageFamilyName(normGameDir, configDir, parsed.IdentityName, familyNamesByDir);
                        string launchTarget = !string.IsNullOrWhiteSpace(familyName)
                            ? $"shell:AppsFolder\\{familyName}!{parsed.ApplicationId}"
                            : (primaryExe ?? string.Empty);

                        string? artworkPath = null;
                        if (!string.IsNullOrWhiteSpace(parsed.LogoRelativePath))
                        {
                            string logoCandidate = Path.Combine(configDir, parsed.LogoRelativePath);
                            if (File.Exists(logoCandidate))
                                artworkPath = Path.GetFullPath(logoCandidate);
                        }

                        string? existingId = LocalStoreImporterHelper.FindExistingProfileId(
                            normGameDir,
                            launchTarget,
                            primaryExe,
                            byDir,
                            byTarget,
                            byExe);

                        entries.Add(new StoreGameEntry
                        {
                            Platform = GameStorePlatform.Xbox,
                            StoreId = familyName ?? parsed.IdentityName ?? Path.GetFileName(normGameDir),
                            Name = parsed.DisplayName,
                            InstallDirectory = configDir,
                            LaunchTarget = launchTarget,
                            WorkingDirectory = !string.IsNullOrWhiteSpace(primaryExe)
                                ? GameMetadataHelper.GetWorkingDirectory(primaryExe)
                                : configDir,
                            PrimaryExecutablePath = primaryExe,
                            CandidateExecutables = candidates,
                            LocalArtworkPath = artworkPath,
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

            return (IReadOnlyList<StoreGameEntry>)entries
                .OrderBy(e => e.Name, StringComparer.OrdinalIgnoreCase)
                .ToList();
        }, cancellationToken).ConfigureAwait(false);
    }

    public static IReadOnlyList<string> DiscoverXboxGameRoots()
    {
        var roots = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        try
        {
            foreach (var drive in DriveInfo.GetDrives())
            {
                if (!drive.IsReady || drive.DriveType != DriveType.Fixed)
                    continue;

                string driveRoot = drive.RootDirectory.FullName;
                string gamingRootFile = Path.Combine(driveRoot, ".GamingRoot");
                if (File.Exists(gamingRootFile))
                {
                    try
                    {
                        string? rel = ParseGamingRoot(File.ReadAllBytes(gamingRootFile));
                        if (!string.IsNullOrWhiteSpace(rel))
                        {
                            string full = LocalStoreImporterHelper.NormalizeDir(Path.Combine(driveRoot, rel));
                            if (full.Length > 0 && Directory.Exists(full))
                                roots.Add(full);
                        }
                    }
                    catch { }
                }

                string defaultXboxGames = LocalStoreImporterHelper.NormalizeDir(Path.Combine(driveRoot, "XboxGames"));
                if (defaultXboxGames.Length > 0 && Directory.Exists(defaultXboxGames))
                    roots.Add(defaultXboxGames);
            }
        }
        catch { }

        return roots.ToList();
    }

    /// <summary>
    /// Parses a Windows .GamingRoot file (RGBX header + 4-byte version + UTF-16LE relative path).
    /// </summary>
    public static string? ParseGamingRoot(byte[]? bytes)
    {
        if (bytes == null || bytes.Length == 0)
            return null;

        // Standard .GamingRoot binary format: "RGBX" (4 bytes) + uint32 (4 bytes) + UTF-16LE null-terminated path
        if (bytes.Length > 8 &&
            bytes[0] == (byte)'R' &&
            bytes[1] == (byte)'G' &&
            bytes[2] == (byte)'B' &&
            bytes[3] == (byte)'X')
        {
            string decoded = Encoding.Unicode.GetString(bytes, 8, bytes.Length - 8);
            int nullIdx = decoded.IndexOf('\0');
            if (nullIdx >= 0)
                decoded = decoded[..nullIdx];

            string trimmed = decoded.Trim().TrimStart(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
            return trimmed.Length > 0 ? trimmed : null;
        }

        string textFallback = Encoding.UTF8.GetString(bytes).Trim('\0', ' ', '\r', '\n');
        return textFallback.Length > 0 ? textFallback : null;
    }

    public static XboxGameConfig? ParseMicrosoftGameConfig(string xmlContent)
    {
        if (string.IsNullOrWhiteSpace(xmlContent))
            return null;

        try
        {
            var doc = XDocument.Parse(xmlContent);
            var root = doc.Root;
            if (root == null || !string.Equals(root.Name.LocalName, "Game", StringComparison.OrdinalIgnoreCase))
                return null;

            var identityEl = root.Elements().FirstOrDefault(e => e.Name.LocalName == "Identity");
            string? identityName = identityEl?.Attribute("Name")?.Value?.Trim();

            var visualsEl = root.Elements().FirstOrDefault(e => e.Name.LocalName == "ShellVisuals");
            string? displayName = visualsEl?.Attribute("DefaultDisplayName")?.Value?.Trim();
            string? logoPath = visualsEl?.Attribute("Square150x150Logo")?.Value?.Trim()
                ?? visualsEl?.Attribute("StoreLogo")?.Value?.Trim()
                ?? visualsEl?.Attribute("Square44x44Logo")?.Value?.Trim();

            if (string.IsNullOrWhiteSpace(displayName))
                displayName = identityName;

            if (string.IsNullOrWhiteSpace(displayName))
                return null;

            string? executableName = null;
            string applicationId = "App";

            var exeListEl = root.Elements().FirstOrDefault(e => e.Name.LocalName == "ExecutableList");
            var exeEl = exeListEl?.Elements().FirstOrDefault(e => e.Name.LocalName == "Executable");
            if (exeEl != null)
            {
                executableName = exeEl.Attribute("Name")?.Value?.Trim();
                string? idAttr = exeEl.Attribute("Id")?.Value?.Trim();
                if (!string.IsNullOrWhiteSpace(idAttr))
                    applicationId = idAttr;
            }

            return new XboxGameConfig(
                displayName,
                string.IsNullOrWhiteSpace(identityName) ? null : identityName,
                string.IsNullOrWhiteSpace(executableName) ? null : executableName,
                applicationId,
                string.IsNullOrWhiteSpace(logoPath) ? null : logoPath);
        }
        catch
        {
            return null;
        }
    }

    private static string? FindMicrosoftGameConfig(string gameDir)
    {
        string contentConfig = Path.Combine(gameDir, "Content", "MicrosoftGame.Config");
        if (File.Exists(contentConfig))
            return contentConfig;

        string directConfig = Path.Combine(gameDir, "MicrosoftGame.Config");
        if (File.Exists(directConfig))
            return directConfig;

        return null;
    }

    private static Dictionary<string, string> BuildInstalledPackageFamilyLookup()
    {
        var map = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        const string packagesSubKey = @"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

        try
        {
            using var packagesKey = Registry.CurrentUser.OpenSubKey(packagesSubKey);
            if (packagesKey == null)
                return map;

            foreach (string fullName in packagesKey.GetSubKeyNames())
            {
                try
                {
                    using var pkgKey = packagesKey.OpenSubKey(fullName);
                    if (pkgKey == null)
                        continue;

                    string? rootFolder = pkgKey.GetValue("PackageRootFolder") as string;
                    string? familyName = ExtractPackageFamilyNameFromFullName(fullName);
                    if (!string.IsNullOrWhiteSpace(rootFolder) && !string.IsNullOrWhiteSpace(familyName))
                    {
                        string norm = LocalStoreImporterHelper.NormalizeDir(rootFolder);
                        if (norm.Length > 0)
                            map.TryAdd(norm, familyName);
                    }
                }
                catch { }
            }
        }
        catch { }

        return map;
    }

    private static string? ResolvePackageFamilyName(
        string gameDir,
        string configDir,
        string? identityName,
        Dictionary<string, string> familyNamesByDir)
    {
        if (familyNamesByDir.TryGetValue(configDir, out string? byConfigDir))
            return byConfigDir;

        if (familyNamesByDir.TryGetValue(gameDir, out string? byGameDir))
            return byGameDir;

        if (!string.IsNullOrWhiteSpace(identityName))
        {
            foreach (var (_, family) in familyNamesByDir)
            {
                if (family.StartsWith(identityName + "_", StringComparison.OrdinalIgnoreCase))
                    return family;
            }
        }

        return null;
    }

    internal static string? ExtractPackageFamilyNameFromFullName(string packageFullName)
    {
        if (string.IsNullOrWhiteSpace(packageFullName))
            return null;

        // PackageFullName format: <Name>_<Version>_<Arch>_<ResourceId>_<PublisherId>
        string[] parts = packageFullName.Split('_');
        if (parts.Length < 5)
            return null;

        return $"{parts[0]}_{parts[^1]}";
    }
}
