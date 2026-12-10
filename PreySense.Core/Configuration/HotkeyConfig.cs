namespace PreySense.Core.Configuration;

public enum HotkeyAction { Dashboard, Games, Overlay, Eco, Quiet, Balanced, Performance, Turbo, ModeKey }
public enum ModeKeyBehavior { Cycle, ToggleTurbo }

/// <summary>Immutable alternative bindings; OEM shortcuts remain fixed.</summary>
public sealed record HotkeyConfig
{
    public string? Dashboard { get; init; }
    public string? Games { get; init; }
    public string? Overlay { get; init; }
    public string? Eco { get; init; }
    public string? Quiet { get; init; }
    public string? Balanced { get; init; }
    public string? Performance { get; init; }
    public string? Turbo { get; init; }
    public string? ModeKey { get; init; }

    public string? Get(HotkeyAction action) => action switch
    {
        HotkeyAction.Dashboard => Dashboard,
        HotkeyAction.Games => Games,
        HotkeyAction.Overlay => Overlay,
        HotkeyAction.Eco => Eco,
        HotkeyAction.Quiet => Quiet,
        HotkeyAction.Balanced => Balanced,
        HotkeyAction.Performance => Performance,
        HotkeyAction.Turbo => Turbo,
        HotkeyAction.ModeKey => ModeKey,
        _ => throw new ArgumentOutOfRangeException(nameof(action))
    };

    public HotkeyConfig With(HotkeyAction action, string? value) => action switch
    {
        HotkeyAction.Dashboard => this with { Dashboard = value },
        HotkeyAction.Games => this with { Games = value },
        HotkeyAction.Overlay => this with { Overlay = value },
        HotkeyAction.Eco => this with { Eco = value },
        HotkeyAction.Quiet => this with { Quiet = value },
        HotkeyAction.Balanced => this with { Balanced = value },
        HotkeyAction.Performance => this with { Performance = value },
        HotkeyAction.Turbo => this with { Turbo = value },
        HotkeyAction.ModeKey => this with { ModeKey = value },
        _ => throw new ArgumentOutOfRangeException(nameof(action))
    };

    public bool HasConflict(HotkeyAction action, KeyboardShortcut shortcut) =>
        Enum.GetValues<HotkeyAction>().Any(other => other != action &&
            KeyboardShortcut.TryParse(Get(other), out var existing) && existing == shortcut);

    public HotkeyConfig Normalize()
    {
        var normalized = new HotkeyConfig();
        foreach (var action in Enum.GetValues<HotkeyAction>())
            if (KeyboardShortcut.TryParse(Get(action), out var shortcut) && !normalized.HasConflict(action, shortcut))
                normalized = normalized.With(action, shortcut.ToString());
        return normalized;
    }

    public static byte? PowerMode(HotkeyAction action) => action switch
    {
        HotkeyAction.Eco => 0x06, HotkeyAction.Quiet => 0x00, HotkeyAction.Balanced => 0x01,
        HotkeyAction.Performance => 0x04, HotkeyAction.Turbo => 0x05, _ => null
    };
}
