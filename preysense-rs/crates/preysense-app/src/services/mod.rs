//! Production application services bridging `preysense-app` state and views to
//! native Windows APIs (`WinHTTP`, `schtasks.exe`, `SetWinEventHook`),
//! `SchemaVersion = 5` `ConfigurationStore`, and the deterministic hardware simulator.

pub mod config_sync;
pub mod game_launch_watcher;
pub mod http_client;
pub mod simulator;
pub mod startup_service;
