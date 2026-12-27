//! Configuration persistence (`preysense.json` SchemaVersion 4), `lighting.json`,
//! atomic replacement, Windows DPAPI protection, 14 built-in themes + CustomTheme,
//! and single bounded `preysense.log` (20 MB -> 10 MB, no rotations).

pub mod atomic;
pub mod dpapi;
pub mod lighting_doc;
pub mod logger;
pub mod schema;
pub mod themes;
