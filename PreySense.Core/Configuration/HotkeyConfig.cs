using System.Text.Json.Serialization;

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

    public PredatorShortcutKeys PredatorKeys { get; init; } = new();

    // Schema 4 in v3.4.0.7 stored only the five Predator + number assignments.
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] public int? PredatorEco { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] public int? PredatorQuiet { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] public int? PredatorBalanced { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] public int? PredatorPerformance { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] public int? PredatorTurbo { get; init; }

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
        var keys = PredatorKeys ?? new();
        int[] legacy = [PredatorEco ?? 1, PredatorQuiet ?? 2, PredatorBalanced ?? 3,
            PredatorPerformance ?? 4, PredatorTurbo ?? 5];
        if (keys == new PredatorShortcutKeys() && legacy.Order().SequenceEqual(Enumerable.Range(1, 5)))
        {
            keys = keys with { Eco = (uint)(0x30 + legacy[0]), Quiet = (uint)(0x30 + legacy[1]),
                Balanced = (uint)(0x30 + legacy[2]), Performance = (uint)(0x30 + legacy[3]),
                Turbo = (uint)(0x30 + legacy[4]) };
        }
        var normalized = new HotkeyConfig { PredatorKeys = keys.IsValid ? keys : new() };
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
