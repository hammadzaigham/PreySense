//! Executable metadata, `.lnk` shortcut resolution seams, and working-directory helpers.
//!
//! Platform wiring hooks for `preysense-platform`:
//! - `ShortcutResolver`: COM `IShellLinkW` + `IPersistFile`
//! - `ExecutableMetadataReader`: `GetFileVersionInfoW` + `PrivateExtractIconsW` / `ExtractIconExW`

use std::path::Path;

use super::profile::file_stem_any_sep;

/// Extracted display and version metadata for a game executable.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GameExecutableMetadata {
    pub display_name: String,
    pub working_directory: Option<String>,
    pub product_name: Option<String>,
    pub file_description: Option<String>,
    pub company_name: Option<String>,
}

/// Resolved target metadata from a Windows `.lnk` shortcut file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutTargetInfo {
    pub target_path: String,
    pub working_directory: Option<String>,
    pub arguments: Option<String>,
    pub description: Option<String>,
    pub icon_location: Option<String>,
    pub icon_index: i32,
}

/// Platform seam for resolving Windows `.lnk` shortcuts via `IShellLinkW`.
pub trait ShortcutResolver: Send + Sync {
    fn resolve_shortcut(&self, shortcut_path: &str) -> Option<ShortcutTargetInfo>;
}

/// Platform seam for reading `FileVersionInfo` strings and extracting executable icons.
pub trait ExecutableMetadataReader: Send + Sync {
    fn read_version_strings(
        &self,
        executable_path: &str,
    ) -> Option<(Option<String>, Option<String>, Option<String>)>;
    fn extract_icon_bytes(&self, executable_path: &str, desired_size: u32) -> Option<Vec<u8>>;
}

/// Returns the parent directory of an executable path, or `None` if unavailable.
pub fn get_working_directory(executable_path: &str) -> Option<String> {
    let trimmed = executable_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let sep = trimmed.rfind(['\\', '/'])?;
    if sep == 0 {
        return Some(trimmed[..1].to_string());
    }
    // Preserve drive root `C:\` instead of returning `C:`.
    if sep == 2 && trimmed.as_bytes().get(1) == Some(&b':') {
        return Some(trimmed[..3].to_string());
    }
    Some(trimmed[..sep].to_string())
}

/// Returns `true` for generic OS, engine, runtime, or publisher strings that should
/// not override a meaningful executable stem or game folder name during discovery.
pub fn is_generic_pe_display_name(name: &str, company_name: Option<&str>) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }
    // Strip trademark/registered symbols and normalize whitespace for matching.
    let norm: String = trimmed
        .chars()
        .filter(|&c| !matches!(c, '®' | '™' | '©'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    if matches!(
        norm.as_str(),
        "microsoft windows operating system"
            | "windows operating system"
            | "unreal engine"
            | "unreal engine 4"
            | "unreal engine 5"
            | "unity"
            | "unity player"
            | "godot engine"
            | "game"
            | "launcher"
            | "bootstrapper"
            | "application"
            | "setup"
            | "installer"
            | "updater"
    ) {
        return true;
    }
    if let Some(company) = company_name {
        let comp_norm: String = company
            .chars()
            .filter(|&c| !matches!(c, '®' | '™' | '©'))
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        if !comp_norm.is_empty() && norm == comp_norm {
            return true;
        }
    }
    false
}

/// Resolves display name and working directory using optional platform shortcut/version seams.
/// Precedence: non-generic `ProductName` -> non-generic `FileDescription` -> shortcut description -> filename stem.
pub fn extract_metadata(
    executable_path: &str,
    shortcut_resolver: Option<&dyn ShortcutResolver>,
    metadata_reader: Option<&dyn ExecutableMetadataReader>,
) -> GameExecutableMetadata {
    let trimmed = executable_path.trim();
    if trimmed.is_empty() {
        return GameExecutableMetadata::default();
    }

    let mut resolved_path = trimmed.to_string();
    let mut working_dir_override = None;
    let mut shortcut_description = None;

    if is_lnk_path(trimmed)
        && let Some(shortcut) = shortcut_resolver.and_then(|r| r.resolve_shortcut(trimmed))
        && !shortcut.target_path.trim().is_empty()
    {
        resolved_path = shortcut.target_path.trim().to_string();
        working_dir_override = clean_opt(shortcut.working_directory);
        shortcut_description = clean_opt(shortcut.description);
    }

    let working_directory = working_dir_override.or_else(|| get_working_directory(&resolved_path));
    let fallback_name = {
        let stem = file_stem_any_sep(trimmed);
        if stem.is_empty() {
            Path::new(&resolved_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            stem.to_string()
        }
    };

    if let Some((product, description, company)) =
        metadata_reader.and_then(|r| r.read_version_strings(&resolved_path))
    {
        let product = clean_opt(product);
        let description = clean_opt(description);
        let company = clean_opt(company);
        let display_name = product
            .clone()
            .filter(|p| !is_generic_pe_display_name(p, company.as_deref()))
            .or_else(|| {
                description
                    .clone()
                    .filter(|d| !is_generic_pe_display_name(d, company.as_deref()))
            })
            .or(shortcut_description)
            .unwrap_or(fallback_name);
        return GameExecutableMetadata {
            display_name,
            working_directory,
            product_name: product,
            file_description: description,
            company_name: company,
        };
    }

    GameExecutableMetadata {
        display_name: shortcut_description.unwrap_or(fallback_name),
        working_directory,
        product_name: None,
        file_description: None,
        company_name: None,
    }
}

/// Convenience helper returning just the resolved display name.
pub fn extract_display_name(executable_path: &str) -> String {
    extract_metadata(executable_path, None, None).display_name
}

fn is_lnk_path(path: &str) -> bool {
    path.len()
        .checked_sub(4)
        .and_then(|start| path.get(start..))
        .is_some_and(|s| s.eq_ignore_ascii_case(".lnk"))
}

fn clean_opt(value: Option<String>) -> Option<String> {
    value.and_then(|v| {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockMeta {
        product: Option<&'static str>,
        desc: Option<&'static str>,
        company: Option<&'static str>,
    }

    impl ExecutableMetadataReader for MockMeta {
        fn read_version_strings(
            &self,
            _path: &str,
        ) -> Option<(Option<String>, Option<String>, Option<String>)> {
            Some((
                self.product.map(str::to_owned),
                self.desc.map(str::to_owned),
                self.company.map(str::to_owned),
            ))
        }

        fn extract_icon_bytes(&self, _path: &str, _size: u32) -> Option<Vec<u8>> {
            None
        }
    }

    #[test]
    fn rejects_generic_pe_names_and_preserves_real_titles() {
        let os_meta = MockMeta {
            product: Some("Microsoft® Windows® Operating System"),
            desc: Some("Windows Operating System"),
            company: Some("Microsoft Corporation"),
        };
        assert_eq!(
            extract_metadata(r"C:\Games\SpaceQuest\SpaceQuest.exe", None, Some(&os_meta))
                .display_name,
            "SpaceQuest"
        );

        let engine_meta = MockMeta {
            product: Some("Unreal Engine 5"),
            desc: Some("Cyber Realms"),
            company: Some("Studio X"),
        };
        assert_eq!(
            extract_metadata(r"C:\Games\CR\CR.exe", None, Some(&engine_meta)).display_name,
            "Cyber Realms"
        );

        let company_meta = MockMeta {
            product: Some("Example Studios"),
            desc: None,
            company: Some("Example Studios"),
        };
        assert_eq!(
            extract_metadata(r"C:\Games\Odyssey\Odyssey.exe", None, Some(&company_meta))
                .display_name,
            "Odyssey"
        );

        let real_meta = MockMeta {
            product: Some("Portal 2"),
            desc: Some("Portal 2"),
            company: Some("Valve"),
        };
        assert_eq!(
            extract_metadata(r"C:\Games\P2\portal2.exe", None, Some(&real_meta)).display_name,
            "Portal 2"
        );
    }
}
