using PreySense.Core.Configuration;

namespace PreySense.Rgb;

public enum LightingEditorKind
{
    Generic,
    FourZoneKeyboard,
    PerKeyKeyboard,
    LightBar,
    CoverLogo,
    ModeKey
}

public sealed record LightingLedInfo(int Index, string Name);
public sealed record LightingDirectionInfo(int Value, string Name)
{
    public override string ToString() => Name;
}
public sealed record LightingModeInfo(int Value, string Name, bool SupportsSpeed = false,
    bool SupportsColor = true, bool SupportsRandomColors = false, int SpeedMinimum = 1, int SpeedMaximum = 9,
    uint DirectionFlags = 0, int DefaultDirection = 0)
{
    private readonly bool? _supportsColorFields;
    private readonly bool? _supportsColorWheel;

    public bool SupportsColorFields
    {
        get => _supportsColorFields ?? (SupportsColor
            && !ModeKeyLighting.IsFollowMode(Value)
            && !Name.Equals("Neon", StringComparison.OrdinalIgnoreCase));
        init => _supportsColorFields = value;
    }

    public bool SupportsColorWheel
    {
        get => _supportsColorWheel ?? (SupportsColorFields
            && (Name.Equals("Static", StringComparison.OrdinalIgnoreCase)
                || Name.Equals("Breathing", StringComparison.OrdinalIgnoreCase)));
        init => _supportsColorWheel = value;
    }
    // OEM service/USB metadata uses the OpenRGB direction capability bits and values.
    public IReadOnlyList<LightingDirectionInfo> Directions => DirectionsForFlags(DirectionFlags);
    public bool SupportsDirection => Directions.Count > 0;
    public static IReadOnlyList<LightingDirectionInfo> DirectionsForFlags(uint flags)
    {
        var values = new List<LightingDirectionInfo>();
        if ((flags & 2) != 0) { values.Add(new(0, "Left")); values.Add(new(1, "Right")); }
        if ((flags & 4) != 0) { values.Add(new(2, "Up")); values.Add(new(3, "Down")); }
        if ((flags & 8) != 0) { values.Add(new(4, "Horizontal")); values.Add(new(5, "Vertical")); }
        return values;
    }
    public int ResolveDirection(int? selected) => selected is int value && Directions.Any(d => d.Value == value)
        ? value : Directions.Any(d => d.Value == DefaultDirection) ? DefaultDirection : Directions.FirstOrDefault()?.Value ?? DefaultDirection;
    public static int NativeSpeed(int percent, int minimum, int maximum) => maximum > minimum
        ? minimum + (int)Math.Round((maximum - (double)minimum) * Math.Clamp(percent, 0, 100) / 100) : minimum;
    public int NativeSpeed(int percent) => NativeSpeed(percent, SpeedMinimum, SpeedMaximum);
    public int SpeedPercent(int level) => SpeedMaximum > SpeedMinimum
        ? (int)Math.Round((Math.Clamp(level, SpeedMinimum, SpeedMaximum) - (double)SpeedMinimum) * 100 / (SpeedMaximum - SpeedMinimum)) : 0;
    public override string ToString() => Name;
}
public sealed record LightingDeviceInfo(string Id, string Name, string Kind,
    IReadOnlyList<LightingLedInfo> Leds, IReadOnlyList<LightingModeInfo> Modes,
    string Details)
{
    private readonly LightingEditorKind? _editorKind;
    private readonly bool? _isCoverLogo;
    private readonly bool? _isModeKey;

    public bool IsBaseLogo =>
        (Kind.Equals("Logo", StringComparison.OrdinalIgnoreCase)
         || Name.Contains("logo", StringComparison.OrdinalIgnoreCase))
        && (Name.Contains("base", StringComparison.OrdinalIgnoreCase)
            || Name.Contains("palmrest", StringComparison.OrdinalIgnoreCase));

    public bool IsCoverLogo
    {
        get => _isCoverLogo ?? ((Kind.Equals("Logo", StringComparison.OrdinalIgnoreCase)
            || Name.Contains("logo", StringComparison.OrdinalIgnoreCase))
            && !IsBaseLogo);
        init => _isCoverLogo = value;
    }

    public bool IsModeKey
    {
        get => _isModeKey ?? Kind.Equals("Hotkey", StringComparison.OrdinalIgnoreCase);
        init => _isModeKey = value;
    }

    public LightingEditorKind EditorKind
    {
        get => _editorKind ?? (IsModeKey ? LightingEditorKind.ModeKey
            : (IsCoverLogo || IsBaseLogo) ? LightingEditorKind.CoverLogo
            : HasNamedKeys ? LightingEditorKind.PerKeyKeyboard
            : Kind.Equals("Keyboard", StringComparison.OrdinalIgnoreCase) && Leds.Count is 3 or 4 ? LightingEditorKind.FourZoneKeyboard
            : IsLightBar ? LightingEditorKind.LightBar
            : LightingEditorKind.Generic);
        init => _editorKind = value;
    }
    /// <summary>Choose one editor for each physical laptop target in deterministic role order while retaining transport IDs.</summary>
    public static IReadOnlyList<LightingDeviceInfo> UniqueTargets(IEnumerable<LightingDeviceInfo> devices) => devices
        .GroupBy(PhysicalTarget, StringComparer.OrdinalIgnoreCase)
        .Select(group => group.OrderByDescending(device => device.HasNamedKeys)
            .ThenByDescending(device => device.IsLightBar
                ? device.Modes.Count(mode => mode.Value >= 0 && !mode.Name.Equals("Static", StringComparison.OrdinalIgnoreCase)) : 0)
            .ThenBy(device => device.Id.StartsWith("usb:", StringComparison.Ordinal) ? 0
                : device.Id.StartsWith("acer-hid-", StringComparison.Ordinal) ? 1
                : device.Id.StartsWith("acer-ec-", StringComparison.Ordinal) ? 2 : 3)
            .ThenByDescending(device => device.Id.EndsWith("-65", StringComparison.OrdinalIgnoreCase))
            .ThenByDescending(device => device.Modes.Count).ThenBy(device => device.Id, StringComparer.Ordinal).First())
        .OrderBy(TargetDisplayOrder)
        .ThenBy(device => device.Id, StringComparer.Ordinal)
        .ToArray();

    private static int TargetDisplayOrder(LightingDeviceInfo device)
    {
        if (device.Kind.Equals("Keyboard", StringComparison.OrdinalIgnoreCase)) return 0;
        if (device.IsCoverLogo) return 1;
        if (device.IsBaseLogo) return 2;
        if (device.IsLightBar) return 3;
        if (device.IsModeKey) return 4;
        return 5;
    }

    private static readonly string[] LightBarSides = ["front", "left", "right", "rear"];
    private static readonly string[] DynamicBarSides = ["Front", "Left", "Right"];

    private static string PhysicalTarget(LightingDeviceInfo device)
    {
        if (device.Kind.Equals("Keyboard", StringComparison.OrdinalIgnoreCase)) return "keyboard";
        if (ContainsIgnoreCaseAndSeparators(device.Name, "turbokey") || ContainsIgnoreCaseAndSeparators(device.Name, "modekey")) return "turbo-key";
        if (device.IsLightBar)
        {
            foreach (string side in LightBarSides)
                if (device.Name.Contains(side, StringComparison.OrdinalIgnoreCase)) return "bar-" + side;
            return "bar";
        }
        if (device.Name.Contains("logo", StringComparison.OrdinalIgnoreCase))
            return device.Name.Contains("base", StringComparison.OrdinalIgnoreCase) ? "logo-base" : "logo-cover";
        // An unknown device is not proof of a duplicate physical target.
        return device.Id;
    }
    public bool HasNamedKeys => Kind.Equals("Keyboard", StringComparison.OrdinalIgnoreCase)
        && Leds.Count(led => led.Name.Length == 1 && char.IsLetter(led.Name[0])) >= 20;

    /// <summary>True when the physical keyboard includes a dedicated numpad block.</summary>
    public bool HasNumpad => !HasNamedKeys || Leds.Any(static led => IsNumpadKeyName(led.Name));

    private static readonly string[] TenkeylessModelPrefixes =
        ["PT314", "PT14", "PH14", "PHN14", "ANV14", "SFX14", "CN314"];

    public static bool IsNumpadKeyName(string? name)
    {
        if (string.IsNullOrWhiteSpace(name)) return false;
        string compact = name.Replace(" ", "", StringComparison.Ordinal).ToUpperInvariant();
        return compact is "NUMLOCK" or "NUMLK" or "NUMENT" or "NUMENTER"
            || compact.StartsWith("NUM/", StringComparison.Ordinal)
            || compact.StartsWith("NUM*", StringComparison.Ordinal)
            || compact.StartsWith("NUM-", StringComparison.Ordinal)
            || compact.StartsWith("NUM+", StringComparison.Ordinal)
            || compact.StartsWith("NUM.", StringComparison.Ordinal)
            || compact.StartsWith("NUMBERPAD", StringComparison.Ordinal)
            || (compact.StartsWith("NUM", StringComparison.Ordinal) && compact.Length == 4 && char.IsDigit(compact[3]));
    }

    public static bool IsTenkeylessModel(string? model)
    {
        if (string.IsNullOrWhiteSpace(model)) return false;
        foreach (string prefix in TenkeylessModelPrefixes)
        {
            int idx = model.IndexOf(prefix, StringComparison.OrdinalIgnoreCase);
            if (idx >= 0 && (idx + prefix.Length == model.Length || !char.IsAsciiLetterOrDigit(model[idx + prefix.Length])))
                return true;
        }
        return false;
    }
    public bool IsLightBar => ContainsIgnoreCaseAndSeparators(Kind, "lightbar")
        || ContainsIgnoreCaseAndSeparators(Name, "lightbar")
        || ContainsIgnoreCaseAndSeparators(Name, "dynamicbar");
    /// <summary>Stable localization resource key for UI (not a hardware identifier).</summary>
    public string DisplayName => Kind.Equals("Keyboard", StringComparison.OrdinalIgnoreCase)
        ? "Keyboard"
        : IsLightBar ? DynamicBarName()
        : IsBaseLogo ? "Base_Logo"
        : IsCoverLogo ? "Cover_Logo"
        : Kind.Equals("Hotkey", StringComparison.OrdinalIgnoreCase)
            && (Name.Contains("Mode Key", StringComparison.OrdinalIgnoreCase) || Name.Contains("Turbo Key", StringComparison.OrdinalIgnoreCase))
                ? "Turbo_Key" : Name;

    private string DynamicBarName()
    {
        // Preserve side labels when a controller exposes several bars.
        foreach (string side in DynamicBarSides)
            if (Name.StartsWith(side, StringComparison.OrdinalIgnoreCase)) return $"Dynamic_Bar_{side}";
        return "Dynamic_Bar";
    }

    private static bool ContainsIgnoreCaseAndSeparators(string source, string targetLowerAscii)
    {
        if (string.IsNullOrEmpty(source)) return false;
        for (int start = 0; start < source.Length; start++)
        {
            if (source[start] is ' ' or '-') continue;
            int match = 0;
            for (int i = start; i < source.Length && match < targetLowerAscii.Length; i++)
            {
                char c = source[i];
                if (c is ' ' or '-') continue;
                if (char.ToLowerInvariant(c) != targetLowerAscii[match]) break;
                match++;
            }
            if (match == targetLowerAscii.Length) return true;
        }
        return false;
    }

    public IReadOnlyList<LightingModeInfo> GetEditorModes()
    {
        bool individualStatic = Modes.Any(mode => mode.Value == -1)
            && (HasNamedKeys || IsLightBar);
        var modes = Modes.Any(mode => ModeKeyLighting.IsFollowMode(mode.Value))
            ? Modes : Modes.Concat([new LightingModeInfo(ModeKeyLighting.FollowOperatingMode, "Mode")]).ToArray();
        if (!individualStatic) return modes;
        // Keep transport IDs unchanged. The individual-color writer is the Static editor,
        // so a second uniform hardware Static entry would be redundant.
        return modes.Where(mode => mode.Value == -1 || !mode.Name.Equals("Static", StringComparison.OrdinalIgnoreCase))
            .Select(mode => mode.Value == -1 ? mode with { Name = "Static" } : mode).ToArray();
    }

    public override string ToString() => DisplayName;
}

public interface IExtendedLightingHardware
{
    /// <param name="refresh">
    /// Ignored. Acer lighting targets are hardwired; discovery runs once at startup
    /// and later calls return the cached device list.
    /// </param>
    IReadOnlyList<LightingDeviceInfo> DiscoverLightingDevices(bool refresh = false);
    void ApplyLightingDevice(string deviceId, DeviceLightingConfig settings);
}
