using System.IO;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public sealed partial class GameCardItem : ObservableObject
{
    public GameProfile Profile { get; private set; }

    public string DisplayName => string.IsNullOrWhiteSpace(Profile.DisplayName) ? Profile.ExeName : Profile.DisplayName;
    public string ModeTitle => Profile.ModeTitle;
    public bool IsEnabled => Profile.Enabled;
    public bool IsFavorite => Profile.IsFavorite;
    public string SubtitleText => string.IsNullOrWhiteSpace(Profile.LaunchTarget)
        ? Profile.ExeName
        : Path.GetFileName(Profile.LaunchTarget);

    [ObservableProperty]
    private ImageSource? _artwork;

    [ObservableProperty]
    private bool _hasArtwork;

    [ObservableProperty]
    private ImageSource? _appIcon;

    [ObservableProperty]
    private bool _hasAppIcon;

    public GameCardItem(GameProfile profile)
    {
        Profile = profile ?? throw new ArgumentNullException(nameof(profile));
    }

    public void UpdateProfile(GameProfile profile)
    {
        Profile = profile ?? throw new ArgumentNullException(nameof(profile));
        OnPropertyChanged(nameof(Profile));
        OnPropertyChanged(nameof(DisplayName));
        OnPropertyChanged(nameof(ModeTitle));
        OnPropertyChanged(nameof(IsEnabled));
        RefreshFavorite();
        OnPropertyChanged(nameof(SubtitleText));
    }

    internal void RefreshFavorite() => OnPropertyChanged(nameof(IsFavorite));

    internal static IOrderedEnumerable<GameCardItem> OrderFavoritesFirst(IEnumerable<GameCardItem> cards) =>
        cards.OrderByDescending(card => card.IsFavorite)
            .ThenBy(card => card.DisplayName, StringComparer.CurrentCultureIgnoreCase);

    internal static IEnumerable<GameCardItem> OrderBy(IEnumerable<GameCardItem> cards, GameLibrarySort sort) => sort switch
    {
        GameLibrarySort.NameDescending => cards.OrderByDescending(card => card.DisplayName, StringComparer.CurrentCultureIgnoreCase),
        GameLibrarySort.Store => GameStoreLabels.OrderByStore(cards),
        GameLibrarySort.Favorites => OrderFavoritesFirst(cards),
        GameLibrarySort.RecentlyAdded => cards
            .OrderByDescending(card => card.Profile.DateAddedUtc ?? DateTimeOffset.MinValue)
            .ThenBy(card => card.DisplayName, StringComparer.CurrentCultureIgnoreCase),
        GameLibrarySort.LastPlayed => cards
            .OrderByDescending(card => card.Profile.LastPlayedUtc ?? DateTimeOffset.MinValue)
            .ThenBy(card => card.DisplayName, StringComparer.CurrentCultureIgnoreCase),
        _ => cards.OrderBy(card => card.DisplayName, StringComparer.CurrentCultureIgnoreCase)
    };

    public void SetArtwork(ImageSource? image)
    {
        Artwork = image;
        HasArtwork = image is not null;
        if (HasArtwork)
        {
            AppIcon = null;
            HasAppIcon = false;
        }
    }

    public void SetAppIcon(ImageSource? icon)
    {
        AppIcon = icon;
        HasAppIcon = icon is not null;
    }

    public void ClearArtwork()
    {
        Artwork = null;
        HasArtwork = false;
        AppIcon = null;
        HasAppIcon = false;
    }
}

public enum GameLibrarySort
{
    NameAscending = 0,
    NameDescending = 1,
    Store = 2,
    Favorites = 3,
    RecentlyAdded = 4,
    LastPlayed = 5
}

public sealed class GameCardRow
{
    public IReadOnlyList<GameCardItem> Items { get; }
    public int Columns { get; }

    public GameCardRow(IReadOnlyList<GameCardItem> items, int columns)
    {
        Items = items;
        Columns = Math.Max(1, columns);
    }
}

internal static class ArtworkDecodeHelper
{
    public static bool CanDecode(byte[] bytes)
    {
        if (bytes is null || bytes.Length == 0)
            return false;

        try
        {
            using var stream = new MemoryStream(bytes);
            var bitmap = new BitmapImage();
            bitmap.BeginInit();
            bitmap.CacheOption = BitmapCacheOption.OnLoad;
            bitmap.DecodePixelWidth = 32;
            bitmap.StreamSource = stream;
            bitmap.EndInit();
            bitmap.Freeze();
            return bitmap.PixelWidth > 0 && bitmap.PixelHeight > 0;
        }
        catch
        {
            return false;
        }
    }

    public static int GetDpiAwareDecodeWidth(Visual? visual, double renderedDipWidth, int minWidth = 0)
    {
        double dpiScale = 1.0;
        if (visual is not null)
        {
            try
            {
                var dpi = VisualTreeHelper.GetDpi(visual);
                if (dpi.DpiScaleX > 0)
                    dpiScale = dpi.DpiScaleX;
            }
            catch { }
        }

        int scaled = (int)Math.Ceiling(Math.Max(1.0, renderedDipWidth) * dpiScale);
        return Math.Max(minWidth, scaled);
    }

    public static ImageSource? LoadFrozenBitmap(string? path, int decodeWidth = 0, bool requirePortrait = false)
    {
        if (string.IsNullOrWhiteSpace(path))
            return null;

        try
        {
            using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete, bufferSize: 4096);
            if (stream.Length == 0)
                return null;

            int naturalWidth = 0;
            int naturalHeight = 0;
            if (decodeWidth > 0)
            {
                var decoder = BitmapDecoder.Create(
                    stream,
                    BitmapCreateOptions.DelayCreation,
                    BitmapCacheOption.None);
                if (decoder.Frames.Count == 0)
                    return null;

                var frame = decoder.Frames[0];
                naturalWidth = frame.PixelWidth;
                naturalHeight = frame.PixelHeight;
                stream.Position = 0;
            }

            var bitmap = new BitmapImage();
            bitmap.BeginInit();
            bitmap.CacheOption = BitmapCacheOption.OnLoad;
            if (requirePortrait && naturalWidth > 0 && naturalHeight <= naturalWidth)
                return null;

            // Limit decode height for unusually tall covers while preserving the source aspect ratio.
            int heightLimit = (int)Math.Min((long)decodeWidth * 3, int.MaxValue);
            if (decodeWidth > 0 && naturalHeight > heightLimit &&
                (long)naturalHeight * decodeWidth > (long)naturalWidth * heightLimit)
                bitmap.DecodePixelHeight = heightLimit;
            else if (decodeWidth > 0 && naturalWidth > decodeWidth)
                bitmap.DecodePixelWidth = decodeWidth;
            bitmap.StreamSource = stream;
            bitmap.EndInit();
            if (requirePortrait && naturalWidth == 0 && bitmap.PixelHeight <= bitmap.PixelWidth)
                return null;
            bitmap.Freeze();
            return bitmap;
        }
        catch
        {
            return null;
        }
    }
}
