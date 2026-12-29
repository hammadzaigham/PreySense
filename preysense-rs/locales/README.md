# PreySense localization

Single source of truth: **RESX** files in this folder, served by `LocalizationService` with live language switching.

## Files

| File | Role |
| --- | --- |
| `Strings.resx` | Default English (neutral / `en-US`) |
| `Strings.zh-CN.resx` | Simplified Chinese |
| `Strings.zh-TW.resx` | Traditional Chinese (Taiwan), 繁體中文（台灣） |
| `Strings.hi-IN.resx` | Hindi |
| `Strings.es-ES.resx` | Spanish |
| `Strings.fr-FR.resx` | French |
| `Strings.tr-TR.resx` | Turkish |
| `Strings.Designer.cs` | **Auto-generated** strongly typed accessors + `ResourceManager` |

## Usage

**XAML** (live refresh when the language changes):

```xml
xmlns:loc="clr-namespace:PreySense.Frontend.Services"
...
<TextBlock Text="{loc:Translate Fans}" />
<Window Title="{loc:Translate AppTitle_Settings}" />
```

**C#**:

```csharp
LocalizationService.Get("Fans");
LocalizationService.Format("Reading_0", LocalizationService.Get("Eco"));
LocalizationService.WindowTitle("Lighting"); // "PreySense • …"
```

Dropdown item sources that go through `TranslateConverter` should store **resource keys** (for example `Efficient_Enabled`), not English sentences.

## Adding or updating a string

1. Add the key and English value to `Strings.resx`.
2. Add the same key to every culture file with a proper translation (leave English only when intentionally untranslated, e.g. `Optimus`).
3. Build the Frontend project (or run `dotnet run --project tools/localization/GenerateDesigner -- PreySense.Frontend/Localization`) so `Strings.Designer.cs` regenerates.
4. Reference the key from XAML or C# as above.
5. Prefer parameterized strings (`Hello_0` → `Hello {0}`) instead of concatenating translated fragments.
6. Run `dotnet test PreySense.Tests --filter FullyQualifiedName~LocalizationTests`.

Use [ResX Resource Manager](https://marketplace.visualstudio.com/items?itemName=TomEnglert.ResXManager) or any standard RESX editor for bulk translation work.

## Language switching

`LocalizationService.SetLanguage` updates `CurrentUICulture` (not `CurrentCulture`, so telemetry number formatting stays stable), raises binding refresh on `LocalizationService.Instance`, refreshes combo item templates, and notifies subscribers via `LanguageChanged`. The preference is stored in `General.Language`.

Check translated labels in the selected and expanded states of dropdowns and in the narrowest supported layout for dialogs and settings rows. See [the localization layout inventory](../../docs/localization-truncation-inventory.md).

## Do not

- Hardcode user-facing English in XAML or ViewModels (detection test enforces this with an explicit allowlist).
- Reintroduce English-as-key dictionaries or visual-tree translation rewriters.
- Translate hardware commands, ACPI/WMI identifiers, log tags, file/protocol constants, or overlay abbreviations.
