// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Text.Json;

namespace PreySense.Lighting.Profiles;

/// <summary>
/// Stores lighting profiles, swatches, and last-state under an explicit folder (or PreySense's default lighting folder,
/// separate from %APPDATA%\RaptorSense so the two applications never collide).
/// </summary>
public static class ProfileStore
{
    static readonly JsonSerializerOptions Json = new() { WriteIndented = true };

    public static string DefaultRoot { get; } =
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "PreySense", "lighting");

    public static string DefaultFolder { get; } = Path.Combine(DefaultRoot, "profiles");

    static string LastPath(string? rootFolder) => Path.Combine(rootFolder ?? DefaultRoot, "last.json");

    static string SwatchesPath(string? rootFolder) => Path.Combine(rootFolder ?? DefaultRoot, "swatches.json");

    /// <summary>The user's saved colours, as RRGGBB.</summary>
    public static IReadOnlyList<string> LoadSwatches(string? rootFolder = null)
    {
        var path = SwatchesPath(rootFolder);
        try { return File.Exists(path) ? JsonSerializer.Deserialize<List<string>>(File.ReadAllText(path)) ?? [] : []; }
        catch (Exception e) when (e is JsonException or IOException or UnauthorizedAccessException) { return []; }
    }

    public static void SaveSwatches(IEnumerable<string> swatches, string? rootFolder = null)
    {
        var root = rootFolder ?? DefaultRoot;
        Directory.CreateDirectory(root);
        var path = SwatchesPath(root);
        File.WriteAllText(path + ".tmp", JsonSerializer.Serialize(swatches.ToList(), Json));
        File.Move(path + ".tmp", path, overwrite: true);
    }

    public static IReadOnlyList<string> List(string? folder = null)
    {
        folder ??= DefaultFolder;
        if (!Directory.Exists(folder)) return [];
        return Directory.EnumerateFiles(folder, "*.json")
            .Select(path => Read(path)?.Name)
            .OfType<string>()
            .Where(name => name.Length > 0)
            .Order(StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    public static Profile? Load(string name, string? folder = null) => Read(PathFor(name, folder));

    public static void Save(Profile profile, string? folder = null)
    {
        if (string.IsNullOrWhiteSpace(profile.Name)) throw new ArgumentException("A profile needs a name.");
        Write(PathFor(profile.Name, folder), profile);
    }

    public static void Delete(string name, string? folder = null)
    {
        var path = PathFor(name, folder);
        if (File.Exists(path)) File.Delete(path);
    }

    /// <summary>The setup the app had when it last closed.</summary>
    public static Profile? LoadLast(string? rootFolder = null) => Read(LastPath(rootFolder));

    public static void SaveLast(Profile profile, string? rootFolder = null) => Write(LastPath(rootFolder), profile);

    static string PathFor(string name, string? folder) =>
        SafeJsonPath(name, folder ?? DefaultFolder);

    internal static string SafeJsonPath(string name, string folder)
    {
        var invalid = Path.GetInvalidFileNameChars();
        var safe = new string(name.Trim().Select(ch => Array.IndexOf(invalid, ch) >= 0 ? '_' : ch).ToArray());
        if (safe.Length == 0 || safe is "." or ".." || IsReservedWindowsDeviceName(safe))
            safe = "_" + safe;
        return Path.Combine(folder, safe + ".json");
    }

    static bool IsReservedWindowsDeviceName(string name)
    {
        int dot = name.IndexOf('.');
        ReadOnlySpan<char> stem = dot >= 0 ? name.AsSpan(0, dot) : name.AsSpan();
        return stem.Equals("CON", StringComparison.OrdinalIgnoreCase)
            || stem.Equals("PRN", StringComparison.OrdinalIgnoreCase)
            || stem.Equals("AUX", StringComparison.OrdinalIgnoreCase)
            || stem.Equals("NUL", StringComparison.OrdinalIgnoreCase)
            || (stem.Length == 4
                && (stem.StartsWith("COM", StringComparison.OrdinalIgnoreCase)
                    || stem.StartsWith("LPT", StringComparison.OrdinalIgnoreCase))
                && stem[3] is >= '1' and <= '9');
    }

    static Profile? Read(string path)
    {
        try { return File.Exists(path) ? JsonSerializer.Deserialize<Profile>(File.ReadAllText(path), Json) : null; }
        catch (Exception e) when (e is JsonException or IOException or UnauthorizedAccessException or NotSupportedException) { return null; }
    }

    static void Write(string path, Profile profile)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllText(path + ".tmp", JsonSerializer.Serialize(profile, Json));
        File.Move(path + ".tmp", path, overwrite: true);
    }
}
