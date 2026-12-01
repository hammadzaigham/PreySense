using System.Globalization;
using PreySense.Mode;

namespace PreySense.Core.Games;

public sealed record GameStoreDiscoveryResult(
    IReadOnlyList<GameProfile> Profiles,
    IReadOnlyList<GameStorePlatform> FailedStores);

/// <summary>Coordinates independent store adapters without imposing a provider order.</summary>
public sealed class GameStoreDiscovery
{
    private readonly IReadOnlyDictionary<GameStorePlatform, Func<CancellationToken, Task<IReadOnlyList<GameProfile>>>> _sources;

    public GameStoreDiscovery() : this(new Dictionary<GameStorePlatform, Func<CancellationToken, Task<IReadOnlyList<GameProfile>>>>
    {
        [GameStorePlatform.Epic] = async token => (await new EpicLibraryImporter()
            .ImportInstalledGamesAsync(cancellationToken: token).ConfigureAwait(false)).Select(entry => entry.ToGameProfile()).ToArray(),
        [GameStorePlatform.Gog] = async token => (await new GogLibraryImporter()
            .ImportInstalledGamesAsync(cancellationToken: token).ConfigureAwait(false)).Select(entry => entry.ToGameProfile()).ToArray(),
        [GameStorePlatform.Steam] = async token => (await new SteamLibraryImporter()
            .ImportInstalledGamesAsync(cancellationToken: token).ConfigureAwait(false)).Select(entry => entry.ToGameProfile()).ToArray(),
        [GameStorePlatform.Xbox] = async token => (await new XboxLibraryImporter()
            .ImportInstalledGamesAsync(cancellationToken: token).ConfigureAwait(false)).Select(entry => entry.ToGameProfile()).ToArray()
    }) { }

    internal GameStoreDiscovery(IReadOnlyDictionary<GameStorePlatform, Func<CancellationToken, Task<IReadOnlyList<GameProfile>>>> sources)
        => _sources = sources;

    public async Task<GameStoreDiscoveryResult> DiscoverAsync(GameStorePlatform? store, CancellationToken cancellationToken)
    {
        var sources = store is { } selected
            ? _sources.Where(pair => pair.Key == selected)
            : _sources;
        var batches = await Task.WhenAll(sources.Select(source => Task.Run(
            () => DiscoverStoreAsync(source.Key, source.Value, cancellationToken), cancellationToken))).ConfigureAwait(false);

        return new GameStoreDiscoveryResult(
            batches.SelectMany(batch => batch.Profiles).ToArray(),
            batches.Where(batch => batch.Failed).Select(batch => batch.Store).ToArray());
    }

    private static async Task<(GameStorePlatform Store, IReadOnlyList<GameProfile> Profiles, bool Failed)> DiscoverStoreAsync(
        GameStorePlatform store, Func<CancellationToken, Task<IReadOnlyList<GameProfile>>> discover,
        CancellationToken cancellationToken)
    {
        try
        {
            var profiles = await discover(cancellationToken).ConfigureAwait(false);
            cancellationToken.ThrowIfCancellationRequested();
            return (store, profiles, false);
        }
        catch (Exception ex) when (!cancellationToken.IsCancellationRequested)
        {
            AppLogger.Error($"{store} discovery failed: {ex}");
            return (store, Array.Empty<GameProfile>(), true);
        }
    }
}

/// <summary>Deduplicates imported entries by source ID, launch target, or exact executable path.</summary>
public sealed class GameImportIdentity
{
    private readonly HashSet<string> _ids = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _storeIds = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _launchTargets = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _executablePaths = new(StringComparer.OrdinalIgnoreCase);

    public GameImportIdentity(IEnumerable<GameProfile> profiles)
    {
        foreach (var profile in profiles)
            Add(profile);
    }

    public bool Contains(GameProfile profile) =>
        _ids.Contains(profile.Id) ||
        (GetStoreKey(profile) is { } storeKey && _storeIds.Contains(storeKey)) ||
        (GetLaunchTarget(profile) is { } target && _launchTargets.Contains(target)) ||
        GetExecutablePaths(profile).Any(_executablePaths.Contains);

    public void Add(GameProfile profile)
    {
        if (!string.IsNullOrWhiteSpace(profile.Id))
            _ids.Add(profile.Id);
        if (GetStoreKey(profile) is { } storeKey)
            _storeIds.Add(storeKey);
        if (GetLaunchTarget(profile) is { } target)
            _launchTargets.Add(target);
        _executablePaths.UnionWith(GetExecutablePaths(profile));
    }

    private static string? GetStoreKey(GameProfile profile)
    {
        var store = profile.EffectiveStore;
        var id = profile.StoreId?.Trim();
        if (string.IsNullOrEmpty(id) && store == GameStorePlatform.Steam && profile.SteamAppId is > 0)
            id = profile.SteamAppId.Value.ToString(CultureInfo.InvariantCulture);
        return store != GameStorePlatform.Standalone && !string.IsNullOrEmpty(id) ? $"{store}:{id}" : null;
    }

    private static string? GetLaunchTarget(GameProfile profile)
    {
        var target = profile.LaunchTarget?.Trim();
        return string.IsNullOrEmpty(target) ? null :
            GameLauncher.IsUriTarget(target) ? target : GameProfileStore.NormalizeExecutablePath(target);
    }

    private static IEnumerable<string> GetExecutablePaths(GameProfile profile) =>
        (profile.RuntimeExecutables ?? []).Prepend(profile.ExecutablePath)
            .Where(path => !string.IsNullOrWhiteSpace(path))
            .Select(GameProfileStore.NormalizeExecutablePath)
            .Where(path => path.Length > 0);
}
