using PreySense.Core.Games;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Services;

internal static class GameStoreLabels
{
    internal static string Key(GameStorePlatform store) => store switch
    {
        GameStorePlatform.Epic => "Store_Epic",
        GameStorePlatform.Gog => "Store_Gog",
        GameStorePlatform.Steam => "Store_Steam",
        GameStorePlatform.Xbox => "Store_Xbox",
        _ => "Store_Standalone"
    };

    internal static string Get(GameStorePlatform store) => LocalizationService.Get(Key(store));

    internal static IOrderedEnumerable<GameCardItem> OrderByStore(IEnumerable<GameCardItem> cards) =>
        cards.OrderBy(item => Get(item.Profile.EffectiveStore), StringComparer.CurrentCultureIgnoreCase)
             .ThenBy(item => item.DisplayName, StringComparer.CurrentCultureIgnoreCase);
}
