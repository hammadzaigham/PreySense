using PreySense.Core.Games;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class GameStoreDiscoveryTests
{
    [TestMethod]
    public async Task DiscoveryRunsAllSourcesAndReturnsSuccessesAfterAnotherStoreFails()
    {
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        int started = 0;
        async Task<IReadOnlyList<GameProfile>> Discover(GameStorePlatform store, CancellationToken token)
        {
            if (Interlocked.Increment(ref started) == 4)
                release.TrySetResult();
            await release.Task.WaitAsync(TimeSpan.FromSeconds(5), token);
            if (store == GameStorePlatform.Steam)
                throw new IOException("Fixture store unavailable.");
            return [new GameProfile { DisplayName = store.ToString(), Store = store }];
        }

        var stores = new[] { GameStorePlatform.Epic, GameStorePlatform.Gog, GameStorePlatform.Steam, GameStorePlatform.Xbox };
        var discovery = new GameStoreDiscovery(stores.ToDictionary(
            store => store,
            store => (Func<CancellationToken, Task<IReadOnlyList<GameProfile>>>)(token => Discover(store, token))));
        var result = await discovery.DiscoverAsync(null, CancellationToken.None);

        CollectionAssert.AreEquivalent(new[] { GameStorePlatform.Epic, GameStorePlatform.Gog, GameStorePlatform.Xbox },
            result.Profiles.Select(profile => profile.EffectiveStore).ToArray());
        CollectionAssert.AreEqual(new[] { GameStorePlatform.Steam }, result.FailedStores.ToArray());
    }

    [TestMethod]
    public async Task IndividualDiscoveryInvokesOnlySelectedStore()
    {
        foreach (var selected in new[] { GameStorePlatform.Epic, GameStorePlatform.Gog, GameStorePlatform.Steam, GameStorePlatform.Xbox })
        {
            var stores = new[] { GameStorePlatform.Epic, GameStorePlatform.Gog, GameStorePlatform.Steam, GameStorePlatform.Xbox };
            int calls = 0;
            var discovery = new GameStoreDiscovery(stores.ToDictionary(
                store => store,
                store => (Func<CancellationToken, Task<IReadOnlyList<GameProfile>>>)(_ =>
                {
                    Interlocked.Increment(ref calls);
                    return Task.FromResult<IReadOnlyList<GameProfile>>([new GameProfile { Store = store }]);
                })));
            var result = await discovery.DiscoverAsync(selected, CancellationToken.None);
            Assert.AreEqual(1, calls);
            Assert.AreEqual(selected, result.Profiles.Single().EffectiveStore);
            Assert.HasCount(0, result.FailedStores);
        }
    }

    [TestMethod]
    public void ImportIdentityScopesStoreIdsAndDeduplicatesExactExecutableAliases()
    {
        var original = new GameProfile
        {
            Store = GameStorePlatform.Epic, StoreId = "123",
            ExecutablePath = @"C:/Games/A/main.exe",
            RuntimeExecutables = [@"C:/Games/A/runtime.exe"]
        };
        var index = new GameImportIdentity([original]);
        Assert.IsTrue(index.Contains(new GameProfile { Store = GameStorePlatform.Epic, StoreId = "123" }));
        Assert.IsFalse(index.Contains(new GameProfile { Store = GameStorePlatform.Gog, StoreId = "123" }));
        Assert.IsTrue(index.Contains(new GameProfile { ExecutablePath = @"c:/games/a/Runtime.exe" }));
        Assert.IsFalse(index.Contains(new GameProfile { ExecutablePath = @"C:/Games/B/runtime.exe" }));
    }

    [TestMethod]
    public void LegacyPlatformInferenceUsesLaunchMetadataAndExplicitStoreTakesPrecedence()
    {
        Assert.AreEqual(GameStorePlatform.Steam, new GameProfile { SteamAppId = 42 }.EffectiveStore);
        Assert.AreEqual(GameStorePlatform.Standalone,
            new GameProfile { CachedArtworkPath = @"C:/cache/steam_42.jpg" }.EffectiveStore);
        Assert.AreEqual(GameStorePlatform.Epic, new GameProfile { LaunchTarget = "com.epicgames.launcher://apps/123" }.EffectiveStore);
        Assert.AreEqual(GameStorePlatform.Xbox, new GameProfile { LaunchTarget = @"shell:AppsFolder/Game!Game" }.EffectiveStore);
        Assert.AreEqual(GameStorePlatform.Gog, new GameProfile { Store = GameStorePlatform.Gog, SteamAppId = 42 }.EffectiveStore);
    }

    [TestMethod]
    public void ConfigurationRecoversLegacyGogOnlyFromMatchingInstalledManifest()
    {
        string root = Path.Combine(Path.GetTempPath(), $"PreySense-Gog-{Guid.NewGuid():N}");
        Directory.CreateDirectory(root);
        try
        {
            string gamePath = Path.Combine(root, "game.exe");
            string otherPath = Path.Combine(root, "other.exe");
            File.WriteAllBytes(gamePath, []);
            File.WriteAllBytes(otherPath, []);
            File.WriteAllText(Path.Combine(root, "goggame-123.info"), """
                {"gameId":"123","name":"Fixture","playTasks":[{"type":"FileTask","isPrimary":true,"path":"game.exe"}]}
                """);
            string configPath = Path.Combine(root, "preysense.json");
            using (var store = new ConfigurationService(configPath))
                store.Update(config =>
                {
                    config.Games.Profiles.Add(new GameProfile
                    {
                        Id = "legacy", DisplayName = "User title", ExecutablePath = gamePath,
                        LaunchTarget = gamePath, InstallDirectory = root, IsFavorite = true
                    });
                    config.Games.Profiles.Add(new GameProfile
                    {
                        Id = "unrelated", ExecutablePath = otherPath, LaunchTarget = otherPath, InstallDirectory = root
                    });
                });

            using var reloaded = new ConfigurationService(configPath);
            var config = reloaded.GetCurrent();
            Assert.AreEqual(PreySenseConfig.CurrentSchemaVersion, config.SchemaVersion);
            var recovered = config.Games.Profiles.Single(profile => profile.Id == "legacy");
            Assert.AreEqual(GameStorePlatform.Gog, recovered.Store);
            Assert.AreEqual("123", recovered.StoreId);
            Assert.IsTrue(recovered.IsFavorite);
            Assert.AreEqual("User title", recovered.DisplayName);
            Assert.IsNull(config.Games.Profiles.Single(profile => profile.Id == "unrelated").Store);
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    [DataRow(GameStorePlatform.Steam, "steam://rungameid/42")]
    [DataRow(GameStorePlatform.Epic, "com.epicgames.launcher://apps/fixture?action=launch")]
    [DataRow(GameStorePlatform.Xbox, "shell:AppsFolder/Fixture!Game")]
    public void StoreLaunchRequestPreservesRegisteredTarget(GameStorePlatform store, string target)
    {
        var request = GameLauncher.BuildLaunchRequest(new GameProfile { Store = store, LaunchTarget = target });
        Assert.AreEqual(target, request.Target);
        Assert.IsTrue(request.IsUriOrShortcut);
    }

    [TestMethod]
    public void StoreEntryPreservesSourceAndLaunchDetails()
    {
        var profile = new StoreGameEntry
        {
            Platform = GameStorePlatform.Gog,
            StoreId = "123",
            Name = "Fixture",
            PrimaryExecutablePath = @"C:/Games/Fixture/game.exe",
            LaunchArguments = "-safe-mode",
            WorkingDirectory = @"C:/Games/Fixture/bin"
        }.ToGameProfile();
        var request = GameLauncher.BuildLaunchRequest(profile);
        Assert.AreEqual(GameStorePlatform.Gog, profile.EffectiveStore);
        Assert.AreEqual("123", profile.StoreId);
        Assert.AreEqual(@"C:/Games/Fixture/game.exe", request.Target);
        Assert.AreEqual("-safe-mode", request.Arguments);
        Assert.AreEqual(@"C:/Games/Fixture/bin", request.WorkingDirectory);
    }

    [TestMethod]
    public void StoreSortingGroupsByDisplayedStoreThenTitle()
    {
        var rows = new[]
        {
            new GameCardItem(new GameProfile { DisplayName = "Zulu", Store = GameStorePlatform.Epic }),
            new GameCardItem(new GameProfile { DisplayName = "Amber", Store = GameStorePlatform.Gog }),
            new GameCardItem(new GameProfile { DisplayName = "Bravo", Store = GameStorePlatform.Epic })
        };
        var sorted = GameStoreLabels.OrderByStore(rows).ToArray();
        int firstEpic = Array.FindIndex(sorted, row => row.Profile.EffectiveStore == GameStorePlatform.Epic);
        Assert.AreEqual("Bravo", sorted[firstEpic].DisplayName);
        Assert.AreEqual("Zulu", sorted[firstEpic + 1].DisplayName);
        var labels = sorted.Select(row => GameStoreLabels.Get(row.Profile.EffectiveStore)).ToArray();
        CollectionAssert.AreEqual(labels.OrderBy(name => name, StringComparer.CurrentCultureIgnoreCase).ToArray(), labels);
    }

    [TestMethod]
    public void StoreEntries_ToGameProfile_SetsSinglePrimaryExecutableAndLeavesRuntimeExecutablesEmpty()
    {
        var steamProfile = new SteamGameEntry
        {
            SteamAppId = 1091500,
            Name = "Cyberpunk 2077",
            InstallDirectory = @"C:\Games\Cyberpunk 2077",
            PrimaryExecutablePath = @"C:\Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe",
            CandidateExecutables = [@"C:\Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe", @"C:\Games\Cyberpunk 2077\REDprelauncher.exe"]
        }.ToGameProfile();

        Assert.AreEqual(@"C:\Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe", steamProfile.ExecutablePath);
        Assert.AreEqual("steam://rungameid/1091500", steamProfile.LaunchTarget);
        Assert.HasCount(0, steamProfile.RuntimeExecutables);

        var epicProfile = new StoreGameEntry
        {
            Platform = GameStorePlatform.Epic,
            StoreId = "app-1",
            Name = "Alan Wake 2",
            InstallDirectory = @"C:\Games\AlanWake2",
            LaunchTarget = "com.epicgames.launcher://apps/app-1?action=launch",
            PrimaryExecutablePath = @"C:\Games\AlanWake2\AlanWake2.exe",
            CandidateExecutables = [@"C:\Games\AlanWake2\AlanWake2.exe", @"C:\Games\AlanWake2\Helper.exe"]
        }.ToGameProfile();

        Assert.AreEqual(@"C:\Games\AlanWake2\AlanWake2.exe", epicProfile.ExecutablePath);
        Assert.AreEqual("com.epicgames.launcher://apps/app-1?action=launch", epicProfile.LaunchTarget);
        Assert.HasCount(0, epicProfile.RuntimeExecutables);
    }
}
