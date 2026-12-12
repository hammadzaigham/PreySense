using System.Text.Json;
using PreySense.Core.Configuration;

namespace PreySense.Tests;

[TestClass]
public sealed class KeyboardShortcutTests
{
    [TestMethod]
    [DataRow("ctrl+alt+o", "Ctrl+Alt+O", 3u, 79u)]
    [DataRow("Alt + Ctrl + Shift + F5", "Ctrl+Alt+Shift+F5", 7u, 0x74u)]
    [DataRow("Ctrl+1", "Ctrl+1", 2u, 49u)]
    [DataRow("Win+Ctrl+K", "Win+Ctrl+K", 10u, 75u)]
    [DataRow("Shift+F5", "Shift+F5", 4u, 0x74u)]
    [DataRow("Ctrl+Num3", "Ctrl+Num3", 2u, 0x63u)]
    [DataRow("Alt+Left", "Alt+Left", 1u, 0x25u)]
    [DataRow("Ctrl+F24", "Ctrl+F24", 2u, 0x87u)]
    public void ValidShortcutRoundTrips(string input, string canonical, uint modifiers, uint key)
    {
        Assert.IsTrue(KeyboardShortcut.TryParse(input, out var shortcut));
        Assert.AreEqual(modifiers, shortcut.Modifiers);
        Assert.AreEqual(key, shortcut.VirtualKey);
        Assert.AreEqual(canonical, shortcut.ToString());
        var restored = JsonSerializer.Deserialize<GeneralConfig>(JsonSerializer.Serialize(new GeneralConfig { Hotkeys = new HotkeyConfig { Overlay = canonical } }))!;
        Assert.AreEqual(canonical, restored.Hotkeys.Overlay);
    }

    [TestMethod]
    [DataRow("")]
    [DataRow("O")]
    [DataRow("Shift+O")]
    [DataRow("Ctrl+Ctrl+O")]
    [DataRow("Ctrl+Alt+")]
    [DataRow("Win+G")]
    [DataRow("Ctrl+F12")]
    [DataRow("Ctrl+F25")]
    public void InvalidOrUnmodifiedShortcutsAreRejected(string input) =>
        Assert.IsFalse(KeyboardShortcut.TryParse(input, out _));
    [TestMethod]
    public void AllActionsPersistIndependentlyAndDuplicateBindingsAreNormalized()
    {
        var config = new HotkeyConfig();
        int i = 1;
        foreach (var action in Enum.GetValues<HotkeyAction>())
            config = config.With(action, $"Ctrl+{i++}");
        var restored = JsonSerializer.Deserialize<GeneralConfig>(JsonSerializer.Serialize(new GeneralConfig
        {
            Hotkeys = config, ModeKeyBehavior = ModeKeyBehavior.ToggleTurbo
        }))!;
        Assert.AreEqual(config, restored.Hotkeys);
        Assert.AreEqual(ModeKeyBehavior.ToggleTurbo, restored.ModeKeyBehavior);
        Assert.AreEqual(config, config.Normalize());
        Assert.IsTrue(KeyboardShortcut.TryParse("ctrl+1", out var duplicate));
        Assert.IsTrue(config.HasConflict(HotkeyAction.Overlay, duplicate));
        Assert.IsNull(config.With(HotkeyAction.Overlay, "ctrl+1").Normalize().Overlay);
        Assert.IsNull(config.With(HotkeyAction.Overlay, "bad").Normalize().Overlay);
        Assert.AreEqual("Ctrl+1", config.With(HotkeyAction.Overlay, null).Dashboard);
    }

    [TestMethod]
    [DataRow(6)]
    [DataRow(0)]
    [DataRow(1)]
    [DataRow(4)]
    public void TurboToggleRestoresPreviousMode(int initial)
    {
        byte? previous = null;
        byte[] available = [6, 0, 1, 4, 5];
        Assert.AreEqual((byte)5, PreySense.Mode.ProfileManager.ResolveModeKeyTarget((byte)initial, available, ModeKeyBehavior.ToggleTurbo, ref previous));
        Assert.AreEqual((byte)initial, previous);
        Assert.AreEqual((byte)initial, PreySense.Mode.ProfileManager.ResolveModeKeyTarget(5, available, ModeKeyBehavior.ToggleTurbo, ref previous));
        Assert.IsNull(previous);
    }

    [TestMethod]
    [DataRow(0)]
    [DataRow(1)]
    [DataRow(5)]
    [DataRow(6)]
    public void PerformanceToggleRestoresPreviousMode(int initial)
    {
        byte? previous = null;
        byte[] available = [6, 0, 1, 4, 5];
        Assert.AreEqual((byte)4, PreySense.Mode.ProfileManager.ResolveModeKeyTarget((byte)initial, available, ModeKeyBehavior.TogglePerformance, ref previous));
        Assert.AreEqual((byte)initial, previous);
        Assert.AreEqual((byte)initial, PreySense.Mode.ProfileManager.ResolveModeKeyTarget(4, available, ModeKeyBehavior.TogglePerformance, ref previous));
        Assert.IsNull(previous);
        Assert.AreEqual((byte)1, PreySense.Mode.ProfileManager.ResolveModeKeyTarget(1, [0, 1], ModeKeyBehavior.TogglePerformance, ref previous));
    }

    [TestMethod]
    [DataRow(HotkeyAction.Eco, '1')]
    [DataRow(HotkeyAction.Quiet, '2')]
    [DataRow(HotkeyAction.Balanced, '3')]
    [DataRow(HotkeyAction.Performance, '4')]
    [DataRow(HotkeyAction.Turbo, '5')]
    [DataRow(HotkeyAction.Overlay, 'R')]
    [DataRow(HotkeyAction.Games, 'G')]
    public void EachDefaultPredatorChordCanBeReassignedAndPersisted(HotkeyAction action, char defaultKey)
    {
        var defaults = new HotkeyConfig();
        Assert.AreEqual<HotkeyAction?>(action, defaults.PredatorKeys.FindAction(defaultKey));
        var edited = defaults with { PredatorKeys = defaults.PredatorKeys.Reassign(action, 'X') };
        var saved = JsonSerializer.Deserialize<HotkeyConfig>(JsonSerializer.Serialize(edited));
        Assert.AreEqual<HotkeyAction?>(action, saved!.PredatorKeys.FindAction('X'));
        Assert.IsNull(saved.PredatorKeys.FindAction(defaultKey));
    }

    [TestMethod]
    public void PredatorMappingSwapsPersistsAndNormalizes()
    {
        var defaults = new HotkeyConfig();
        var keys = defaults.PredatorKeys.Reassign(HotkeyAction.Games, 0x7B)
            .Reassign(HotkeyAction.Quiet, 0x7B)
            .Reassign(HotkeyAction.Performance, 'R')
            .Reassign(HotkeyAction.Overlay, 0x61);
        var changed = defaults with { PredatorKeys = keys };
        Assert.AreEqual<HotkeyAction?>(HotkeyAction.Quiet, keys.FindAction(0x7B));
        Assert.AreEqual<HotkeyAction?>(HotkeyAction.Games, keys.FindAction('2'));
        Assert.AreEqual<HotkeyAction?>(HotkeyAction.Performance, keys.FindAction('R'));
        Assert.AreEqual<HotkeyAction?>(HotkeyAction.Eco, keys.FindAction('1'));
        Assert.AreEqual<HotkeyAction?>(HotkeyAction.Overlay, keys.FindAction(0x61));
        Assert.AreEqual(changed, changed.Normalize());
        Assert.AreEqual(changed, JsonSerializer.Deserialize<HotkeyConfig>(JsonSerializer.Serialize(changed)));
        Assert.AreEqual(defaults, JsonSerializer.Deserialize<HotkeyConfig>("{}"));
        Assert.ThrowsExactly<ArgumentOutOfRangeException>(() => keys.Reassign(HotkeyAction.Dashboard, 'Q'));
    }

    [TestMethod]
    public void PublishedHotkeyConfigurationMigratesItsNumberSwapAndKeepsGlobalShortcuts()
    {
        var old = JsonSerializer.Deserialize<HotkeyConfig>("""
            { "PredatorEco": 2, "PredatorQuiet": 1, "PredatorBalanced": 3,
              "PredatorPerformance": 4, "PredatorTurbo": 5, "Overlay": "ctrl+alt+o" }
            """)!;
        var migrated = old.Normalize();
        Assert.AreEqual<HotkeyAction?>(HotkeyAction.Quiet, migrated.PredatorKeys.FindAction('1'));
        Assert.AreEqual<HotkeyAction?>(HotkeyAction.Quiet, migrated.PredatorKeys.FindAction(0x61));
        Assert.AreEqual<HotkeyAction?>(HotkeyAction.Eco, migrated.PredatorKeys.FindAction('2'));
        Assert.AreEqual<HotkeyAction?>(HotkeyAction.Games, migrated.PredatorKeys.FindAction('G'));
        Assert.AreEqual("Ctrl+Alt+O", migrated.Overlay);
        Assert.DoesNotContain("PredatorEco", JsonSerializer.Serialize(migrated));
        Assert.AreEqual(migrated, migrated.Normalize());
        Assert.AreEqual(new HotkeyConfig(), (new HotkeyConfig { PredatorEco = 2 }).Normalize());
    }

    [TestMethod]
    public void ModeKeyRespectsAvailabilityAndCycleDefault()
    {
        byte? previous = 4;
        Assert.AreEqual((byte)1, PreySense.Mode.ProfileManager.ResolveModeKeyTarget(5, [0, 1, 5], ModeKeyBehavior.ToggleTurbo, ref previous));
        Assert.AreEqual((byte)1, PreySense.Mode.ProfileManager.ResolveModeKeyTarget(1, [0, 1], ModeKeyBehavior.ToggleTurbo, ref previous));
        previous = 0;
        Assert.AreEqual((byte)0, PreySense.Mode.ProfileManager.ResolveModeKeyTarget(5, [0, 1], ModeKeyBehavior.ToggleTurbo, ref previous));
        Assert.AreEqual((byte)4, PreySense.Mode.ProfileManager.ResolveModeKeyTarget(1, [6, 0, 1, 4, 5], ModeKeyBehavior.Cycle, ref previous));
    }
}
