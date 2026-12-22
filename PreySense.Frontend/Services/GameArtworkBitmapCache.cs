using System.IO;
using System.Windows;
using System.Windows.Media.Imaging;
using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Frontend.Services;

/// <summary>Shares size-aware frozen game artwork without holding windows or touching disk on a memory hit.</summary>
internal static class GameArtworkBitmapCache
{
    private const long MaxBytes = 32 * 1024 * 1024;
    private const int MaxEntries = 96;
    internal const int CardWidth = 165;
    internal const int IconWidth = 44;

    private static readonly object Gate = new();
    private static readonly Dictionary<(string Path, int Width, bool Icon), Entry> Bitmaps = new();
    private static readonly Dictionary<ProfileKey, string> LocalPaths = new();
    private static readonly SemaphoreSlim LocalSlots = new(2);
    private static readonly SemaphoreSlim ProviderSlots = new(4);
    private static long _bytes;
    private static long _revision;

    private record struct ProfileKey(string Id, string? CustomPath, string? CachedPath, bool CacheEnabled);
    private sealed record Entry(BitmapSource Bitmap, DateTime ModifiedUtc, long Length, long Stamp, long Bytes);

    internal readonly record struct Artwork(string Path, bool IsIcon, BitmapSource Bitmap)
    {
        public void Apply(GameCardItem item)
        {
            if (IsIcon)
            {
                item.SetArtwork(null);
                item.SetAppIcon(Bitmap);
            }
            else
            {
                item.SetArtwork(Bitmap);
            }
        }
    }

    internal static Artwork? TryGet(GameProfile profile, GamesConfig? config, int coverWidth, int iconWidth)
    {
        lock (Gate)
        {
            if (TryPath(profile.CustomArtworkPath, coverWidth, iconWidth, out var custom))
                return custom;
            if (LocalPaths.TryGetValue(KeyFor(profile, config), out var local) &&
                TryPath(local, coverWidth, iconWidth, out var warmed))
                return warmed;
            if (config?.ArtworkCacheEnabled != false && TryPath(profile.CachedArtworkPath, coverWidth, iconWidth, out var cached))
                return cached;
            return null;
        }
    }

    private static bool TryPath(string? path, int coverWidth, int iconWidth, out Artwork? artwork)
    {
        artwork = null;
        if (string.IsNullOrWhiteSpace(path))
            return false;

        string key = path.ToUpperInvariant();
        bool icon = GameArtworkService.IsFallbackIconPath(path);
        int width = icon ? iconWidth : coverWidth;
        (string Path, int Width, bool Icon) matchKey = default;
        Entry? match = null;
        foreach (var (candidate, entry) in Bitmaps)
        {
            if (candidate.Path == key && candidate.Icon == icon && candidate.Width >= width &&
                (match is null || candidate.Width < matchKey.Width))
            {
                matchKey = candidate;
                match = entry;
            }
        }
        if (match is null)
            return false;
        Bitmaps[matchKey] = match with { Stamp = ++_revision };
        artwork = new Artwork(path, icon, match.Bitmap);
        return true;
    }

    internal static async Task<Artwork?> LoadAsync(GameArtworkService resolver, GameProfile profile, GamesConfig? config,
        int coverWidth, int iconWidth, CancellationToken token)
    {
        await LocalSlots.WaitAsync(token).ConfigureAwait(false);
        try
        {
            if (LoadLocal(resolver, profile, config, coverWidth, iconWidth) is { IsIcon: false } local)
                return local;
        }
        finally { LocalSlots.Release(); }

        await ProviderSlots.WaitAsync(token).ConfigureAwait(false);
        try
        {
            token.ThrowIfCancellationRequested();
            if (LoadLocal(resolver, profile, config, coverWidth, iconWidth) is { IsIcon: false } raced)
                return raced;
            string? path = await resolver.ResolveArtworkAsync(profile, config, token).ConfigureAwait(false);
            token.ThrowIfCancellationRequested();
            return LoadAndRemember(profile, config, path, coverWidth, iconWidth);
        }
        finally { ProviderSlots.Release(); }
    }

    internal static Artwork? LoadLocal(GameArtworkService resolver, GameProfile profile, GamesConfig? config, int coverWidth, int iconWidth) =>
        LoadAndRemember(profile, config, resolver.FindLocalArtwork(profile, config), coverWidth, iconWidth);

    private static Artwork? LoadAndRemember(GameProfile profile, GamesConfig? config, string? path, int coverWidth, int iconWidth)
    {
        if (path is null)
            return null;
        bool icon = GameArtworkService.IsFallbackIconPath(path);
        if (Load(path, icon ? iconWidth : coverWidth, icon) is not { } bitmap)
            return null;

        lock (Gate)
        {
            var key = KeyFor(profile, config);
            if (LocalPaths.Count >= MaxEntries && !LocalPaths.ContainsKey(key))
                LocalPaths.Remove(LocalPaths.First().Key);
            LocalPaths[key] = path;
        }
        return new Artwork(path, icon, bitmap);
    }

    private static ProfileKey KeyFor(GameProfile profile, GamesConfig? config) =>
        new(profile.Id, profile.CustomArtworkPath, profile.CachedArtworkPath, config?.ArtworkCacheEnabled != false);

    internal static BitmapSource? Load(string path, int width, bool icon = false)
    {
        var info = new FileInfo(path);
        if (!info.Exists)
        {
            Invalidate(path);
            return null;
        }
        var modified = info.LastWriteTimeUtc;
        long length = info.Length;
        string normalized = path.ToUpperInvariant();
        var key = (normalized, width, icon);
        lock (Gate)
        {
            foreach (var stale in Bitmaps.Where(pair => pair.Key.Path == normalized &&
                (pair.Value.ModifiedUtc != modified || pair.Value.Length != length)).Select(pair => pair.Key).ToArray())
                Remove(stale);
            if (TryPath(path, icon ? 0 : width, icon ? width : 0, out var hit))
                return hit!.Value.Bitmap;
        }

        if (ArtworkDecodeHelper.LoadFrozenBitmap(path, width, requirePortrait: !icon) is not BitmapSource bitmap)
            return null;

        info.Refresh();
        if (!info.Exists || info.LastWriteTimeUtc != modified || info.Length != length)
            return null;

        long bytes = (long)bitmap.PixelWidth * bitmap.PixelHeight * Math.Max(4, (bitmap.Format.BitsPerPixel + 7) / 8);
        lock (Gate)
        {
            if (Bitmaps.TryGetValue(key, out var existing) && existing.ModifiedUtc == modified && existing.Length == length)
                return existing.Bitmap;
            if (bytes <= MaxBytes)
            {
                Remove(key);
                while (_bytes + bytes > MaxBytes || Bitmaps.Count >= MaxEntries)
                    Remove(Bitmaps.MinBy(pair => pair.Value.Stamp).Key);
                Bitmaps[key] = new Entry(bitmap, modified, length, ++_revision, bytes);
                _bytes += bytes;
            }
        }
        return bitmap;
    }

    internal static void Invalidate(string? path)
    {
        if (path is null)
            return;
        string normalized = path.ToUpperInvariant();
        lock (Gate)
        {
            foreach (var key in Bitmaps.Keys.Where(key => key.Path == normalized).ToArray())
                Remove(key);
            foreach (var key in LocalPaths.Where(pair => string.Equals(pair.Value, path, StringComparison.OrdinalIgnoreCase))
                         .Select(pair => pair.Key).ToArray())
                LocalPaths.Remove(key);
        }
    }

    internal static Artwork? RevalidateWarmArtwork(Artwork? warmed)
    {
        if (warmed is not { } artwork)
            return null;
        try
        {
            _ = File.GetAttributes(artwork.Path);
            return artwork;
        }
        catch (Exception ex) when (ex is FileNotFoundException or DirectoryNotFoundException)
        {
            Invalidate(artwork.Path);
            return null;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            return artwork;
        }
    }

    internal static void InvalidateDirectory(string directory)
    {
        string prefix = Path.GetFullPath(directory).TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;
        lock (Gate)
        {
            foreach (var key in Bitmaps.Keys.Where(key => key.Path.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)).ToArray())
                Remove(key);
            foreach (var key in LocalPaths.Where(pair => pair.Value.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                         .Select(pair => pair.Key).ToArray())
                LocalPaths.Remove(key);
        }
    }

    internal static void ScheduleWarmup(FrameworkElement window, MainViewModel viewModel, CancellationToken token)
    {
        _ = window.Dispatcher.InvokeAsync(() =>
        {
            if (token.IsCancellationRequested)
                return;
            var config = ConfigurationService.Instance.GetArtworkSettings();
            int coverWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(window, CardWidth);
            int iconWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(window, IconWidth);
            const int firstScreen = 15;
            var profiles = viewModel.GameProfiles
                .OrderBy(profile => string.IsNullOrWhiteSpace(profile.DisplayName) ? profile.ExeName : profile.DisplayName,
                    StringComparer.CurrentCultureIgnoreCase)
                .ToArray();
            var warmProfiles = profiles.Where(profile => profile.IsFavorite).Take(firstScreen)
                .Concat(profiles.Take(firstScreen)).Distinct().Select(profile => profile.Copy()).ToArray();
            _ = Task.Run(() =>
            {
                using var resolver = new GameArtworkService();
                foreach (var profile in warmProfiles)
                {
                    if (token.IsCancellationRequested)
                        return;
                    try { LoadLocal(resolver, profile, config, coverWidth, iconWidth); }
                    catch (Exception ex)
                    {
                        AppLogger.Debug(() => $"Game artwork warmup skipped a file: {ex.GetType().Name}");
                    }
                }
            }, token);
        }, System.Windows.Threading.DispatcherPriority.ContextIdle);
    }

    private static void Remove((string Path, int Width, bool Icon) key)
    {
        if (Bitmaps.Remove(key, out var removed))
            _bytes -= removed.Bytes;
    }
}
