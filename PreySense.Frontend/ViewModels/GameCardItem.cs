using System.IO;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public sealed partial class GameCardItem : ObservableObject
{
    public GameProfile Profile { get; private set; }

    public string DisplayName => string.IsNullOrWhiteSpace(Profile.DisplayName) ? Profile.ExeName : Profile.DisplayName;
    public string ModeTitle => Profile.ModeTitle;
    public bool IsEnabled => Profile.Enabled;
    public bool IsSteamGame => Profile.SteamAppId is int id && id > 0;
    public string SourceBadge => IsSteamGame ? "Steam" : "Custom";
    public string SubtitleText => string.IsNullOrWhiteSpace(Profile.LaunchTarget)
        ? Profile.ExeName
        : (Profile.LaunchTarget.StartsWith("steam://", StringComparison.OrdinalIgnoreCase)
            ? $"Steam App {Profile.SteamAppId}"
            : Path.GetFileName(Profile.LaunchTarget));

    [ObservableProperty]
    private bool _isActiveSession;

    [ObservableProperty]
    private ImageSource? _artwork;

    [ObservableProperty]
    private bool _hasArtwork;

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
        OnPropertyChanged(nameof(IsSteamGame));
        OnPropertyChanged(nameof(SourceBadge));
        OnPropertyChanged(nameof(SubtitleText));
    }

    public void SetArtwork(ImageSource? image)
    {
        Artwork = image;
        HasArtwork = image is not null;
    }

    public void ClearArtwork()
    {
        Artwork = null;
        HasArtwork = false;
    }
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
    public static ImageSource? LoadFrozenBitmap(string? path, int decodeWidth = 320)
    {
        if (string.IsNullOrWhiteSpace(path) || !File.Exists(path))
            return null;

        try
        {
            byte[] bytes = File.ReadAllBytes(path);
            if (bytes.Length == 0)
                return null;

            using var stream = new MemoryStream(bytes);
            var bitmap = new BitmapImage();
            bitmap.BeginInit();
            bitmap.CacheOption = BitmapCacheOption.OnLoad;
            bitmap.CreateOptions = BitmapCreateOptions.IgnoreImageCache;
            if (decodeWidth > 0)
                bitmap.DecodePixelWidth = decodeWidth;
            bitmap.StreamSource = stream;
            bitmap.EndInit();
            bitmap.Freeze();
            return bitmap;
        }
        catch
        {
            return null;
        }
    }
}
