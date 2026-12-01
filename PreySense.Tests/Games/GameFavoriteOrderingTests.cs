using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Tests.Games;

[TestClass]
public class GameFavoriteOrderingTests
{
    [TestMethod]
    public void FavoritesComeFirstWithAlphabeticalNamesWithinEachGroup()
    {
        GameCardItem[] cards =
        [
            new(new GameProfile { DisplayName = "Zulu", IsFavorite = true }),
            new(new GameProfile { DisplayName = "Delta" }),
            new(new GameProfile { DisplayName = "Bravo", IsFavorite = true }),
            new(new GameProfile { DisplayName = "Alpha" })
        ];

        CollectionAssert.AreEqual(new[] { "Bravo", "Zulu", "Alpha", "Delta" },
            GameCardItem.OrderFavoritesFirst(cards).Select(card => card.DisplayName).ToArray());
    }
}
