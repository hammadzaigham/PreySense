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
        "dimensions=600x900&mimes=image/png,image/jpeg&types=static&nsfw=false&humor=false&epilepsy=false";

    private const string SteamGridDbLandscapeFilter =
        "dimensions=460x215,920x430&mimes=image/png,image/jpeg&types=static&nsfw=false&humor=false&epilepsy=false";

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

        // 1) CustomArtworkPath (always preserved regardless of aspect ratio)
        if (IsValidImageFile(profile.CustomArtworkPath))
            return Path.GetFullPath(profile.CustomArtworkPath!);

        // Existing valid portrait CachedArtworkPath
        string? existingValidPortrait = null;
        if (cacheEnabled && IsValidImageFile(profile.CachedArtworkPath))
        {
            string fullCached = Path.GetFullPath(profile.CachedArtworkPath!);
            if (IsPortraitImageFile(fullCached))
            {
                if (!refresh)
                    return fullCached;
                existingValidPortrait = fullCached;
            }
        }

        // 2) Local Steam librarycache (2:3 portrait exclusively)
        if (profile.SteamAppId is int steamAppId && steamAppId > 0)
        {
            string? steamPath = ResolveSteamPath(refresh);
            string? localPortrait = FindLocalSteamPortraitArtwork(steamPath, steamAppId);
            if (IsValidImageFile(localPortrait) && IsPortraitImageFile(localPortrait))
                return localPortrait;
        }

        if (!cacheEnabled)
            return existingValidPortrait;

        EnsureCacheDirectory();
        string stableId = GetStableProfileId(profile);

        // Check if we already have a cached portrait/icon file for this stableId
        string? existingCached = FindExistingCachedFile(stableId);
        if (existingCached != null)
        {
            bool isIco = existingCached.EndsWith(".ico", StringComparison.OrdinalIgnoreCase);
            if (!isIco && IsPortraitImageFile(existingCached))
            {
                if (!refresh)
                    return existingCached;
                existingValidPortrait ??= existingCached;
            }
            else if (!isIco && IsLandscapeImageFile(existingCached))
            {
                // Stale landscape cache in portrait slot: remove it so portrait or icon can replace it.
                TryDeleteFile(existingCached);
            }
        }

        // 3) SteamGridDB portrait pool (600x900)
        string? apiKey = config?.SteamGridDbApiKey?.Trim();
        if (!string.IsNullOrWhiteSpace(apiKey))
        {
            string? sgdbPath = await TryDownloadSteamGridDbArtworkAsync(profile, apiKey, stableId, cancellationToken)
                .ConfigureAwait(false);
            if (sgdbPath != null)
                return sgdbPath;
        }

        // 4) Steam CDN (2:3 portrait exclusively)
        if (profile.SteamAppId is int cdnAppId && cdnAppId > 0)
        {
            string? downloaded = await TryDownloadSteamCdnArtworkAsync(cdnAppId, stableId, cancellationToken)
                .ConfigureAwait(false);
            if (downloaded != null)
                return downloaded;
        }

        // 5) Steam Store Search fallback (2:3 portrait exclusively when no SteamAppId)
        if (profile.SteamAppId is not int existingAppId || existingAppId <= 0)
        {
            foreach (string candidateTitle in BuildSearchTitleCandidates(profile))
            {
                string? storeSearchPath = await TryDownloadSteamStoreSearchArtworkAsync(candidateTitle, stableId, cancellationToken)
                    .ConfigureAwait(false);
                if (storeSearchPath != null)
                    return storeSearchPath;
            }
        }

        // Failed refresh returns null so callers retain existing valid CachedArtworkPath on disk.
        if (refresh)
            return null;

        // 6) Exe icon extraction (used by dark placeholder when portrait cover is unavailable)
        if (!string.IsNullOrWhiteSpace(profile.ExecutablePath) && File.Exists(profile.ExecutablePath))
        {
            string icoPath = Path.Combine(_cacheDirectory, $"{stableId}.ico");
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
        CancellationToken cancellationToken)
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
            if (await TryDownloadAndValidateImageAsync(url, targetPath, stableId, cancellationToken, requirePortrait: true).ConfigureAwait(false))
                return targetPath;
        }

        return null;
    }

    private async Task<string?> TryDownloadSteamStoreSearchArtworkAsync(
        string displayName,
        string stableId,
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

            var matched = candidates[matchedIndex];
            string[] portraitUrls =
            [
                $"https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{matched.AppId}/library_600x900_2x.jpg",
                $"https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{matched.AppId}/library_600x900.jpg",
                $"https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{matched.AppId}/library_capsule_2x.jpg",
                $"https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{matched.AppId}/library_capsule.jpg"
            ];

            foreach (string url in portraitUrls)
            {
                cancellationToken.ThrowIfCancellationRequested();
                string targetPath = Path.Combine(_cacheDirectory, $"{stableId}.jpg");
                if (await TryDownloadAndValidateImageAsync(url, targetPath, stableId, cancellationToken, requirePortrait: true).ConfigureAwait(false))
                    return targetPath;
            }
        }
        catch (OperationCanceledException)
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
        CancellationToken cancellationToken)
    {
        string filter = SteamGridDbPortraitFilter;
        try
        {
            string? imageUrl = null;

            // Direct Steam AppId grid lookup.
            if (profile.SteamAppId is int steamAppId && steamAppId > 0)
            {
                string directGridsUrl = $"https://www.steamgriddb.com/api/v2/grids/steam/{steamAppId}?{filter}";
                imageUrl = await QueryBestGridImageUrlAsync(directGridsUrl, apiKey, cancellationToken).ConfigureAwait(false);
            }

            if (string.IsNullOrWhiteSpace(imageUrl) && !string.IsNullOrWhiteSpace(profile.DisplayName))
            {
                string encoded = Uri.EscapeDataString(profile.DisplayName.Trim());
                int? sgdbGameId = await QuerySteamGridDbGameIdByTitleAsync(
                    $"https://www.steamgriddb.com/api/v2/search/autocomplete/{encoded}",
                    profile.DisplayName,
                    apiKey,
                    cancellationToken).ConfigureAwait(false);

                if (sgdbGameId != null)
                {
                    string gridsUrl = $"https://www.steamgriddb.com/api/v2/grids/game/{sgdbGameId.Value}?{filter}";
                    imageUrl = await QueryBestGridImageUrlAsync(gridsUrl, apiKey, cancellationToken).ConfigureAwait(false);
                }
            }

            if (string.IsNullOrWhiteSpace(imageUrl))
                return null;

            string pathNoQuery = imageUrl.Split('?', 2)[0];
            string ext = pathNoQuery.EndsWith(".png", StringComparison.OrdinalIgnoreCase) ? ".png" : ".jpg";
            string targetPath = Path.Combine(_cacheDirectory, $"{stableId}{ext}");
            if (await TryDownloadAndValidateImageAsync(imageUrl, targetPath, stableId, cancellationToken, requirePortrait: true).ConfigureAwait(false))
                return targetPath;
        }
        catch (OperationCanceledException)
        {
            throw;
        }
        catch { }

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

    private async Task<string?> QueryBestGridImageUrlAsync(
        string url,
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

        string? bestUrl = null;
        long bestScore = long.MinValue;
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
            long score = ScoreSteamGridDbCandidate(community, width, height);
            if (bestUrl is null || score > bestScore)
            {
                bestScore = score;
                bestUrl = candidateUrl;
            }
        }

        return bestUrl;
    }

    /// <summary>Ranks SGDB grids for the 2:3 portrait frame: exact 600×900, then 2× portrait, then aspect proximity, then votes.</summary>
    internal static long ScoreSteamGridDbCandidate(long communityScore, int width, int height)
    {
        const double targetAspect = 2d / 3d;
        long dimensionBonus = 0;
        if (width == 600 && height == 900)
            dimensionBonus = 1_000_000;
        else if (width == 1200 && height == 1800)
            dimensionBonus = 750_000;
        else if (width > 0 && height > 0)
        {
            double delta = Math.Abs((double)width / height - targetAspect);
            dimensionBonus = (long)(500_000 * Math.Max(0, 1.0 - Math.Min(1.0, delta)));
        }

        return dimensionBonus + communityScore;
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
        bool requirePortrait = true)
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

                if (requirePortrait)
                {
                    using var ms = new MemoryStream(bytes, writable: false);
                    if (TryGetImageDimensions(ms, out int width, out int height) && (width <= 0 || height <= width))
                        return false;
                }

                EnsureCacheDirectory();
                await File.WriteAllBytesAsync(temporaryPath, bytes, cancellationToken).ConfigureAwait(false);
                cancellationToken.ThrowIfCancellationRequested();
                File.Move(temporaryPath, targetPath, overwrite: true);
                CleanupSiblingCacheFiles(stableId, targetPath);
                return true;
            }
            finally
            {
                response?.Dispose();
            }
        }
        catch (OperationCanceledException)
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

    private string? FindExistingCachedFile(string stableId)
    {
        string[] extensions = [".jpg", ".png", ".ico", ".bmp"];
        foreach (string ext in extensions)
        {
            string candidate = Path.Combine(_cacheDirectory, $"{stableId}{ext}");
            if (!File.Exists(candidate))
                continue;

            if (IsValidImageFile(candidate))
                return candidate;

            // Remove corrupt cache entry so it can be re-fetched.
            TryDeleteFile(candidate);
        }

        return null;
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

        foreach (string candidate in candidates)
        {
            if (IsValidImageFile(candidate))
                return candidate;
        }

        return null;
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

    public static bool IsPortraitImageFile(string? path)
    {
        if (string.IsNullOrWhiteSpace(path) || !File.Exists(path))
            return false;

        try
        {
            using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite, bufferSize: 64);
            if (TryGetImageDimensions(fs, out int width, out int height))
                return width > 0 && height > width;
            return IsValidImageFile(path);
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
