namespace PreySense.Core.Configuration;

/// <summary>One optional standard-keyboard overlay shortcut. Modifier flags match Win32 RegisterHotKey.</summary>
public readonly record struct KeyboardShortcut(uint Modifiers, uint VirtualKey)
{
    public static bool TryParse(string? value, out KeyboardShortcut shortcut)
    {
        shortcut = default;
        if (string.IsNullOrWhiteSpace(value)) return false;
        var parts = value.Split('+', StringSplitOptions.TrimEntries);
        if (parts.Length < 2 || parts.Length > 4) return false;
        uint modifiers = 0;
        foreach (var part in parts[..^1])
        {
            uint flag = part.ToUpperInvariant() switch { "ALT" => 1, "CTRL" => 2, "SHIFT" => 4, _ => 0 };
            if (flag == 0 || (modifiers & flag) != 0) return false;
            modifiers |= flag;
        }
        if ((modifiers & 3) == 0) return false;
        string key = parts[^1].ToUpperInvariant();
        uint vk;
        if (key.Length == 1 && (key[0] is >= 'A' and <= 'Z' or >= '0' and <= '9'))
            vk = key[0];
        else if (key.StartsWith('F') && int.TryParse(key.AsSpan(1), out int function) && function is >= 1 and <= 12)
            vk = (uint)(0x6F + function);
        else return false;
        shortcut = new(modifiers, vk);
        return true;
    }

    public override string ToString()
    {
        var parts = new List<string>();
        if ((Modifiers & 2) != 0) parts.Add("Ctrl");
        if ((Modifiers & 1) != 0) parts.Add("Alt");
        if ((Modifiers & 4) != 0) parts.Add("Shift");
        parts.Add(VirtualKey >= 0x70 ? $"F{VirtualKey - 0x6F}" : ((char)VirtualKey).ToString());
        return string.Join("+", parts);
    }
}
