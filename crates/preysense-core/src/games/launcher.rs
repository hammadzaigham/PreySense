//! Safe game launch request normalization and de-elevation policy planner.
//!
//! Ordinary game launches drop unnecessary administrator privileges whenever
//! the caller process is elevated, delegating via Explorer's medium-integrity
//! shell COM (`IShellDispatch2`) or duplicated shell token (`CreateProcessWithTokenW`).
//! `runas` elevation is used ONLY when a profile explicitly requests
//! `run_as_administrator` on a non-URI, non-`.url` target.

use std::path::Path;

use super::metadata::get_working_directory;
use super::profile::GameProfile;

const APPS_FOLDER_PREFIX: &str = "shell:AppsFolder";

/// Normalized launch request derived from a `GameProfile`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameLaunchRequest {
    pub target: String,
    pub arguments: String,
    pub working_directory: Option<String>,
    pub run_as_administrator: bool,
    pub is_uri_or_shortcut: bool,
}

/// Execution strategy selected by the de-elevation launch policy planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LaunchPrivilegeStrategy {
    /// Process is not elevated; standard `ShellExecute` runs at medium integrity.
    DirectMediumIntegrity,
    /// `shell:AppsFolder\<AUMID>` activation via `IApplicationActivationManager`
    /// with Explorer Shell COM fallback.
    AppsFolderActivation,
    /// Elevated caller launching a non-admin game/URI/shortcut via Explorer Shell COM.
    ExplorerShellCom,
    /// Elevated caller fallback for direct `.exe` targets via Explorer's duplicated
    /// medium-integrity primary token (`CreateProcessWithTokenW`).
    ExplorerShellToken,
    /// Explicit user-requested elevation (`runas` verb) on a non-URI, non-`.url` target.
    ElevatedRunAs,
}

/// Planned launch strategy and ordered fallback chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameLaunchPlan {
    pub request: GameLaunchRequest,
    pub apps_folder_aumid: Option<String>,
    pub primary_strategy: LaunchPrivilegeStrategy,
    pub fallback_strategy: Option<LaunchPrivilegeStrategy>,
}

/// Outcome of executing a `GameLaunchPlan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameLaunchResult {
    pub success: bool,
    pub was_cancelled: bool,
    pub error_message: Option<String>,
    pub process_id: Option<u32>,
}

/// Platform seam executing a planned launch strategy.
pub trait GameProcessLauncher: Send {
    fn is_current_process_elevated(&self) -> bool;
    fn execute_strategy(
        &mut self,
        strategy: LaunchPrivilegeStrategy,
        request: &GameLaunchRequest,
        apps_folder_aumid: Option<&str>,
    ) -> GameLaunchResult;
}

/// Resolves target, sanitized arguments (stripped for URIs and `.url` shortcuts),
/// working directory, and effective elevation flag.
pub fn build_launch_request(
    profile: &GameProfile,
    run_as_admin_override: Option<bool>,
) -> GameLaunchRequest {
    let target = profile
        .launch_target
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| profile.executable_path.trim())
        .to_string();

    let is_uri_or_shortcut = is_uri_target(&target) || is_internet_shortcut_target(&target);
    let arguments = if is_uri_or_shortcut {
        String::new()
    } else {
        profile
            .launch_arguments
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };

    let working_directory = profile
        .working_directory
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            if !is_uri_or_shortcut && !target.is_empty() {
                get_working_directory(&target)
            } else {
                profile
                    .install_directory
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            }
        });

    let run_as_administrator =
        !is_uri_or_shortcut && run_as_admin_override.unwrap_or(profile.run_as_administrator);

    GameLaunchRequest {
        target,
        arguments,
        working_directory,
        run_as_administrator,
        is_uri_or_shortcut,
    }
}

/// True for `steam://`, `shell:AppsFolder\...`, or any non-`file:` absolute URI scheme.
pub fn is_uri_target(target: &str) -> bool {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("steam://"))
        || is_apps_folder_target(Some(trimmed))
    {
        return true;
    }
    // Check RFC 3986 scheme prefix, excluding Windows drive letters (1 ASCII char) and `file:`.
    let Some(colon) = trimmed.find(':') else {
        return false;
    };
    if colon <= 1 {
        return false;
    }
    let scheme = &trimmed[..colon];
    let valid_scheme = scheme.bytes().enumerate().all(|(i, b)| {
        b.is_ascii_alphabetic()
            || (i > 0 && (b.is_ascii_digit() || b == b'+' || b == b'-' || b == b'.'))
    });
    valid_scheme && !scheme.eq_ignore_ascii_case("file")
}

/// True when `target` is a `shell:AppsFolder\<AUMID>` launch URI.
pub fn is_apps_folder_target(target: Option<&str>) -> bool {
    target.and_then(try_extract_apps_folder_aumid).is_some()
}

/// Extracts `<AUMID>` from `shell:AppsFolder\<AUMID>` (accepting `\` or `/`).
pub fn try_extract_apps_folder_aumid(target: &str) -> Option<String> {
    let trimmed = target.trim();
    if trimmed
        .get(..APPS_FOLDER_PREFIX.len())
        .is_none_or(|p| !p.eq_ignore_ascii_case(APPS_FOLDER_PREFIX))
    {
        return None;
    }
    let sep = *trimmed.as_bytes().get(APPS_FOLDER_PREFIX.len())?;
    if sep != b'\\' && sep != b'/' {
        return None;
    }
    let candidate = trimmed[APPS_FOLDER_PREFIX.len() + 1..].trim();
    if candidate.is_empty() {
        None
    } else {
        Some(candidate.to_string())
    }
}

/// True for `.url` Internet shortcut files.
pub fn is_internet_shortcut_target(target: &str) -> bool {
    let trimmed = target.trim();
    trimmed
        .len()
        .checked_sub(4)
        .and_then(|start| trimmed.get(start..))
        .is_some_and(|s| s.eq_ignore_ascii_case(".url"))
}

/// Computes the exact privilege/de-elevation strategy plan for a launch request.
pub fn plan_launch(request: GameLaunchRequest, current_process_elevated: bool) -> GameLaunchPlan {
    if let Some(aumid) = try_extract_apps_folder_aumid(&request.target) {
        let fallback = if current_process_elevated {
            LaunchPrivilegeStrategy::ExplorerShellCom
        } else {
            LaunchPrivilegeStrategy::DirectMediumIntegrity
        };
        return GameLaunchPlan {
            request,
            apps_folder_aumid: Some(aumid),
            primary_strategy: LaunchPrivilegeStrategy::AppsFolderActivation,
            fallback_strategy: Some(fallback),
        };
    }

    if request.run_as_administrator {
        return GameLaunchPlan {
            request,
            apps_folder_aumid: None,
            primary_strategy: LaunchPrivilegeStrategy::ElevatedRunAs,
            fallback_strategy: None,
        };
    }

    if !current_process_elevated {
        return GameLaunchPlan {
            request,
            apps_folder_aumid: None,
            primary_strategy: LaunchPrivilegeStrategy::DirectMediumIntegrity,
            fallback_strategy: None,
        };
    }

    // Elevated caller: ALWAYS drop admin privileges for ordinary game launches.
    let is_direct_exe = !request.is_uri_or_shortcut
        && request
            .target
            .len()
            .checked_sub(4)
            .and_then(|start| request.target.get(start..))
            .is_some_and(|s| s.eq_ignore_ascii_case(".exe"));
    let fallback_strategy = if is_direct_exe {
        Some(LaunchPrivilegeStrategy::ExplorerShellToken)
    } else {
        None
    };

    GameLaunchPlan {
        request,
        apps_folder_aumid: None,
        primary_strategy: LaunchPrivilegeStrategy::ExplorerShellCom,
        fallback_strategy,
    }
}

/// Launches game profiles according to `plan_launch` using a `GameProcessLauncher`.
#[derive(Debug)]
pub struct GameLauncher<L: GameProcessLauncher> {
    backend: L,
    verify_target_exists: bool,
}

impl<L: GameProcessLauncher> GameLauncher<L> {
    pub fn new(backend: L) -> Self {
        Self {
            backend,
            verify_target_exists: true,
        }
    }

    pub fn with_target_existence_check(mut self, verify: bool) -> Self {
        self.verify_target_exists = verify;
        self
    }

    pub fn backend(&self) -> &L {
        &self.backend
    }

    pub fn launch(
        &mut self,
        profile: &GameProfile,
        run_as_admin_override: Option<bool>,
    ) -> GameLaunchResult {
        let request = build_launch_request(profile, run_as_admin_override);
        if request.target.is_empty() {
            return GameLaunchResult {
                success: false,
                was_cancelled: false,
                error_message: Some("No launch target or executable path is configured.".into()),
                process_id: None,
            };
        }

        let is_lnk = request
            .target
            .len()
            .checked_sub(4)
            .and_then(|start| request.target.get(start..))
            .is_some_and(|s| s.eq_ignore_ascii_case(".lnk"));
        if self.verify_target_exists
            && !request.is_uri_or_shortcut
            && !is_lnk
            && !Path::new(&request.target).exists()
        {
            return GameLaunchResult {
                success: false,
                was_cancelled: false,
                error_message: Some("Game executable was not found.".into()),
                process_id: None,
            };
        }

        let plan = plan_launch(request, self.backend.is_current_process_elevated());
        let first = self.backend.execute_strategy(
            plan.primary_strategy,
            &plan.request,
            plan.apps_folder_aumid.as_deref(),
        );
        if first.success || first.was_cancelled {
            return first;
        }
        if let Some(fallback) = plan.fallback_strategy {
            let second = self.backend.execute_strategy(
                fallback,
                &plan.request,
                plan.apps_folder_aumid.as_deref(),
            );
            if second.success || second.was_cancelled {
                return second;
            }
            return GameLaunchResult {
                success: false,
                was_cancelled: false,
                error_message: second.error_message.or_else(|| {
                    Some(
                        "Failed to launch game without elevation (Explorer shell unavailable)."
                            .into(),
                    )
                }),
                process_id: None,
            };
        }
        first
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct UnexpectedLaunch;

    impl GameProcessLauncher for UnexpectedLaunch {
        fn is_current_process_elevated(&self) -> bool {
            panic!("missing targets must fail before planning a launch")
        }

        fn execute_strategy(
            &mut self,
            _: LaunchPrivilegeStrategy,
            _: &GameLaunchRequest,
            _: Option<&str>,
        ) -> GameLaunchResult {
            panic!("missing targets must never be launched")
        }
    }

    #[test]
    fn missing_executable_error_omits_target_path() {
        // An existing file cannot contain a child, even on a developer's machine.
        let missing = std::env::current_exe()
            .unwrap()
            .join("Private Games")
            .join("game.exe");
        let profile = GameProfile {
            executable_path: missing.to_string_lossy().into_owned(),
            ..GameProfile::default()
        };
        let result = GameLauncher::new(UnexpectedLaunch).launch(&profile, None);
        assert!(!result.success);
        assert_eq!(
            result.error_message.as_deref(),
            Some("Game executable was not found.")
        );
    }
}
