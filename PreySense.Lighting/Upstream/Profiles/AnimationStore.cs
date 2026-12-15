// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Text.Json;

namespace PreySense.Lighting.Profiles;

/// <summary>
/// Key animations stored as individual JSON files under an explicit folder (or PreySense's default animations folder).
/// Supports importing and exporting RaptorSense-compatible JSON animations.
/// </summary>
public static class AnimationStore
{
    static readonly JsonSerializerOptions Json = new() { WriteIndented = true };

    public static string DefaultFolder { get; } = Path.Combine(ProfileStore.DefaultRoot, "animations");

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

    public static KeyAnimation? Load(string name, string? folder = null) => Read(PathFor(name, folder));

    public static bool Exists(string name, string? folder = null) => File.Exists(PathFor(name, folder));

    public static void Save(KeyAnimation animation, string? folder = null)
    {
        if (string.IsNullOrWhiteSpace(animation.Name)) throw new ArgumentException("An animation needs a name.");
        var path = PathFor(animation.Name, folder);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        // Write a temporary file first, so a crash mid-save never leaves half an animation behind.
        File.WriteAllText(path + ".tmp", JsonSerializer.Serialize(animation, Json));
        File.Move(path + ".tmp", path, overwrite: true);
    }

    public static void Delete(string name, string? folder = null)
    {
        var path = PathFor(name, folder);
        if (File.Exists(path)) File.Delete(path);
    }

    /// <summary><paramref name="stem"/> if no animation has that name yet, otherwise "stem 2", "stem 3" and so on.</summary>
    public static string UniqueName(string stem, string? folder = null)
    {
        stem = stem.Trim();
        if (!Exists(stem, folder)) return stem;
        for (int i = 2; ; i++)
        {
            if (!Exists($"{stem} {i}", folder)) return $"{stem} {i}";
        }
    }

    /// <summary>Writes one animation to a file to share. Only colours and times go in it.</summary>
    public static void Export(KeyAnimation animation, string path)
    {
        var dir = Path.GetDirectoryName(path);
        if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
        File.WriteAllText(path, JsonSerializer.Serialize(animation.Cleaned(), Json));
    }

    /// <summary>
    /// Adds a shared animation JSON file (PreySense or RaptorSense format). It is read as data and cleaned, and never
    /// replaces an animation that is already here: a clashing name gets a number. Throws <see cref="InvalidDataException"/>
    /// if the file is missing, too large, or invalid.
    /// </summary>
    public static KeyAnimation Import(string path, string? folder = null)
    {
        var file = new FileInfo(path);
        if (!file.Exists) throw new InvalidDataException("That file isn't there any more.");
        if (file.Length > MaxImportBytes) throw new InvalidDataException("That file is too big to be a lighting animation.");
        return ImportText(File.ReadAllText(path), Path.GetFileNameWithoutExtension(path), folder);
    }

    /// <summary>
    /// <see cref="Import"/> for an animation's JSON text. <paramref name="fallbackName"/> names it if the text doesn't.
    /// </summary>
    public static KeyAnimation ImportText(string json, string fallbackName, string? folder = null)
    {
        KeyAnimation? animation;
        try { animation = JsonSerializer.Deserialize<KeyAnimation>(json, Json); }
        catch (Exception e) when (e is JsonException or NotSupportedException) { animation = null; }
        if (animation?.Frames is not { Count: > 0 } || animation.Frames.All(f => f is null))
            throw new InvalidDataException("That file isn't a valid lighting animation.");

        var name = CleanName(animation.Name);
        if (name.Length == 0) name = CleanName(fallbackName);
        if (name.Length == 0) name = "Animation";
        var cleaned = animation.Cleaned() with { Name = UniqueName(name, folder) };
        Save(cleaned, folder);
        return cleaned;
    }

    /// <summary>The largest file <see cref="Import"/> reads. 500 full frames come to well under 2 MB.</summary>
    public const long MaxImportBytes = 5 * 1024 * 1024;

    const int MaxNameLength = 60;

    static string CleanName(string? name)
    {
        var clean = new string((name ?? "").Where(ch => !char.IsControl(ch)).ToArray()).Trim();
        return clean.Length > MaxNameLength ? clean[..MaxNameLength].Trim() : clean;
    }

    static string PathFor(string name, string? folder)
    {
        var invalid = Path.GetInvalidFileNameChars();
        var safe = new string(name.Trim().Select(ch => invalid.Contains(ch) ? '_' : ch).ToArray());
        return Path.Combine(folder ?? DefaultFolder, safe + ".json");
    }

    static KeyAnimation? Read(string path)
    {
        try { return File.Exists(path) ? JsonSerializer.Deserialize<KeyAnimation>(File.ReadAllText(path), Json) : null; }
        catch (Exception e) when (e is JsonException or IOException or UnauthorizedAccessException or NotSupportedException) { return null; }
    }
}
