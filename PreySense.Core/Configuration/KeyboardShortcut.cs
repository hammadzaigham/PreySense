namespace PreySense.Core.Configuration;

/// <summary>An optional standard-keyboard shortcut. Modifier flags match Win32 RegisterHotKey.</summary>
public readonly record struct KeyboardShortcut(uint Modifiers, uint VirtualKey)
{
    public bool IsValid => Modifiers is > 0 and <= 15 &&
        ((Modifiers & 11) != 0 || VirtualKey is >= 0x70 and <= 0x87) &&
        (VirtualKey is >= 0x30 and <= 0x39 or >= 0x41 and <= 0x5A or >= 0x70 and <= 0x87 or >= 0x21 and <= 0x28 or 0x2D or 0x2E or 0x20) &&
        VirtualKey != 0x7B && !(Modifiers == 8 && VirtualKey == 0x47);

    private static readonly Dictionary<string, uint> NamedKeys = new(StringComparer.OrdinalIgnoreCase)
    {
        ["PageUp"] = 0x21, ["PageDown"] = 0x22, ["End"] = 0x23, ["Home"] = 0x24,
        ["Left"] = 0x25, ["Up"] = 0x26, ["Right"] = 0x27, ["Down"] = 0x28,
        ["Insert"] = 0x2D, ["Delete"] = 0x2E, ["Space"] = 0x20
    };

    public static bool TryParse(string? value, out KeyboardShortcut shortcut)
    {
        shortcut = default;
        if (string.IsNullOrWhiteSpace(value)) return false;
        var parts = value.Split('+', StringSplitOptions.TrimEntries);
        if (parts.Length < 2 || parts.Length > 5) return false;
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
        else if (!NamedKeys.TryGetValue(key, out vk)) return false;
        var candidate = new KeyboardShortcut(modifiers, vk);
        if (!candidate.IsValid) return false;
        shortcut = candidate;
        return true;
    }

    public override string ToString()
    {
        var parts = new List<string>();
        if ((Modifiers & 2) != 0) parts.Add("Ctrl");
        if ((Modifiers & 1) != 0) parts.Add("Alt");
        if ((Modifiers & 4) != 0) parts.Add("Shift");
        if ((Modifiers & 8) != 0) parts.Add("Win");
        parts.Add(VirtualKey is >= 0x70 and <= 0x87 ? $"F{VirtualKey - 0x6F}" :
            NamedKeys.FirstOrDefault(pair => pair.Value == VirtualKey).Key ?? ((char)VirtualKey).ToString());
        return string.Join("+", parts);
    }
}
