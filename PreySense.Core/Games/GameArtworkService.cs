using System.Buffers.Binary;
using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using PreySense.Core.Configuration;
using PreySense.Mode;

namespace PreySense.Core.Games;

/// <summary>
/// Resolves and caches game artwork independently of the game's source store.
/// User art and valid existing cache entries take precedence over network lookups.
/// </summary>
public sealed class GameArtworkService : IDisposable
{
    private static readonly object CacheWriteGate = new();
    private readonly string _cacheDirectory;
    private readonly HttpClient _httpClient;
    private readonly bool _ownsHttpClient;
    private readonly Func<string?>? _customSteamPathProvider;
    private readonly object _steamPathGate = new();
    private string? _cachedSteamPath;
    private bool _steamPathResolved;
    private readonly Func<byte[], bool>? _imageDecodeValidator;

    public static string DefaultCacheDirectory => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "PreySense",
        "ArtworkCache");

    public string CacheDirectory => _cacheDirectory;

    private const string SteamGridDbPortraitFilter =
        "dimensions=600x900,1200x1800&mimes=image/png,image/jpeg&types=static&nsfw=false&humor=false&epilepsy=false";

    private const string SteamGridDbIconFilter = "mimes=image/png,image/vnd.microsoft.icon&types=static&nsfw=false";

    public GameArtworkService(
        string? cacheDirectory = null,
        HttpClient? httpClient = null,
        Func<string?>? steamPathProvider = null,
        Func<byte[], bool>? imageDecodeValidator = null)
    {
        _cacheDirectory = string.IsNullOrWhiteSpace(cacheDirectory)
            ? DefaultCacheDirectory
            : cacheDirectory;
        _ownsHttpClient = httpClient == null;
        if (httpClient != null)
        {
            _httpClient = httpClient;
        }
        else
        {
            // Disable automatic redirects so Authorization headers can never be forwarded to another host.
            var handler = new HttpClientHandler { AllowAutoRedirect = false };
            _httpClient = new HttpClient(handler, disposeHandler: true) { Timeout = TimeSpan.FromSeconds(10) };
            _httpClient.DefaultRequestHeaders.UserAgent.ParseAdd("PreySense/1.0");
        }
        _customSteamPathProvider = steamPathProvider;
        _imageDecodeValidator = imageDecodeValidator;
    }

    /// <summary>
    /// Resolves the best available artwork file path for <paramref name="profile"/>.
    /// Returns null when no artwork can be resolved.
    /// </summary>
    public async Task<string?> ResolveArtworkAsync(
        GameProfile profile,
        GamesConfig? config = null,
        CancellationToken cancellationToken = default,
        bool refresh = false)
    {
        if (profile == null)
            return null;

        bool cacheEnabled = config?.ArtworkCacheEnabled ?? true;

        // Custom covers must meet the same portrait requirement as automatic covers.
        if (IsPortraitImageFile(profile.CustomArtworkPath))
            return Path.GetFullPath(profile.CustomArtworkPath!);

        string? storedCover = cacheEnabled && !IsFallbackIconPath(profile.CachedArtworkPath) &&
            IsPortraitImageFile(profile.CachedArtworkPath) ? profile.CachedArtworkPath : null;
        string stableId = GetStableProfileId(profile);
        string? cachedCover = cacheEnabled ? FindExistingCachedPortrait(stableId) : null;
        string? retainedCover = BetterPortrait(cachedCover, storedCover);
        if (!refresh && (cachedCover is not null || IsHighResolutionCover(storedCover) && IsInCache(storedCover!)))
            return retainedCover;

        int? appId = profile.SteamAppId is > 0 ? profile.SteamAppId : null;
        string? steamPath = ResolveSteamPath(refresh);
        string? steamCover = appId is int localAppId ? FindLocalSteamPortraitArtwork(steamPath, localAppId) : null;
        if (!cacheEnabled)
            return steamCover;

        string? cachedIcon = FindCachedIcon(stableId);
        if (!refresh && retainedCover is null && steamCover is null && cachedIcon is not null)
            return cachedIcon;

        // Keep an established high-resolution cover if the providers only offer smaller replacements.
        TryGetFileDimensions(BetterPortrait(retainedCover, steamCover), out int minimumWidth, out int minimumHeight);

        string? apiKey = config?.SteamGridDbApiKey?.Trim();
        if (!string.IsNullOrWhiteSpace(apiKey))
        {
            string? sgdbPath = await TryDownloadSteamGridDbArtworkAsync(profile, apiKey, stableId, cancellationToken,
                minimumWidth: minimumWidth, minimumHeight: minimumHeight).ConfigureAwait(false);
            if (sgdbPath is not null)
                return sgdbPath;
        }

        if (steamCover is not null && IsHighResolutionCover(steamCover) && !refresh)
            return steamCover;

        if (appId is null)
        {
            foreach (string title in BuildSearchTitleCandidates(profile))
            {
                appId = await TryFindSteamAppIdAsync(title, cancellationToken).ConfigureAwait(false);
                if (appId is not null)
                    break;
            }
        }

        if (appId is int cdnAppId)
        {
            string? downloaded = await TryDownloadSteamCdnArtworkAsync(cdnAppId, stableId, cancellationToken,
                minimumWidth, minimumHeight).ConfigureAwait(false);
            if (downloaded is not null)
                return downloaded;
        }

        if (refresh)
            return null;

        if (BetterPortrait(steamCover, retainedCover) is { } cover)
            return cover;

        if (!string.IsNullOrWhiteSpace(apiKey))
        {
            string? icon = await TryDownloadSteamGridDbArtworkAsync(profile, apiKey, stableId + "_sgdb_icon",
                cancellationToken, icon: true).ConfigureAwait(false);
            if (icon is not null)
                return icon;
        }

        if (appId is int iconAppId && FindLocalSteamIcon(steamPath, iconAppId) is { } steamIcon)
        {
            EnsureCacheDirectory();
            string target = Path.Combine(_cacheDirectory, $"{stableId}_steam_icon.jpg");
            File.Copy(steamIcon, target, overwrite: true);
            return target;
        }

        // 6) Exe icon extraction (used by dark placeholder when portrait cover is unavailable)
        if (!string.IsNullOrWhiteSpace(profile.ExecutablePath) && File.Exists(profile.ExecutablePath))
        {
            EnsureCacheDirectory();
            string icoPath = Path.Combine(_cacheDirectory, $"{stableId}_exe_icon.ico");
            if (IsValidImageFile(icoPath) ||
                (GameMetadataHelper.ExtractIconToFile(profile.ExecutablePath, icoPath) && IsValidImageFile(icoPath)))
            {
                return icoPath;
            }

            TryDeleteFile(icoPath);
        }

        // 7) null / placeholder
        return null;
    }

    /// <summary>
    /// Deletes all cached artwork files in the cache directory.
    /// </summary>
    public void ClearCache()
    {
        lock (_steamPathGate)
        {
            _cachedSteamPath = null;
            _steamPathResolved = false;
        }

        if (!Directory.Exists(_cacheDirectory))
            return;

        try
        {
            foreach (string file in Directory.GetFiles(_cacheDirectory))
            {
                TryDeleteFile(file);
            }
        }
        catch { }
    }

    private async Task<string?> TryDownloadSteamCdnArtworkAsync(
        int steamAppId,
        string stableId,
        CancellationToken cancellationToken,
        int minimumWidth,
        int minimumHeight)
    {
        // Prefer Steam 600×900 library capsule (2x then 1x), then keyless library_capsule fallback.
        string[] portraitUrls =
        [
            $"https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{steamAppId}/library_600x900_2x.jpg",
            $"https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{steamAppId}/library_600x900.jpg",
            $"https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{steamAppId}/library_capsule_2x.jpg",
            $"https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{steamAppId}/library_capsule.jpg"
        ];

        foreach (string url in portraitUrls)
        {
            cancellationToken.ThrowIfCancellationRequested();
            string targetPath = Path.Combine(_cacheDirectory, $"{stableId}.jpg");
            if (await TryDownloadAndValidateImageAsync(url, targetPath, stableId, cancellationToken, minimumWidth: minimumWidth, minimumHeight: minimumHeight).ConfigureAwait(false))
                return targetPath;
        }

        return null;
    }

    private async Task<int?> TryFindSteamAppIdAsync(
        string displayName,
        CancellationToken cancellationToken)
    {
        try
        {
            string searchUrl = $"https://store.steampowered.com/api/storesearch/?term={Uri.EscapeDataString(displayName.Trim())}&cc=us&l=en";
            using var request = new HttpRequestMessage(HttpMethod.Get, searchUrl);
            using var response = await _httpClient.SendAsync(request, cancellationToken).ConfigureAwait(false);
            if (!response.IsSuccessStatusCode)
                return null;

            await using var stream = await response.Content.ReadAsStreamAsync(cancellationToken).ConfigureAwait(false);
            using var doc = await JsonDocument.ParseAsync(stream, cancellationToken: cancellationToken).ConfigureAwait(false);

            if (!doc.RootElement.TryGetProperty("items", out var itemsProp) ||
                itemsProp.ValueKind != JsonValueKind.Array)
            {
                return null;
            }

            var candidates = new List<(int AppId, string Name)>();
            foreach (var item in itemsProp.EnumerateArray())
            {
                cancellationToken.ThrowIfCancellationRequested();

                if (item.TryGetProperty("type", out var typeProp) &&
                    typeProp.ValueKind == JsonValueKind.String &&
                    !string.Equals(typeProp.GetString(), "app", StringComparison.OrdinalIgnoreCase))
                {
                    continue;
                }

                string? itemName = item.TryGetProperty("name", out var nameProp) && nameProp.ValueKind == JsonValueKind.String
                    ? nameProp.GetString()
                    : null;
                if (string.IsNullOrWhiteSpace(itemName))
                    continue;

                if (!item.TryGetProperty("id", out var idProp) || !idProp.TryGetInt32(out int appId) || appId <= 0)
                    continue;

                candidates.Add((appId, itemName));
            }

            int matchedIndex = SelectBestTitleMatchIndex(displayName, candidates.Select(c => c.Name).ToList());
            if (matchedIndex < 0)
                return null;

            return candidates[matchedIndex].AppId;
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            throw;
        }
        catch { }

        return null;
    }

    private static readonly HashSet<string> SequelTokens = new(StringComparer.Ordinal)
    {
        "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii"
    };

    private static readonly HashSet<string> NonGameExtraTokens = new(StringComparer.Ordinal)
    {
        "soundtrack", "ost", "artbook", "demo", "beta", "dlc", "pack", "bundle",
        "bonus", "redmod", "season", "pass", "upgrade", "trial", "server",
        "prologue", "tool", "sdk", "dedicated", "wallpaper", "companion"
    };

    private static readonly HashSet<string> EditionQualifierTokens = new(StringComparer.Ordinal)
    {
        "edition", "definitive", "goty", "deluxe", "complete", "ultimate",
        "enhanced", "remastered", "remake", "standard", "gold", "collectors",
        "anniversary", "special", "hd", "directors", "cut", "game", "of", "the", "year"
    };

    internal static int SelectBestTitleMatchIndex(string? displayName, IReadOnlyList<string> candidateNames)
    {
        string wanted = NormalizeTitleForMatch(displayName);
        if (wanted.Length == 0 || candidateNames.Count == 0)
            return -1;

        // Pass 1: exact normalized match always wins.
        for (int i = 0; i < candidateNames.Count; i++)
        {
            if (string.Equals(wanted, NormalizeTitleForMatch(candidateNames[i]), StringComparison.Ordinal))
                return i;
        }

        // Pass 2: conservative sequel-aware edition/subtitle prefix match.
        for (int i = 0; i < candidateNames.Count; i++)
        {
            if (IsConservativePrefixMatch(wanted, NormalizeTitleForMatch(candidateNames[i])))
                return i;
        }

        return -1;
    }

    internal static bool IsConfidentTitleMatch(string? displayName, string? candidateName)
    {
        string left = NormalizeTitleForMatch(displayName);
        string right = NormalizeTitleForMatch(candidateName);
        if (left.Length == 0 || right.Length == 0)
            return false;
        return string.Equals(left, right, StringComparison.Ordinal) || IsConservativePrefixMatch(left, right);
    }

    private static bool IsConservativePrefixMatch(string wanted, string candidate)
    {
        if (candidate.StartsWith(wanted + " ", StringComparison.Ordinal))
        {
            string suffix = candidate[(wanted.Length + 1)..];
            string[] tokens = suffix.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            if (tokens.Length == 0 || IsSequelToken(tokens[0]))
                return false;
            if (tokens.Any(t => NonGameExtraTokens.Contains(t)))
                return false;
            // Only accept candidate-longer matches when every trailing token is a known edition qualifier
            // (e.g. "Hades" -> "Hades: Deluxe Edition", never "Hades" -> "Hades II" or "Call of Duty" -> "Call of Duty: Modern Warfare 4").
            return tokens.All(t => EditionQualifierTokens.Contains(t));
        }

        if (wanted.StartsWith(candidate + " ", StringComparison.Ordinal))
        {
            string suffix = wanted[(candidate.Length + 1)..];
            string[] tokens = suffix.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            if (tokens.Length == 0 || IsSequelToken(tokens[0]))
                return false;
            if (tokens.Any(t => NonGameExtraTokens.Contains(t)))
                return false;
            // Accept wanted-longer matches when the user's display name adds edition qualifiers
            // (e.g. "The Witcher 3: Wild Hunt GOTY" -> "The Witcher 3: Wild Hunt").
            return tokens.All(t => EditionQualifierTokens.Contains(t));
        }

        return false;
    }

    private static bool IsSequelToken(string token) =>
        SequelTokens.Contains(token) || (token.Length > 0 && token.All(char.IsAsciiDigit));

    internal static string NormalizeTitleForMatch(string? title)
    {
        if (string.IsNullOrWhiteSpace(title))
            return string.Empty;

        var sb = new StringBuilder(title.Length);
        bool lastWasSpace = true;

        foreach (char ch in title.Normalize(NormalizationForm.FormKD))
        {
            var category = char.GetUnicodeCategory(ch);
            if (category == System.Globalization.UnicodeCategory.NonSpacingMark)
                continue;

            if (ch is '™' or '®' or '©' or '\'' or '’' or '`')
                continue;

            if (char.IsLetterOrDigit(ch))
            {
                sb.Append(char.ToLowerInvariant(ch));
                lastWasSpace = false;
            }
            else if (!lastWasSpace)
            {
                sb.Append(' ');
                lastWasSpace = true;
            }
        }

        return sb.ToString().Trim();
    }

    private async Task<string?> TryDownloadSteamGridDbArtworkAsync(
        GameProfile profile,
        string apiKey,
        string stableId,
        CancellationToken cancellationToken,
        bool icon = false,
        int minimumWidth = 0,
        int minimumHeight = 0)
    {
        string filter = icon ? SteamGridDbIconFilter : SteamGridDbPortraitFilter;
        string assetType = icon ? "icons" : "grids";

        async Task<string?> TryCandidatesAsync(string provider, int id)
        {
            string url = $"https://www.steamgriddb.com/api/v2/{assetType}/{provider}/{id}?{filter}";
            var candidates = await QuerySteamGridDbImageUrlsAsync(url, apiKey, icon, cancellationToken).ConfigureAwait(false);
            foreach (string candidate in candidates)
            {
                string extension = Path.GetExtension(new Uri(candidate).AbsolutePath).ToLowerInvariant() switch
                {
                    ".png" => ".png",
                    ".ico" when icon => ".ico",
                    _ => ".jpg"
                };
                string target = Path.Combine(_cacheDirectory, $"{stableId}{extension}");
                if (await TryDownloadAndValidateImageAsync(candidate, target, stableId, cancellationToken,
                        requirePortrait: !icon, minimumWidth: minimumWidth, minimumHeight: minimumHeight).ConfigureAwait(false))
                    return target;
            }
            return null;
        }

        try
        {
            if (profile.SteamAppId is int steamAppId && steamAppId > 0
                && await TryCandidatesAsync("steam", steamAppId).ConfigureAwait(false) is { } direct)
                return direct;

            if (!string.IsNullOrWhiteSpace(profile.DisplayName))
            {
                string title = profile.DisplayName.Trim();
                int? gameId = await QuerySteamGridDbGameIdByTitleAsync(
                    $"https://www.steamgriddb.com/api/v2/search/autocomplete/{Uri.EscapeDataString(title)}",
                    title, apiKey, cancellationToken).ConfigureAwait(false);
                if (gameId is int verifiedId)
                    return await TryCandidatesAsync("game", verifiedId).ConfigureAwait(false);
            }
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested) { throw; }
        catch (OperationCanceledException) { }
        catch (HttpRequestException) { }
        catch (JsonException) { }

        return null;
    }

    private async Task<int?> QuerySteamGridDbGameIdByTitleAsync(
        string url,
        string displayName,
        string apiKey,
        CancellationToken cancellationToken)
    {
        if (!IsSteamGridDbApiUrl(url))
            return null;

        using var request = new HttpRequestMessage(HttpMethod.Get, url);
        request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", apiKey);

        using var response = await _httpClient.SendAsync(request, cancellationToken).ConfigureAwait(false);
        if (!response.IsSuccessStatusCode)
            return null;

        await using var stream = await response.Content.ReadAsStreamAsync(cancellationToken).ConfigureAwait(false);
        using var doc = await JsonDocument.ParseAsync(stream, cancellationToken: cancellationToken).ConfigureAwait(false);

        if (!doc.RootElement.TryGetProperty("success", out var successProp) || !successProp.GetBoolean())
            return null;

        if (!doc.RootElement.TryGetProperty("data", out var dataProp) ||
            dataProp.ValueKind != JsonValueKind.Array ||
            dataProp.GetArrayLength() == 0)
        {
            return null;
        }

        var candidates = new List<(int Id, string Name)>();
        foreach (var candidate in dataProp.EnumerateArray())
        {
            string? candidateName = candidate.TryGetProperty("name", out var nameProp) && nameProp.ValueKind == JsonValueKind.String
                ? nameProp.GetString()
                : null;
            if (!string.IsNullOrWhiteSpace(candidateName) &&
                candidate.TryGetProperty("id", out var idProp) &&
                idProp.TryGetInt32(out int id) &&
                id > 0)
            {
                candidates.Add((id, candidateName));
            }
        }

        int matchedIndex = SelectBestTitleMatchIndex(displayName, candidates.Select(c => c.Name).ToList());
        return matchedIndex >= 0 ? candidates[matchedIndex].Id : null;
    }

    private async Task<string[]> QuerySteamGridDbImageUrlsAsync(
        string url,
        string apiKey,
        bool icon,
        CancellationToken cancellationToken)
    {
        if (!IsSteamGridDbApiUrl(url))
            return [];

        using var request = new HttpRequestMessage(HttpMethod.Get, url);
        request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", apiKey);

        using var response = await _httpClient.SendAsync(request, cancellationToken).ConfigureAwait(false);
        if (!response.IsSuccessStatusCode)
            return [];

        await using var stream = await response.Content.ReadAsStreamAsync(cancellationToken).ConfigureAwait(false);
        using var doc = await JsonDocument.ParseAsync(stream, cancellationToken: cancellationToken).ConfigureAwait(false);

        if (!doc.RootElement.TryGetProperty("success", out var successProp) || !successProp.GetBoolean())
            return [];

        if (!doc.RootElement.TryGetProperty("data", out var dataProp) ||
            dataProp.ValueKind != JsonValueKind.Array ||
            dataProp.GetArrayLength() == 0)
        {
            return [];
        }

        var candidates = new List<(string Url, long Score)>();
        foreach (var item in dataProp.EnumerateArray())
        {
            string? candidateUrl = item.TryGetProperty("url", out var urlProp) && urlProp.ValueKind == JsonValueKind.String
                ? urlProp.GetString()
                : null;
            if (!IsTrustedSteamGridDbImageUrl(candidateUrl))
                continue;

            long community = item.TryGetProperty("score", out var scoreProp) && scoreProp.TryGetInt64(out long s) ? s : 0;
            int width = item.TryGetProperty("width", out var widthProp) && widthProp.TryGetInt32(out int w) ? w : 0;
            int height = item.TryGetProperty("height", out var heightProp) && heightProp.TryGetInt32(out int h) ? h : 0;
            if (!icon && width > 0 && height > 0 && height <= width)
                continue;
            long score = icon ? Math.Min(Math.Min(width, height), 512) * 1000L + community
                : ScoreSteamGridDbCandidate(community, width, height);
            candidates.Add((candidateUrl!, score));
        }

        return candidates.OrderByDescending(candidate => candidate.Score)
            .Select(candidate => candidate.Url)
            .Distinct(StringComparer.Ordinal)
            .Take(3)
            .ToArray();
    }

    /// <summary>Prioritizes 2:3 covers at 600×900 or higher, then resolution and community votes.</summary>
    internal static long ScoreSteamGridDbCandidate(long communityScore, int width, int height)
    {
        if (width <= 0 || height <= width)
            return communityScore;

        double aspectError = Math.Abs((double)width / height - 2d / 3d);
        long aspectBonus = (long)(300_000 * (1.0 - aspectError));
        long resolutionBonus = Math.Min(width, 2400) * 50L;
        long highQualityBonus = width >= 600 && height >= 900 && aspectError <= 0.025 ? 500_000 : 0;
        return highQualityBonus + aspectBonus + resolutionBonus + Math.Clamp(communityScore, -1000, 1000);
    }

    internal static bool IsSteamGridDbApiUrl(string? url)
    {
        if (string.IsNullOrWhiteSpace(url) || !Uri.TryCreate(url, UriKind.Absolute, out var uri))
            return false;
        return string.Equals(uri.Scheme, Uri.UriSchemeHttps, StringComparison.OrdinalIgnoreCase) &&
               string.Equals(uri.Host, "www.steamgriddb.com", StringComparison.OrdinalIgnoreCase) &&
               uri.AbsolutePath.StartsWith("/api/v2/", StringComparison.OrdinalIgnoreCase);
    }

    internal static bool IsTrustedSteamGridDbImageUrl(string? url)
    {
        if (string.IsNullOrWhiteSpace(url) || !Uri.TryCreate(url, UriKind.Absolute, out var uri))
            return false;
        if (!string.Equals(uri.Scheme, Uri.UriSchemeHttps, StringComparison.OrdinalIgnoreCase))
            return false;
        string host = uri.Host;
        return string.Equals(host, "steamgriddb.com", StringComparison.OrdinalIgnoreCase) ||
               host.EndsWith(".steamgriddb.com", StringComparison.OrdinalIgnoreCase);
    }

    private async Task<bool> TryDownloadAndValidateImageAsync(
        string url,
        string targetPath,
        string stableId,
        CancellationToken cancellationToken,
        bool requirePortrait = true,
        int minimumWidth = 0,
        int minimumHeight = 0)
    {
        string temporaryPath = targetPath + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            string currentUrl = url;
            HttpResponseMessage? response = null;
            try
            {
                // Follow at most 2 HTTPS redirects on image CDNs, never attaching Authorization headers.
                for (int hop = 0; hop <= 2; hop++)
                {
                    using var request = new HttpRequestMessage(HttpMethod.Get, currentUrl);
                    response?.Dispose();
                    response = await _httpClient.SendAsync(request, cancellationToken).ConfigureAwait(false);

                    int code = (int)response.StatusCode;
                    if (code is 301 or 302 or 303 or 307 or 308 &&
                        response.Headers.Location is { } location &&
                        hop < 2)
                    {
                        var nextUri = location.IsAbsoluteUri ? location : new Uri(new Uri(currentUrl), location);
                        if (!string.Equals(nextUri.Scheme, Uri.UriSchemeHttps, StringComparison.OrdinalIgnoreCase))
                            return false;
                        currentUrl = nextUri.ToString();
                        continue;
                    }

                    break;
                }

                if (response is null || !response.IsSuccessStatusCode)
                    return false;

                string? mediaType = response.Content.Headers.ContentType?.MediaType;
                if (!string.IsNullOrWhiteSpace(mediaType) &&
                    !mediaType.StartsWith("image/", StringComparison.OrdinalIgnoreCase) &&
                    !string.Equals(mediaType, "application/octet-stream", StringComparison.OrdinalIgnoreCase))
                {
                    return false;
                }

                byte[] bytes = await response.Content.ReadAsByteArrayAsync(cancellationToken).ConfigureAwait(false);
                if (!IsValidImageBytes(bytes))
                    return false;

                if (_imageDecodeValidator is not null && !_imageDecodeValidator(bytes))
                    return false;

                int width = 0;
                int height = 0;
                if (requirePortrait)
                {
                    using var ms = new MemoryStream(bytes, writable: false);
                    if (!TryGetImageDimensions(ms, out width, out height) || height <= width ||
                        width < minimumWidth || height < minimumHeight)
                        return false;
                }

                EnsureCacheDirectory();
                await File.WriteAllBytesAsync(temporaryPath, bytes, cancellationToken).ConfigureAwait(false);
                lock (CacheWriteGate)
                {
                    cancellationToken.ThrowIfCancellationRequested();
                    if (requirePortrait && TryGetFileDimensions(FindExistingCachedPortrait(stableId), out int currentWidth, out int currentHeight)
                        && (width < currentWidth || height < currentHeight))
                        return false;

                    File.Move(temporaryPath, targetPath, overwrite: true);
                    CleanupSiblingCacheFiles(stableId, targetPath);
                }
                return true;
            }
            finally
            {
                response?.Dispose();
            }
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            throw;
        }
        catch
        {
            return false;
        }
        finally { TryDeleteFile(temporaryPath); }
    }

    private void CleanupSiblingCacheFiles(string stableId, string keepPath)
    {
        string[] extensions = [".jpg", ".png", ".ico", ".bmp", ".webp"];
        string fullKeep = Path.GetFullPath(keepPath);
        foreach (string ext in extensions)
        {
            string candidate = Path.GetFullPath(Path.Combine(_cacheDirectory, $"{stableId}{ext}"));
            if (!string.Equals(candidate, fullKeep, StringComparison.OrdinalIgnoreCase))
                TryDeleteFile(candidate);
        }
    }

    private string? FindExistingCachedPortrait(string stableId)
    {
        lock (CacheWriteGate)
        {
            string? best = null;
            foreach (string extension in new[] { ".jpg", ".png", ".bmp", ".webp" })
            {
                string candidate = Path.Combine(_cacheDirectory, $"{stableId}{extension}");
                if (!File.Exists(candidate))
                    continue;

                if (IsPortraitImageFile(candidate))
                    best = BetterPortrait(best, candidate);
                else
                    TryDeleteFile(candidate);
            }
            return best;
        }
    }

    internal static string GetStableProfileId(GameProfile profile)
    {
        if (profile.EffectiveStore == GameStorePlatform.Steam && profile.SteamAppId is int appId && appId > 0)
            return $"steam_{appId}";

        string key = !string.IsNullOrWhiteSpace(profile.ExecutablePath)
            ? GameProfileStore.NormalizeExecutablePath(profile.ExecutablePath)
            : (!string.IsNullOrWhiteSpace(profile.Id) ? profile.Id : profile.DisplayName ?? "game");

        byte[] hash = SHA256.HashData(Encoding.UTF8.GetBytes(key.ToLowerInvariant()));
        return $"game_{Convert.ToHexString(hash)[..16].ToLowerInvariant()}";
    }

    internal static string? FindLocalSteamPortraitArtwork(string? steamPath, int steamAppId)
    {
        if (string.IsNullOrWhiteSpace(steamPath) || steamAppId <= 0)
            return null;

        string cacheDir = Path.Combine(steamPath, "appcache", "librarycache");
        if (!Directory.Exists(cacheDir))
            return null;

        string appSubDir = Path.Combine(cacheDir, steamAppId.ToString());
        var candidates = new List<string>
        {
            Path.Combine(appSubDir, "library_600x900_2x.jpg"),
            Path.Combine(appSubDir, "library_600x900.jpg"),
            Path.Combine(appSubDir, "library_capsule_2x.jpg"),
            Path.Combine(appSubDir, "library_capsule.jpg"),
            Path.Combine(cacheDir, $"{steamAppId}_library_600x900.jpg")
        };

        if (Directory.Exists(appSubDir))
        {
            try
            {
                foreach (string hashDir in Directory.GetDirectories(appSubDir).OrderBy(d => d, StringComparer.OrdinalIgnoreCase))
                {
                    candidates.Add(Path.Combine(hashDir, "library_600x900_2x.jpg"));
                    candidates.Add(Path.Combine(hashDir, "library_600x900.jpg"));
                    candidates.Add(Path.Combine(hashDir, "library_capsule_2x.jpg"));
                    candidates.Add(Path.Combine(hashDir, "library_capsule.jpg"));
                }
            }
            catch { }
        }

        string? cover = null;
        foreach (string candidate in candidates)
        {
            if (IsPortraitImageFile(candidate))
                cover = BetterPortrait(cover, candidate);
        }
        return cover;
    }

    private static readonly string[] IgnorableSearchSuffixes =
    [
        "Single Player", "Singleplayer", "Single-Player",
        "Multiplayer", "Multi-Player", "Co-op",
        "Launcher", "Win64-Shipping", "Win64", "x64", "Game"
    ];

    internal static IReadOnlyList<string> BuildSearchTitleCandidates(GameProfile profile)
    {
        var results = new List<string>(3);
        void AddCandidate(string? raw)
        {
            if (string.IsNullOrWhiteSpace(raw)) return;
            string cleaned = raw.Trim();
            foreach (string suffix in IgnorableSearchSuffixes)
            {
                if (cleaned.EndsWith(suffix, StringComparison.OrdinalIgnoreCase) && cleaned.Length > suffix.Length + 2)
                {
                    cleaned = cleaned[..^suffix.Length].TrimEnd(' ', '-', '_', ':');
                }
            }
            if (cleaned.Length >= 2 && !results.Contains(cleaned, StringComparer.OrdinalIgnoreCase))
                results.Add(cleaned);
        }

        // Prefer InstallDirectory folder name or executable name when DisplayName is generic/modified,
        // while keeping DisplayName first when present.
        AddCandidate(profile.DisplayName);
        if (!string.IsNullOrWhiteSpace(profile.InstallDirectory))
            AddCandidate(Path.GetFileName(profile.InstallDirectory.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar)));
        if (!string.IsNullOrWhiteSpace(profile.ExecutablePath))
            AddCandidate(Path.GetFileNameWithoutExtension(profile.ExecutablePath));

        return results;
    }

    /// <summary>Finds on-disk artwork without contacting a provider.</summary>
    public string? FindLocalArtwork(GameProfile profile, GamesConfig? config)
    {
        if (IsPortraitImageFile(profile.CustomArtworkPath))
            return profile.CustomArtworkPath;

        string? steamCover = profile.SteamAppId is > 0
            ? FindLocalSteamPortraitArtwork(ResolveSteamPath(), profile.SteamAppId.Value) : null;
        if (config?.ArtworkCacheEnabled == false)
            return steamCover;

        string? stored = profile.CachedArtworkPath;
        string stableId = GetStableProfileId(profile);
        string? savedCover = !IsFallbackIconPath(stored) && IsPortraitImageFile(stored) ? stored : null;
        return BetterPortrait(BetterPortrait(savedCover, FindExistingCachedPortrait(stableId)), steamCover)
            ?? FindCachedIcon(stableId);
    }

    public static bool IsPortraitImageFile(string? path) =>
        TryGetFileDimensions(path, out int width, out int height) && height > width;

    private static bool IsHighResolutionCover(string? path) =>
        TryGetFileDimensions(path, out int width, out int height) && width >= 600 && height >= 900;

    private static string? BetterPortrait(string? first, string? second)
    {
        TryGetFileDimensions(first, out int firstWidth, out int firstHeight);
        TryGetFileDimensions(second, out int secondWidth, out int secondHeight);
        return (long)firstWidth * firstHeight >= (long)secondWidth * secondHeight ? first : second;
    }

    private bool IsInCache(string path) =>
        string.Equals(Path.GetDirectoryName(Path.GetFullPath(path)), Path.GetFullPath(_cacheDirectory),
            StringComparison.OrdinalIgnoreCase);

    public static bool IsFallbackIconPath(string? path)
    {
        string? stem = Path.GetFileNameWithoutExtension(path);
        return string.Equals(Path.GetExtension(path), ".ico", StringComparison.OrdinalIgnoreCase)
            || (stem?.StartsWith("steam_", StringComparison.OrdinalIgnoreCase) == true ||
                stem?.StartsWith("game_", StringComparison.OrdinalIgnoreCase) == true) &&
                stem.EndsWith("_icon", StringComparison.OrdinalIgnoreCase)
            || IsSteamIconPath(path);
    }

    private static bool IsSteamIconPath(string? path)
    {
        string? stem = Path.GetFileNameWithoutExtension(path);
        return stem?.Length == 40 && stem.All(char.IsAsciiHexDigit)
            && string.Equals(Path.GetExtension(path), ".jpg", StringComparison.OrdinalIgnoreCase)
            && int.TryParse(Path.GetFileName(Path.GetDirectoryName(path)), out _)
            && string.Equals(Path.GetFileName(Path.GetDirectoryName(Path.GetDirectoryName(path))), "librarycache",
                StringComparison.OrdinalIgnoreCase);
    }

    private static string? FindLocalSteamIcon(string? steamPath, int appId)
    {
        if (string.IsNullOrWhiteSpace(steamPath))
            return null;

        string directory = Path.Combine(steamPath, "appcache", "librarycache", appId.ToString());
        try
        {
            return Directory.EnumerateFiles(directory, "*.jpg")
                .FirstOrDefault(path => IsSteamIconPath(path) &&
                    TryGetFileDimensions(path, out int width, out int height) && width == height);
        }
        catch (IOException) { return null; }
        catch (UnauthorizedAccessException) { return null; }
    }

    private string? FindCachedIcon(string stableId)
    {
        foreach (var (suffix, extension) in new[] { ("sgdb", ".png"), ("sgdb", ".ico"), ("sgdb", ".jpg"), ("steam", ".jpg"), ("exe", ".ico") })
        {
            string path = Path.Combine(_cacheDirectory, $"{stableId}_{suffix}_icon{extension}");
            if (IsValidImageFile(path) && DateTime.UtcNow - File.GetLastWriteTimeUtc(path) < TimeSpan.FromDays(1))
                return path;
        }
        return null;
    }

    private static bool TryGetFileDimensions(string? path, out int width, out int height)
    {
        width = height = 0;
        if (string.IsNullOrWhiteSpace(path))
            return false;

        try
        {
            using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite, bufferSize: 64);
            return TryGetImageDimensions(fs, out width, out height);
        }
        catch
        {
            return false;
        }
    }

    public static bool IsLandscapeImageFile(string? path)
    {
        if (string.IsNullOrWhiteSpace(path))
            return false;

        try
        {
            using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite, bufferSize: 64);
            return TryGetImageDimensions(fs, out int width, out int height) && width > height;
        }
        catch
        {
            return false;
        }
    }

    internal static bool TryGetImageDimensions(Stream stream, out int width, out int height)
    {
        width = 0;
        height = 0;
        if (!stream.CanRead || !stream.CanSeek)
            return false;

        stream.Position = 0;
        Span<byte> header = stackalloc byte[26];
        int read = stream.Read(header);
        if (read < 8)
            return false;

        // PNG: 89 50 4E 47 0D 0A 1A 0A, IHDR width/height at offsets 16 and 20.
        if (header[0] == 0x89 && header[1] == 0x50 && header[2] == 0x4E && header[3] == 0x47 &&
            header[4] == 0x0D && header[5] == 0x0A && header[6] == 0x1A && header[7] == 0x0A)
        {
            if (read < 24)
                return false;
            width = BinaryPrimitives.ReadInt32BigEndian(header[16..20]);
            height = BinaryPrimitives.ReadInt32BigEndian(header[20..24]);
            return width > 0 && height > 0;
        }

        // BMP: 42 4D, width/height at offsets 18 and 22.
        if (header[0] == 0x42 && header[1] == 0x4D)
        {
            if (read < 26)
                return false;
            width = BinaryPrimitives.ReadInt32LittleEndian(header[18..22]);
            height = Math.Abs(BinaryPrimitives.ReadInt32LittleEndian(header[22..26]));
            return width > 0 && height > 0;
        }

        // JPEG: FF D8, scan SOF0..SOF15 markers.
        if (header[0] == 0xFF && header[1] == 0xD8)
        {
            stream.Position = 2;
            Span<byte> buf = stackalloc byte[5];
            while (true)
            {
                int b = stream.ReadByte();
                if (b < 0) return false;
                if (b != 0xFF) continue;

                int marker;
                do { marker = stream.ReadByte(); } while (marker == 0xFF);
                if (marker < 0 || marker == 0xD9 || marker == 0xDA) return false;
                if (marker == 0x01 || (marker >= 0xD0 && marker <= 0xD7)) continue;

                if (stream.Read(buf[..2]) != 2) return false;
                int segLen = (buf[0] << 8) | buf[1];
                if (segLen < 2) return false;

                if (marker is 0xC0 or 0xC1 or 0xC2 or 0xC3 or 0xC5 or 0xC6 or 0xC7
                    or 0xC9 or 0xCA or 0xCB or 0xCD or 0xCE or 0xCF)
                {
                    if (segLen < 7 || stream.Read(buf[..5]) != 5) return false;
                    height = (buf[1] << 8) | buf[2];
                    width = (buf[3] << 8) | buf[4];
                    return width > 0 && height > 0;
                }

                stream.Position += segLen - 2;
            }
        }

        return false;
    }

    internal static bool IsValidImageFile(string? path)
    {
        if (string.IsNullOrWhiteSpace(path))
            return false;

        try
        {
            using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite, bufferSize: 64);
            Span<byte> header = stackalloc byte[16];
            int totalRead = 0;
            while (totalRead < header.Length)
            {
                int read = fs.Read(header[totalRead..]);
                if (read == 0)
                    break;
                totalRead += read;
            }
            return IsValidImageBytes(header[..totalRead]);
        }
        catch
        {
            return false;
        }
    }

    internal static bool IsValidImageBytes(ReadOnlySpan<byte> bytes)
    {
        if (bytes.Length < 8)
            return false;

        // JPEG: FF D8 FF
        if (bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF)
            return true;

        // PNG: 89 50 4E 47 0D 0A 1A 0A
        if (bytes[0] == 0x89 && bytes[1] == 0x50 && bytes[2] == 0x4E && bytes[3] == 0x47 &&
            bytes[4] == 0x0D && bytes[5] == 0x0A && bytes[6] == 0x1A && bytes[7] == 0x0A)
            return true;

        // ICO: 00 00 01 00
        if (bytes[0] == 0x00 && bytes[1] == 0x00 && bytes[2] == 0x01 && bytes[3] == 0x00)
            return true;

        // BMP: 42 4D ("BM")
        if (bytes[0] == 0x42 && bytes[1] == 0x4D)
            return true;

        return false;
    }

    private void EnsureCacheDirectory()
    {
        if (!Directory.Exists(_cacheDirectory))
            Directory.CreateDirectory(_cacheDirectory);
    }

    private static void TryDeleteFile(string path)
    {
        try
        {
            if (File.Exists(path))
                File.Delete(path);
        }
        catch { }
    }

    internal string? ResolveSteamPath(bool forceRefresh = false)
    {
        if (_customSteamPathProvider != null)
            return _customSteamPathProvider();

        lock (_steamPathGate)
        {
            if (!forceRefresh && _steamPathResolved &&
                (_cachedSteamPath == null || Directory.Exists(_cachedSteamPath)))
            {
                return _cachedSteamPath;
            }

            _cachedSteamPath = SteamLibraryImporter.DiscoverSteamPath();
            _steamPathResolved = true;
            return _cachedSteamPath;
        }
    }

    public void Dispose()
    {
        if (_ownsHttpClient)
            _httpClient.Dispose();
    }
}
