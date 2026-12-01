using PreySense.Mode;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    internal event Action<GameProfile>? GameFavoriteChanged;

    internal bool TryToggleGameFavorite(GameProfile profile)
    {
        var current = GameProfiles.FirstOrDefault(game => game.Id == profile.Id);
        if (current is null)
            return false;

        var edited = current.Copy();
        edited.IsFavorite = !current.IsFavorite;
        try
        {
            SaveGameProfiles(GameProfiles.Select(game => ReferenceEquals(game, current) ? edited : game));
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not save Game favorite: {ex}");
            return false;
        }

        current.IsFavorite = edited.IsFavorite;
        GameFavoriteChanged?.Invoke(current);
        return true;
    }
}
