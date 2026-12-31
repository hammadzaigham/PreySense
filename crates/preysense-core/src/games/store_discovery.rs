//! Multi-store game discovery coordinator and import deduplication identity set.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use super::launcher::is_uri_target;
use super::profile::{GameProfile, GameStorePlatform, normalize_executable_path};

/// Combined results from discovering games across independent store adapters.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GameStoreDiscoveryResult {
    pub profiles: Vec<GameProfile>,
    pub failed_stores: Vec<GameStorePlatform>,
}

pub type StoreSourceFn =
    Box<dyn Fn(Option<&AtomicBool>) -> Result<Vec<GameProfile>, String> + Send + Sync>;

/// Coordinates independent store adapters without imposing a provider order.
/// A failing store is recorded in `failed_stores` without discarding other stores' results.
pub struct GameStoreDiscovery {
    sources: Vec<(GameStorePlatform, StoreSourceFn)>,
}

impl std::fmt::Debug for GameStoreDiscovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let stores: Vec<GameStorePlatform> = self.sources.iter().map(|(s, _)| *s).collect();
        f.debug_struct("GameStoreDiscovery")
            .field("stores", &stores)
            .finish()
    }
}

pub type StoreSourceEntry = (GameStorePlatform, StoreSourceFn);

impl GameStoreDiscovery {
    pub fn new(sources: Vec<StoreSourceEntry>) -> Self {
        Self { sources }
    }

    pub fn discover(
        &self,
        store: Option<GameStorePlatform>,
        cancel: Option<&AtomicBool>,
    ) -> GameStoreDiscoveryResult {
        let selected: Vec<&(GameStorePlatform, StoreSourceFn)> = self
            .sources
            .iter()
            .filter(|(platform, _)| store.is_none_or(|s| *platform == s))
            .collect();
        if selected.is_empty() || cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return GameStoreDiscoveryResult::default();
        }
        if selected.len() == 1 {
            let (platform, discover_fn) = selected[0];
            return match discover_fn(cancel) {
                Ok(profiles) => GameStoreDiscoveryResult {
                    profiles,
                    failed_stores: Vec::new(),
                },
                Err(_) => {
                    let failed_stores = if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        Vec::new()
                    } else {
                        vec![*platform]
                    };
                    GameStoreDiscoveryResult {
                        profiles: Vec::new(),
                        failed_stores,
                    }
                }
            };
        }

        // Run independent store adapters concurrently (matching C# Task.WhenAll).
        let batches: Vec<(GameStorePlatform, Result<Vec<GameProfile>, String>)> =
            std::thread::scope(|scope| {
                let handles: Vec<_> = selected
                    .into_iter()
                    .map(|(platform, discover_fn)| {
                        let platform = *platform;
                        let handle = scope.spawn(move || {
                            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                                return Ok(Vec::new());
                            }
                            discover_fn(cancel)
                        });
                        (platform, handle)
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|(platform, h)| match h.join() {
                        Ok(res) => (platform, res),
                        Err(_) => (platform, Err("store discovery worker panicked".to_owned())),
                    })
                    .collect()
            });

        let cancelled = cancel.is_some_and(|c| c.load(Ordering::Relaxed));
        let mut profiles = Vec::new();
        let mut failed_stores = Vec::new();
        for (platform, result) in batches {
            match result {
                Ok(found) => profiles.extend(found),
                Err(_) => {
                    if !cancelled {
                        failed_stores.push(platform);
                    }
                }
            }
        }
        GameStoreDiscoveryResult {
            profiles,
            failed_stores,
        }
    }
}

/// Deduplicates imported game profiles by profile ID, store key, launch target,
/// or exact normalized executable/runtime paths.
#[derive(Debug, Clone, Default)]
pub struct GameImportIdentity {
    ids: HashSet<String>,
    store_ids: HashSet<String>,
    launch_targets: HashSet<String>,
    executable_paths: HashSet<String>,
}

impl GameImportIdentity {
    pub fn new(profiles: &[GameProfile]) -> Self {
        let mut set = Self::default();
        for profile in profiles {
            set.add(profile);
        }
        set
    }

    pub fn contains(&self, profile: &GameProfile) -> bool {
        if !profile.id.trim().is_empty() && self.ids.contains(&profile.id.to_ascii_lowercase()) {
            return true;
        }
        if let Some(store_key) = store_key(profile)
            && self.store_ids.contains(&store_key)
        {
            return true;
        }
        if let Some(target) = normalized_launch_target(profile)
            && self.launch_targets.contains(&target)
        {
            return true;
        }
        executable_paths_of(profile)
            .iter()
            .any(|p| self.executable_paths.contains(p))
    }

    pub fn add(&mut self, profile: &GameProfile) {
        if !profile.id.trim().is_empty() {
            self.ids.insert(profile.id.to_ascii_lowercase());
        }
        if let Some(key) = store_key(profile) {
            self.store_ids.insert(key);
        }
        if let Some(target) = normalized_launch_target(profile) {
            self.launch_targets.insert(target);
        }
        self.executable_paths.extend(executable_paths_of(profile));
    }
}

fn store_key(profile: &GameProfile) -> Option<String> {
    let store = profile.effective_store();
    if store == GameStorePlatform::Standalone {
        return None;
    }
    let id = profile
        .store_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            if store == GameStorePlatform::Steam {
                profile
                    .steam_app_id
                    .filter(|&id| id > 0)
                    .map(|id| id.to_string())
            } else {
                None
            }
        })?;
    Some(format!("{}:{id}", store.as_str()).to_ascii_lowercase())
}

fn normalized_launch_target(profile: &GameProfile) -> Option<String> {
    let target = profile.launch_target.as_deref()?.trim();
    if target.is_empty() {
        return None;
    }
    let norm = if is_uri_target(target) {
        target.to_string()
    } else {
        normalize_executable_path(target)
    };
    (!norm.is_empty()).then(|| norm.to_ascii_lowercase())
}

fn executable_paths_of(profile: &GameProfile) -> Vec<String> {
    let mut out = Vec::new();
    for raw in std::iter::once(profile.executable_path.as_str())
        .chain(profile.runtime_executables.iter().map(String::as_str))
    {
        if raw.trim().is_empty() {
            continue;
        }
        let norm = normalize_executable_path(raw);
        if !norm.is_empty() {
            out.push(norm.to_ascii_lowercase());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::launcher::{LaunchPrivilegeStrategy, build_launch_request, plan_launch};
    use crate::games::matcher::GameProfileMatcher;

    #[test]
    fn discovery_isolates_store_failure_and_identity_dedupes() {
        let steam_profile = GameProfile {
            id: "s1".into(),
            display_name: "Portal 2".into(),
            steam_app_id: Some(620),
            store: Some(GameStorePlatform::Steam),
            store_id: Some("620".into()),
            launch_target: Some("steam://rungameid/620".into()),
            executable_path: r"D:\Steam\steamapps\common\Portal 2\portal2.exe".into(),
            ..GameProfile::default()
        };
        let p_clone = steam_profile.clone();
        let discovery = GameStoreDiscovery::new(vec![
            (GameStorePlatform::Epic, Box::new(|_| Err("boom".into()))),
            (
                GameStorePlatform::Steam,
                Box::new(move |_| Ok(vec![p_clone.clone()])),
            ),
        ]);
        let res = discovery.discover(None, None);
        assert_eq!(res.failed_stores, vec![GameStorePlatform::Epic]);
        assert_eq!(res.profiles.len(), 1);

        let identity = GameImportIdentity::new(&res.profiles);
        let duplicate_by_legacy_steam_id = GameProfile {
            id: "other".into(),
            steam_app_id: Some(620),
            ..GameProfile::default()
        };
        assert!(identity.contains(&duplicate_by_legacy_steam_id));
    }

    #[test]
    fn discover_runs_independent_stores_concurrently_and_isolates_panics() {
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let b1 = std::sync::Arc::clone(&barrier);
        let b2 = std::sync::Arc::clone(&barrier);
        let discovery = GameStoreDiscovery::new(vec![
            (
                GameStorePlatform::Steam,
                Box::new(move |_| {
                    // Would deadlock if discovery executed sequentially.
                    b1.wait();
                    Ok(vec![GameProfile {
                        id: "steam-1".into(),
                        display_name: "Parallel Steam".into(),
                        store: Some(GameStorePlatform::Steam),
                        store_id: Some("100".into()),
                        ..GameProfile::default()
                    }])
                }),
            ),
            (
                GameStorePlatform::Epic,
                Box::new(move |_| {
                    b2.wait();
                    panic!("simulated epic store panic");
                }),
            ),
        ]);
        let res = discovery.discover(None, None);
        assert_eq!(res.profiles.len(), 1);
        assert_eq!(res.profiles[0].display_name, "Parallel Steam");
        assert_eq!(res.failed_stores, vec![GameStorePlatform::Epic]);
    }

    #[test]
    fn matcher_precedence_and_de_elevation_planner() {
        let mut p1 = GameProfile {
            id: "game-a".into(),
            display_name: "Game A".into(),
            executable_path: r"C:\Games\GameA\bin\game.exe".into(),
            install_directory: Some(r"C:\Games\GameA".into()),
            runtime_executables: vec![r"C:\Games\GameA\bin\game-shipping.exe".into()],
            ..GameProfile::default()
        };
        let p2 = GameProfile {
            id: "game-sub".into(),
            display_name: "Game Sub".into(),
            executable_path: r"C:\Games\GameA\DLC\dlc.exe".into(),
            install_directory: Some(r"C:\Games\GameA\DLC".into()),
            ..GameProfile::default()
        };
        let matcher = GameProfileMatcher::new(&[p1.clone(), p2], false);
        assert_eq!(
            matcher
                .match_executable(Some(r"c:/games/gamea/bin/game-shipping.exe"))
                .map(|p| p.id.as_str()),
            Some("game-a")
        );
        // Longest install directory prefix wins; ignored utility exe rejected.
        assert_eq!(
            matcher
                .match_executable(Some(r"C:\Games\GameA\DLC\other.exe"))
                .map(|p| p.id.as_str()),
            Some("game-sub")
        );
        assert!(
            matcher
                .match_executable(Some(r"C:\Games\GameA\unins000.exe"))
                .is_none()
        );

        // Ordinary elevated launch drops admin via Explorer Shell COM -> Shell Token.
        let req = build_launch_request(&p1, None);
        let plan = plan_launch(req, true);
        assert_eq!(
            plan.primary_strategy,
            LaunchPrivilegeStrategy::ExplorerShellCom
        );
        assert_eq!(
            plan.fallback_strategy,
            Some(LaunchPrivilegeStrategy::ExplorerShellToken)
        );

        // Explicit run_as_administrator uses ElevatedRunAs for EXEs only.
        p1.run_as_administrator = true;
        let admin_plan = plan_launch(build_launch_request(&p1, None), true);
        assert_eq!(
            admin_plan.primary_strategy,
            LaunchPrivilegeStrategy::ElevatedRunAs
        );

        // URIs strip arguments and force non-admin even if run_as_administrator=true.
        p1.launch_target = Some("steam://rungameid/620".into());
        p1.launch_arguments = Some("-console".into());
        let uri_req = build_launch_request(&p1, None);
        assert!(uri_req.arguments.is_empty());
        assert!(!uri_req.run_as_administrator);
        assert_eq!(
            plan_launch(uri_req, true).primary_strategy,
            LaunchPrivilegeStrategy::ExplorerShellCom
        );
    }
}
