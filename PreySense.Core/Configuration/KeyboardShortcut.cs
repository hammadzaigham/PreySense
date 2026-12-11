namespace PreySense.Core.Configuration;

/// <summary>Modifier flags match Win32 RegisterHotKey. Key names are invariant physical-key legends.</summary>
public readonly record struct KeyboardShortcut(uint Modifiers, uint VirtualKey)
{
    private static readonly IReadOnlyDictionary<string, uint> NamedKeys = new Dictionary<string, uint>(StringComparer.OrdinalIgnoreCase)
    {
        ["Backspace"] = 0x08, ["Tab"] = 0x09, ["Enter"] = 0x0D, ["Esc"] = 0x1B, ["Space"] = 0x20,
        ["PageUp"] = 0x21, ["PageDown"] = 0x22, ["End"] = 0x23, ["Home"] = 0x24,
        ["Left"] = 0x25, ["Up"] = 0x26, ["Right"] = 0x27, ["Down"] = 0x28,
        ["Insert"] = 0x2D, ["Delete"] = 0x2E, ["Pause"] = 0x13,
        ["NumMultiply"] = 0x6A, ["NumAdd"] = 0x6B, ["NumSubtract"] = 0x6D,
        ["NumDecimal"] = 0x6E, ["NumDivide"] = 0x6F,
        ["Semicolon"] = 0xBA, ["Equals"] = 0xBB, ["Comma"] = 0xBC, ["Minus"] = 0xBD,
        ["Period"] = 0xBE, ["Slash"] = 0xBF, ["Grave"] = 0xC0,
        ["LeftBracket"] = 0xDB, ["Backslash"] = 0xDC, ["RightBracket"] = 0xDD, ["Quote"] = 0xDE,
        ["CapsLock"] = 0x14, ["PrintScreen"] = 0x2C, ["Menu"] = 0x5D,
        ["NumLock"] = 0x90, ["ScrollLock"] = 0x91, ["Oem102"] = 0xE2,
        ["BrowserBack"] = 0xA6, ["BrowserForward"] = 0xA7, ["BrowserRefresh"] = 0xA8,
        ["BrowserStop"] = 0xA9, ["BrowserSearch"] = 0xAA, ["BrowserFavorites"] = 0xAB,
        ["BrowserHome"] = 0xAC, ["Mute"] = 0xAD, ["VolumeDown"] = 0xAE, ["VolumeUp"] = 0xAF,
        ["MediaNext"] = 0xB0, ["MediaPrevious"] = 0xB1, ["MediaStop"] = 0xB2, ["MediaPlayPause"] = 0xB3,
        ["LaunchMail"] = 0xB4, ["LaunchMedia"] = 0xB5, ["LaunchApp1"] = 0xB6, ["LaunchApp2"] = 0xB7
    };

    private static readonly IReadOnlyDictionary<uint, string> NamesByKey =
        NamedKeys.ToDictionary(pair => pair.Value, pair => pair.Key);

    // Shift alone may be used with function/navigation keys, but not ordinary typing.
    private bool IsTextKey => VirtualKey is >= 0x30 and <= 0x39 or >= 0x41 and <= 0x5A
        or >= 0x60 and <= 0x6F or >= 0xBA and <= 0xC0 or >= 0xDB and <= 0xDE or 0xE2 or 0x20 or 0x08 or 0x09 or 0x0D;

    public bool IsValid => Modifiers is > 0 and <= 15 &&
        (!IsTextKey || (Modifiers & 11) != 0) && IsSupportedKey(VirtualKey) &&
        VirtualKey != 0x7B && // Windows reserves F12 for debuggers.
        !(Modifiers == 8 && VirtualKey == 0x47); // Preserve Xbox Game Bar.

    public static bool TryParse(string? value, out KeyboardShortcut shortcut)
    {
        shortcut = default;
        if (string.IsNullOrWhiteSpace(value)) return false;
        var parts = value.Split('+', StringSplitOptions.TrimEntries);
        if (parts.Length is < 2 or > 5) return false;
        uint modifiers = 0;
        foreach (var part in parts[..^1])
        {
            uint flag = part.ToUpperInvariant() switch { "ALT" => 1, "CTRL" => 2, "SHIFT" => 4, "WIN" => 8, _ => 0 };
            if (flag == 0 || (modifiers & flag) != 0) return false;
            modifiers |= flag;
        }
        string key = parts[^1].ToUpperInvariant();
        uint vk;
        if (key.Length == 1 && (key[0] is >= 'A' and <= 'Z' or >= '0' and <= '9'))
            vk = key[0];
        else if (key.StartsWith('F') && int.TryParse(key.AsSpan(1), out int function) && function is >= 1 and <= 24)
            vk = (uint)(0x6F + function);
        else if (key.Length == 4 && key.StartsWith("NUM", StringComparison.Ordinal) && key[3] is >= '0' and <= '9')
            vk = (uint)(0x60 + key[3] - '0');
        else if (!NamedKeys.TryGetValue(key, out vk)) return false;
        var candidate = new KeyboardShortcut(modifiers, vk);
        if (!candidate.IsValid) return false;
        shortcut = candidate;
        return true;
    }

    public static bool IsSupportedKey(uint vk) =>
        vk is >= 0x30 and <= 0x39 or >= 0x41 and <= 0x5A or >= 0x60 and <= 0x69 or >= 0x70 and <= 0x87 ||
        NamesByKey.ContainsKey(vk);

    public static string? KeyName(uint vk)
    {
        if (vk is >= 0x30 and <= 0x39 or >= 0x41 and <= 0x5A) return ((char)vk).ToString();
        if (vk is >= 0x60 and <= 0x69) return $"Num{vk - 0x60}";
        if (vk is >= 0x70 and <= 0x87) return $"F{vk - 0x6F}";
        return NamesByKey.GetValueOrDefault(vk);
    }

    public override string ToString()
    {
        var parts = new List<string>();
        if ((Modifiers & 8) != 0) parts.Add("Win");
        if ((Modifiers & 2) != 0) parts.Add("Ctrl");
        if ((Modifiers & 1) != 0) parts.Add("Alt");
        if ((Modifiers & 4) != 0) parts.Add("Shift");
        parts.Add(KeyName(VirtualKey) ?? string.Empty);
        return string.Join("+", parts);
    }
}
