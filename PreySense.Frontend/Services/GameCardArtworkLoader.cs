using System.Windows;
using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Services;

/// <summary>Loads artwork for realized cards and releases their references when recycled.</summary>
internal sealed class GameCardArtworkLoader(GameArtworkService resolver) : IDisposable
{
    private readonly HashSet<FrameworkElement> _cards = [];
    private readonly Dictionary<FrameworkElement, (GameCardItem Item, CancellationTokenSource Source)> _pending = [];
    private bool _disposed;

    internal void Track(object sender, RoutedEventArgs e)
    {
        var element = (FrameworkElement)sender;
        _cards.Add(element);
        Load(element);
    }

    internal void Untrack(object sender, RoutedEventArgs e)
    {
        var element = (FrameworkElement)sender;
        _cards.Remove(element);
        Cancel(element);
        (element.DataContext as GameCardItem)?.ClearArtwork();
    }

    internal void Recycle(object sender, DependencyPropertyChangedEventArgs e)
    {
        (e.OldValue as GameCardItem)?.ClearArtwork();
        Load((FrameworkElement)sender);
    }

    internal void VisibilityChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        var element = (FrameworkElement)sender;
        if (element.IsVisible)
            Load(element);
    }

    internal void ReloadVisible()
    {
        foreach (var element in _cards.ToArray())
            Load(element);
    }

    internal void Pause()
    {
        if (_disposed)
            return;
        foreach (var element in _pending.Keys.ToArray())
            Cancel(element);
        foreach (var element in _cards)
            (element.DataContext as GameCardItem)?.ClearArtwork();
    }

    private async void Load(FrameworkElement element)
    {
        if (_disposed || !element.IsLoaded || !element.IsVisible || element.DataContext is not GameCardItem card ||
            _pending.TryGetValue(element, out var pending) && ReferenceEquals(card, pending.Item))
            return;

        Cancel(element);
        var profile = card.Profile.Copy();
        var config = ConfigurationService.Instance.GetArtworkSettings();
        int width = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(element, GameArtworkBitmapCache.CardWidth);
        int iconWidth = ArtworkDecodeHelper.GetDpiAwareDecodeWidth(element, GameArtworkBitmapCache.IconWidth);
        var request = new CancellationTokenSource();
        var token = request.Token;
        var warmed = GameArtworkBitmapCache.TryGet(profile, config, width, iconWidth);
        warmed?.Apply(card);
        _pending[element] = (card, request);
        GameArtworkBitmapCache.Artwork? loaded = null;
        var survivingWarmArtwork = warmed;
        try
        {
            loaded = await Task.Run(async () =>
            {
                survivingWarmArtwork = GameArtworkBitmapCache.RevalidateWarmArtwork(warmed);
                return await GameArtworkBitmapCache.LoadAsync(resolver, profile, config, width, iconWidth, token)
                    .ConfigureAwait(false);
            }, token).ConfigureAwait(false);
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
        catch (Exception ex)
        {
            if (!token.IsCancellationRequested)
                AppLogger.Error($"Game card artwork load failed: {ex.GetType().Name}");
        }

        if (token.IsCancellationRequested)
            return;

        await element.Dispatcher.InvokeAsync(() =>
        {
            if (token.IsCancellationRequested || !_pending.TryGetValue(element, out var current) || !ReferenceEquals(current.Source, request))
                return;
            _pending.Remove(element);
            request.Dispose();
            if (!element.IsVisible || !ReferenceEquals(element.DataContext, card) ||
                card.Profile.CustomArtworkPath != profile.CustomArtworkPath || card.Profile.CachedArtworkPath != profile.CachedArtworkPath)
                return;
            if (loaded is { } result)
            {
                if (!string.Equals(result.Path, profile.CustomArtworkPath, StringComparison.OrdinalIgnoreCase))
                    card.Profile.CachedArtworkPath = result.Path;
                result.Apply(card);
            }
            else if (warmed is not null && survivingWarmArtwork is null)
                card.ClearArtwork();
        });
    }

    private void Cancel(FrameworkElement element)
    {
        if (_pending.Remove(element, out var request))
        {
            request.Source.Cancel();
            request.Source.Dispose();
        }
    }

    public void Dispose()
    {
        if (_disposed)
            return;
        Pause();
        _disposed = true;
        _cards.Clear();
    }
}
