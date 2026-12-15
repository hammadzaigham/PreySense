# PR 04: `ProfileStore` Atomic Writes, Injectable Root & Windows Filename Sanitization

- **Target upstream baseline:** `aaronparayil/RaptorSense@5fa59de`
- **Files touched:**
  - `src/RaptorSense.Core/Profiles/ProfileStore.cs`
  - `src/RaptorSense.Core/Profiles/AnimationStore.cs`
  - `src/RaptorSense.Core/Profiles/Profile.cs`
  - `src/RaptorSense.Core/Profiles/SharedAnimations.cs`

## Issues Found in `5fa59de`

1. **Non-atomic writes in `ProfileStore` (`ProfileStore.cs:29,78`):**
   `AnimationStore.Save` writes to `path + ".tmp"` and atomically moves via `File.Move(path + ".tmp", path, overwrite: true)`. However, `ProfileStore.Write` and `ProfileStore.SaveSwatches` still call `File.WriteAllText(path, ...)` directly, risking truncated `last.json` / `swatches.json` / profile JSON on power loss or crash.
2. **Hardcoded `%APPDATA%\RaptorSense` root (`ProfileStore.cs:10-18`):**
   `ProfileStore.Root`, `Folder`, `LastPath`, and `SwatchesPath` are static globals with no `folder` override, and `Profile.ApplyTo` (`Profile.cs:79`) calls `AnimationStore.Load(Animation)` with `folder: null`. Embedders (or multi-tenant test suites) cannot redirect profile storage cleanly without modifying `%APPDATA%\RaptorSense`.
3. **Windows reserved device names in `PathFor` (`ProfileStore.cs:62`, `AnimationStore.cs:104`):**
   Sanitizing only `Path.GetInvalidFileNameChars()` allows `"."`, `".."`, or Windows device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`) to form `CON.json`, which fails or accesses Win32 console devices in legacy file APIs.
4. **Undisposed `MemoryStream` in `SharedAnimations.GetTextAsync` (`SharedAnimations.cs:116`):**
   `var buffer = new MemoryStream();` lacks `using`.

## Proposed Fixes

1. Extract shared `AtomicWriteText(string path, string content)` using `path + ".tmp"` + `File.Move(..., overwrite: true)` (with `using var buffer = new MemoryStream()` in `SharedAnimations.GetTextAsync`).
2. Add optional `string? root = null` overloads to `ProfileStore` (defaulting to `DefaultRoot` for full backwards compatibility) and optional `string? animationsFolder = null` to `Profile.ApplyTo(EffectEngine engine, string? animationsFolder = null)`.
3. Guard Windows reserved names and dot-only stems in `SanitizeFileStem(string name)`:
   ```csharp
   static readonly HashSet<string> ReservedWindowsNames = new(StringComparer.OrdinalIgnoreCase)
   {
       "CON", "PRN", "AUX", "NUL",
       "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
       "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
   };

   static string SafeStem(string name)
   {
       var invalid = Path.GetInvalidFileNameChars();
       var safe = new string(name.Trim().Select(ch => invalid.Contains(ch) ? '_' : ch).ToArray()).TrimEnd('.');
       if (safe.Length == 0 || ReservedWindowsNames.Contains(safe)) safe = "_" + safe;
       return safe;
   }
   ```
