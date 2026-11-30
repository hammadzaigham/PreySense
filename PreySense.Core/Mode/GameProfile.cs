using System.Text.Json.Serialization;

namespace PreySense.Mode;

/// <summary>A game selects an existing operating-mode profile, including its saved tuning and fans.</summary>
public sealed class GameProfile
{
    public string ExecutablePath { get; set; } = "";
    public string DisplayName { get; set; } = "";
    public byte PowerMode { get; set; } = 5;
    public bool Enabled { get; set; } = true;
    public bool ApplyCpuLimits { get; set; }
    public int? CpuPl1Watts { get; set; }
    public int? CpuPl2Watts { get; set; }
    public int? TauSeconds { get; set; }
    public bool ApplyGpuLimits { get; set; }
    public int? GpuPowerCapWatts { get; set; }
    public bool ApplyCpuBoost { get; set; }
    public int? CpuBoostMode { get; set; }
    public string Id { get; set; } = Guid.NewGuid().ToString("D");
    public List<string> RuntimeExecutables { get; set; } = new();
    public string? LaunchTarget { get; set; }
    public string? LaunchArguments { get; set; }
    public string? WorkingDirectory { get; set; }
    public bool RunAsAdministrator { get; set; }
    public int? SteamAppId { get; set; }
    public string? InstallDirectory { get; set; }
    public string? CustomArtworkPath { get; set; }
    public string? CachedArtworkPath { get; set; }
    public bool ApplyFanSettings { get; set; }
    public byte FanMode { get; set; }
    public int ManualCpuFanPercent { get; set; }
    public int ManualGpuFanPercent { get; set; }

    public GameProfile Copy()
    {
        var copy = (GameProfile)MemberwiseClone();
        copy.RuntimeExecutables = RuntimeExecutables != null ? new List<string>(RuntimeExecutables) : new List<string>();
        return copy;
    }
    [JsonIgnore] public string ExeName => Path.GetFileName(ExecutablePath);
    [JsonIgnore] public string ModeTitle => ProfileManager.ModeToProfileName(PowerMode);
}

public static class GameProfileStore
{
    public static string NormalizeExecutablePath(string path)
    {
        try { return Path.GetFullPath(path.Trim()).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar); }
        catch { return ""; }
    }

    /// <summary>Use the selected executable's full path, never another executable with the same name.</summary>
    public static GameProfile? FindMatchingProfile(string? executablePath, IReadOnlyList<GameProfile> profiles)
    {
        if (string.IsNullOrWhiteSpace(executablePath)) return null;
        string path = NormalizeExecutablePath(executablePath);
        if (path.Length == 0) return null;
        return profiles.FirstOrDefault(profile => profile.Enabled && ProfileManager.IsSupportedMode(profile.PowerMode)
            && !string.IsNullOrWhiteSpace(profile.ExecutablePath)
            && string.Equals(NormalizeExecutablePath(profile.ExecutablePath), path, StringComparison.OrdinalIgnoreCase));
    }
}
