//! Production application services bridging `preysense-app` state and views to
//! native Windows APIs (`WinHTTP`, `schtasks.exe`, `SetWinEventHook`, CCD display,
//! battery sleep guard/config, GOG registry/game launching), `SchemaVersion = 5`
//! `ConfigurationStore`, and the deterministic hardware simulator.

pub mod acer_model;
pub mod agent_tools;
pub mod app_logger;
pub mod artwork_http;
pub mod battery_platform;
pub mod boot_logo;
pub mod built_in_keyboard_watcher;
pub mod cli_runner;
pub mod config_sync;
pub mod display_platform;
pub mod dtt_apat;
pub mod factory_limits;
pub mod fan_window_telemetry;
pub mod game_launch_watcher;
pub mod game_metadata_win32;
pub mod game_platform;
pub mod gpu_worker;
pub mod hardware_owner;
pub mod hid_arrival_watcher;
pub mod hid_mode_key_loop;
pub mod hotkey_host;
pub mod http_client;
pub mod keyboard_activity;
pub mod latest_background_worker;
pub mod lighting_host;
pub mod os_probe_worker;
pub mod overlay_bridge;
pub mod popup_glass_backdrop;
pub mod shortcut_win32;
pub mod simulator;
pub mod startup_service;
pub mod system_events;
pub mod turbo_key_watcher;
pub mod window_surface_diagnostics;
pub mod window_system_shadow;
pub mod xbox_package_lookup;
