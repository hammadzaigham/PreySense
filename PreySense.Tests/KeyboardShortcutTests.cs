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
    public void ValidShortcutRoundTrips(string input, string canonical, uint modifiers, uint key)
    {
        Assert.IsTrue(KeyboardShortcut.TryParse(input, out var shortcut));
        Assert.AreEqual(modifiers, shortcut.Modifiers);
        Assert.AreEqual(key, shortcut.VirtualKey);
        Assert.AreEqual(canonical, shortcut.ToString());
        var restored = JsonSerializer.Deserialize<GeneralConfig>(JsonSerializer.Serialize(new GeneralConfig { OverlayHotkey = canonical }))!;
        Assert.AreEqual(canonical, restored.OverlayHotkey);
    }

    [TestMethod]
    [DataRow("")]
    [DataRow("O")]
    [DataRow("Shift+O")]
    [DataRow("Ctrl+Ctrl+O")]
    [DataRow("Ctrl+Alt+")]
    [DataRow("Win+G")]
    [DataRow("Ctrl+F13")]
    public void InvalidOrUnmodifiedShortcutsAreRejected(string input) =>
        Assert.IsFalse(KeyboardShortcut.TryParse(input, out _));
}
