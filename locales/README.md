# PreySense Localization

Single source of truth: **RESX** files in `locales/`, compiled into static Rust lookup tables by `crates/preysense-i18n/build.rs` (zero runtime XML parsing).

## Files

| File | Role |
| --- | --- |
| `Strings.resx` | Default English (`en-US`, neutral fallback) |
| `Strings.zh-CN.resx` | Simplified Chinese |
| `Strings.zh-TW.resx` | Traditional Chinese (Taiwan) |
| `Strings.hi-IN.resx` | Hindi |
| `Strings.es-ES.resx` | Spanish |
| `Strings.fr-FR.resx` | French |
| `Strings.tr-TR.resx` | Turkish |

## Adding or Updating a String

1. Add the semantic key and English value to `Strings.resx`.
2. Add the exact same key to all 6 other `.resx` files with proper translations (keep technical abbreviations such as `CPU`, `GPU`, `RPM`, `Optimus`, `PL1`, `PL2` intact).
3. Reference it in Rust via `preysense_i18n::StringKey` (`get`, `get_str`, `format_key`).
4. Verify key parity and XML entity decoding:

```powershell
cargo test -p preysense-i18n --locked
```

`crates/preysense-i18n/build.rs` fails the build if any locale is missing a key or contains malformed XML.

## Do Not

- Hardcode user-facing English strings in views.
- Translate hardware commands, ACPI/WMI identifiers, log tags, diagnostics reports, or file/protocol constants.
- Mix locale-sensitive decimal formatting into telemetry values (number formatting stays stable across locales).
