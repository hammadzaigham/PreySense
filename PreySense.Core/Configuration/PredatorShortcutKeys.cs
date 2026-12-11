namespace PreySense.Core.Configuration;

/// <summary>Virtual keys used with the fixed Predator modifier.</summary>
public sealed record PredatorShortcutKeys
{
    private static readonly HotkeyAction[] Actions =
        [HotkeyAction.Games, HotkeyAction.Overlay, HotkeyAction.Eco, HotkeyAction.Quiet,
            HotkeyAction.Balanced, HotkeyAction.Performance, HotkeyAction.Turbo];

    public uint Games { get; init; } = 'G';
    public uint Overlay { get; init; } = 'R';
    public uint Eco { get; init; } = '1';
    public uint Quiet { get; init; } = '2';
    public uint Balanced { get; init; } = '3';
    public uint Performance { get; init; } = '4';
    public uint Turbo { get; init; } = '5';

    internal bool IsValid => Actions.Select(Get).Distinct().Count() == Actions.Length &&
        Actions.All(action => KeyboardShortcut.IsSupportedKey(Get(action)));

    public uint Get(HotkeyAction action) => action switch
    {
        HotkeyAction.Games => Games,
        HotkeyAction.Overlay => Overlay,
        HotkeyAction.Eco => Eco,
        HotkeyAction.Quiet => Quiet,
        HotkeyAction.Balanced => Balanced,
        HotkeyAction.Performance => Performance,
        HotkeyAction.Turbo => Turbo,
        _ => 0
    };

    private HotkeyAction? FindExact(uint key)
    {
        foreach (var action in Actions)
            if (Get(action) == key) return action;
        return null;
    }

    public HotkeyAction? FindAction(uint key) => FindExact(key) ??
        // Published numeric shortcuts also accepted the corresponding numpad key.
        (key is >= 0x61 and <= 0x65 ? FindExact(key - 0x30) : null);

    public PredatorShortcutKeys Reassign(HotkeyAction action, uint key)
    {
        uint previous = Get(action);
        if (previous == 0) throw new ArgumentOutOfRangeException(nameof(action));
        if (!KeyboardShortcut.IsSupportedKey(key)) throw new ArgumentOutOfRangeException(nameof(key));
        if (previous == key) return this;
        var updated = FindExact(key) is { } owner ? With(owner, previous) : this;
        return updated.With(action, key);
    }

    private PredatorShortcutKeys With(HotkeyAction action, uint key) => action switch
    {
        HotkeyAction.Games => this with { Games = key },
        HotkeyAction.Overlay => this with { Overlay = key },
        HotkeyAction.Eco => this with { Eco = key },
        HotkeyAction.Quiet => this with { Quiet = key },
        HotkeyAction.Balanced => this with { Balanced = key },
        HotkeyAction.Performance => this with { Performance = key },
        HotkeyAction.Turbo => this with { Turbo = key },
        _ => throw new ArgumentOutOfRangeException(nameof(action))
    };
}
