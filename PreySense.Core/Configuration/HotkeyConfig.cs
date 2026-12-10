namespace PreySense.Core.Configuration;

public enum HotkeyAction { Dashboard, Games, Overlay, Eco, Quiet, Balanced, Performance, Turbo, ModeKey }
public enum ModeKeyBehavior { Cycle = 0, ToggleTurbo = 1, TogglePerformance = 2 }

/// <summary>Immutable alternative bindings and a permutation of the five Predator mode shortcuts.</summary>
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

    public int PredatorEco { get; init; } = 1;
    public int PredatorQuiet { get; init; } = 2;
    public int PredatorBalanced { get; init; } = 3;
    public int PredatorPerformance { get; init; } = 4;
    public int PredatorTurbo { get; init; } = 5;

    private static readonly HotkeyAction[] ModeActions =
        [HotkeyAction.Eco, HotkeyAction.Quiet, HotkeyAction.Balanced, HotkeyAction.Performance, HotkeyAction.Turbo];

    public int PredatorNumber(HotkeyAction action) => action switch
    {
        HotkeyAction.Eco => PredatorEco,
        HotkeyAction.Quiet => PredatorQuiet,
        HotkeyAction.Balanced => PredatorBalanced,
        HotkeyAction.Performance => PredatorPerformance,
        HotkeyAction.Turbo => PredatorTurbo,
        _ => 0
    };

    public HotkeyAction? PredatorAction(int number)
    {
        foreach (var action in ModeActions)
            if (PredatorNumber(action) == number) return action;
        return null;
    }

    private HotkeyConfig WithPredatorNumber(HotkeyAction action, int number) => action switch
    {
        HotkeyAction.Eco => this with { PredatorEco = number },
        HotkeyAction.Quiet => this with { PredatorQuiet = number },
        HotkeyAction.Balanced => this with { PredatorBalanced = number },
        HotkeyAction.Performance => this with { PredatorPerformance = number },
        HotkeyAction.Turbo => this with { PredatorTurbo = number },
        _ => throw new ArgumentOutOfRangeException(nameof(action))
    };

    public HotkeyConfig ReassignPredatorNumber(HotkeyAction action, int number)
    {
        int previous = PredatorNumber(action);
        if (previous == 0 || number is < 1 or > 5)
            throw new ArgumentOutOfRangeException(nameof(number));
        if (previous == number) return this;
        var owner = PredatorAction(number) ?? throw new InvalidOperationException("Invalid Predator mapping.");
        return WithPredatorNumber(owner, previous).WithPredatorNumber(action, number);
    }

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

    public HotkeyAction? FindConflict(HotkeyAction action, KeyboardShortcut shortcut)
    {
        foreach (var other in Enum.GetValues<HotkeyAction>())
            if (other != action && KeyboardShortcut.TryParse(Get(other), out var existing) && existing == shortcut)
                return other;
        return null;
    }

    public bool HasConflict(HotkeyAction action, KeyboardShortcut shortcut) => FindConflict(action, shortcut).HasValue;

    public HotkeyConfig Normalize()
    {
        var normalized = new HotkeyConfig();
        if (ModeActions.Select(PredatorNumber).Order().SequenceEqual(Enumerable.Range(1, 5)))
            foreach (var action in ModeActions)
                normalized = normalized.WithPredatorNumber(action, PredatorNumber(action));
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
