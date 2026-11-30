using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using PreySense.Core.Configuration;
using PreySense.Mode;

namespace PreySense.Core.Games;

/// <summary>
/// Resolves and caches game cover/icon artwork on demand according to priority:
/// 1) CustomArtworkPath, 2) Local Steam librarycache, 3) Steam CDN,
/// 4) Optional SteamGridDB (if API key configured), 5) Exe icon extraction, 6) null.
/// </summary>
public sealed class GameArtworkService : IDisposable
{
    private readonly string _cacheDirectory;
    private readonly HttpClient _httpClient;
    private readonly bool _ownsHttpClient;
    private readonly Func<string?> _steamPathProvider;

    public static string DefaultCacheDirectory => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "PreySense",
        "ArtworkCache");

    public string CacheDirectory => _cacheDirectory;

    public GameArtworkService(
        string? cacheDirectory = null,
        HttpClient? httpClient = null,
        Func<string?>? steamPathProvider = null)
    {
        _cacheDirectory = string.IsNullOrWhiteSpace(cacheDirectory)
            ? DefaultCacheDirectory
            : cacheDirectory;
        _ownsHttpClient = httpClient == null;
        _httpClient = httpClient ?? new HttpClient { Timeout = TimeSpan.FromSeconds(10) };
        _steamPathProvider = steamPathProvider ?? SteamLibraryImporter.DiscoverSteamPath;
    }

    /// <summary>
    /// Resolves the best available artwork file path for <paramref name="profile"/>.
    /// Returns null when no artwork can be resolved.
    /// </summary>
    public async Task<string?> ResolveArtworkAsync(
        GameProfile profile,
        GamesConfig? config = null,
        CancellationToken cancellationToken = default)
    {
        if (profile == null)
            return null;

        bool cacheEnabled = config?.ArtworkCacheEnabled ?? true;

        // 1) CustomArtworkPath
        if (IsValidImageFile(profile.CustomArtworkPath))
            return Path.GetFullPath(profile.CustomArtworkPath!);

        // Existing valid CachedArtworkPath (if still on disk and not corrupt)
        if (cacheEnabled && IsValidImageFile(profile.CachedArtworkPath))
            return Path.GetFullPath(profile.CachedArtworkPath!);

        // 2) Local Steam librarycache
        if (profile.SteamAppId is int steamAppId && steamAppId > 0)
        {
            string? steamPath = _steamPathProvider();
            string? localSteamArt = SteamLibraryImporter.FindLocalLibraryCacheArtwork(steamPath, steamAppId);
            if (IsValidImageFile(localSteamArt))
                return localSteamArt;
        }

        if (!cacheEnabled)
            return null;

        EnsureCacheDirectory();
        string stableId = GetStableProfileId(profile);

        // Check if we already have a cached image for this stableId
        string? existingCached = FindExistingCachedFile(stableId);
        if (existingCached != null)
            return existingCached;

        // 3) Steam CDN (when SteamAppId is present and cache is enabled)
        if (profile.SteamAppId is int cdnAppId && cdnAppId > 0)
        {
            string? downloaded = await TryDownloadSteamCdnArtworkAsync(cdnAppId, stableId, cancellationToken)
                .ConfigureAwait(false);
            if (downloaded != null)
                return downloaded;
        }

        // 4) Optional SteamGridDB (only if SteamGridDbApiKey is configured)
        string? apiKey = config?.SteamGridDbApiKey?.Trim();
        if (!string.IsNullOrWhiteSpace(apiKey))
        {
            string? sgdbPath = await TryDownloadSteamGridDbArtworkAsync(profile, apiKey, stableId, cancellationToken)
                .ConfigureAwait(false);
            if (sgdbPath != null)
                return sgdbPath;
        }

        // 5) Exe icon extraction
        if (!string.IsNullOrWhiteSpace(profile.ExecutablePath) && File.Exists(profile.ExecutablePath))
        {
            string icoPath = Path.Combine(_cacheDirectory, $"{stableId}.ico");
            if (GameMetadataHelper.ExtractIconToFile(profile.ExecutablePath, icoPath) && IsValidImageFile(icoPath))
                return icoPath;

            TryDeleteFile(icoPath);
        }

        // 6) null / placeholder
        return null;
    }

    /// <summary>
    /// Deletes all cached artwork files in the cache directory.
    /// </summary>
    public void ClearCache()
    {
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
        string[] urls =
        [
            $"https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{steamAppId}/library_600x900_2x.jpg",
            $"https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{steamAppId}/header.jpg"
        ];

        foreach (string url in urls)
        {
            cancellationToken.ThrowIfCancellationRequested();
            string targetPath = Path.Combine(_cacheDirectory, $"{stableId}.jpg");
            if (await TryDownloadAndValidateImageAsync(url, targetPath, bearerToken: null, cancellationToken).ConfigureAwait(false))
                return targetPath;
        }

        return null;
    }

    private async Task<string?> TryDownloadSteamGridDbArtworkAsync(
        GameProfile profile,
        string apiKey,
        string stableId,
        CancellationToken cancellationToken)
    {
        try
        {
            int? sgdbGameId = null;

            if (profile.SteamAppId is int steamAppId && steamAppId > 0)
            {
                sgdbGameId = await QuerySteamGridDbGameIdAsync(
                    $"https://www.steamgriddb.com/api/v2/games/steam/{steamAppId}",
                    apiKey,
                    isArrayData: false,
                    cancellationToken).ConfigureAwait(false);
            }

            if (sgdbGameId == null && !string.IsNullOrWhiteSpace(profile.DisplayName))
            {
                string encoded = Uri.EscapeDataString(profile.DisplayName.Trim());
                sgdbGameId = await QuerySteamGridDbGameIdAsync(
                    $"https://www.steamgriddb.com/api/v2/search/autocomplete/{encoded}",
                    apiKey,
                    isArrayData: true,
                    cancellationToken).ConfigureAwait(false);
            }

            if (sgdbGameId == null)
                return null;

            string gridsUrl = $"https://www.steamgriddb.com/api/v2/grids/game/{sgdbGameId.Value}";
            string? imageUrl = await QueryFirstGridImageUrlAsync(gridsUrl, apiKey, cancellationToken).ConfigureAwait(false);
            if (string.IsNullOrWhiteSpace(imageUrl))
                return null;

            string ext = imageUrl.EndsWith(".png", StringComparison.OrdinalIgnoreCase) ? ".png" : ".jpg";
            string targetPath = Path.Combine(_cacheDirectory, $"{stableId}{ext}");
            if (await TryDownloadAndValidateImageAsync(imageUrl, targetPath, bearerToken: null, cancellationToken).ConfigureAwait(false))
                return targetPath;
        }
        catch (OperationCanceledException)
        {
            throw;
        }
        catch { }

        return null;
    }

    private async Task<int?> QuerySteamGridDbGameIdAsync(
        string url,
        string apiKey,
        bool isArrayData,
        CancellationToken cancellationToken)
    {
        using var request = new HttpRequestMessage(HttpMethod.Get, url);
        request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", apiKey);

        using var response = await _httpClient.SendAsync(request, cancellationToken).ConfigureAwait(false);
        if (!response.IsSuccessStatusCode)
            return null;

        await using var stream = await response.Content.ReadAsStreamAsync(cancellationToken).ConfigureAwait(false);
        using var doc = await JsonDocument.ParseAsync(stream, cancellationToken: cancellationToken).ConfigureAwait(false);

        if (!doc.RootElement.TryGetProperty("success", out var successProp) || !successProp.GetBoolean())
            return null;

        if (!doc.RootElement.TryGetProperty("data", out var dataProp))
            return null;

        if (isArrayData)
        {
            if (dataProp.ValueKind != JsonValueKind.Array || dataProp.GetArrayLength() == 0)
                return null;
            var first = dataProp[0];
            return first.TryGetProperty("id", out var idProp) && idProp.TryGetInt32(out int id) ? id : null;
        }

        return dataProp.ValueKind == JsonValueKind.Object &&
               dataProp.TryGetProperty("id", out var objIdProp) &&
               objIdProp.TryGetInt32(out int objId)
            ? objId
            : null;
    }

    private async Task<string?> QueryFirstGridImageUrlAsync(
        string url,
        string apiKey,
        CancellationToken cancellationToken)
    {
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

        var first = dataProp[0];
        return first.TryGetProperty("url", out var urlProp) ? urlProp.GetString() : null;
    }

    private async Task<bool> TryDownloadAndValidateImageAsync(
        string url,
        string targetPath,
        string? bearerToken,
        CancellationToken cancellationToken)
    {
        try
        {
            using var request = new HttpRequestMessage(HttpMethod.Get, url);
            if (!string.IsNullOrWhiteSpace(bearerToken))
                request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", bearerToken);

            using var response = await _httpClient.SendAsync(request, cancellationToken).ConfigureAwait(false);
            if (!response.IsSuccessStatusCode)
                return false;

            byte[] bytes = await response.Content.ReadAsByteArrayAsync(cancellationToken).ConfigureAwait(false);
            if (!IsValidImageBytes(bytes))
                return false;

            EnsureCacheDirectory();
            await File.WriteAllBytesAsync(targetPath, bytes, cancellationToken).ConfigureAwait(false);
            return true;
        }
        catch (OperationCanceledException)
        {
            throw;
        }
        catch
        {
            TryDeleteFile(targetPath);
            return false;
        }
    }

    private string? FindExistingCachedFile(string stableId)
    {
        string[] extensions = [".jpg", ".png", ".webp", ".ico", ".bmp"];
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
        if (profile.SteamAppId is int appId && appId > 0)
            return $"steam_{appId}";

        string key = !string.IsNullOrWhiteSpace(profile.ExecutablePath)
            ? GameProfileStore.NormalizeExecutablePath(profile.ExecutablePath)
            : (!string.IsNullOrWhiteSpace(profile.Id) ? profile.Id : profile.DisplayName ?? "game");

        byte[] hash = SHA256.HashData(Encoding.UTF8.GetBytes(key.ToLowerInvariant()));
        return $"game_{Convert.ToHexString(hash)[..16].ToLowerInvariant()}";
    }

    internal static bool IsValidImageFile(string? path)
    {
        if (string.IsNullOrWhiteSpace(path) || !File.Exists(path))
            return false;

        try
        {
            var fi = new FileInfo(path);
            if (fi.Length < 8)
                return false;

            byte[] header = new byte[Math.Min(16, (int)fi.Length)];
            using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
            int read = fs.Read(header, 0, header.Length);
            return IsValidImageBytes(header.AsSpan(0, read));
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

        // WEBP: RIFF....WEBP
        if (bytes.Length >= 12 &&
            bytes[0] == 0x52 && bytes[1] == 0x49 && bytes[2] == 0x46 && bytes[3] == 0x46 &&
            bytes[8] == 0x57 && bytes[9] == 0x45 && bytes[10] == 0x42 && bytes[11] == 0x50)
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

    public void Dispose()
    {
        if (_ownsHttpClient)
            _httpClient.Dispose();
    }
}
