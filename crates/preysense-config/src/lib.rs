//! Configuration persistence (`preysense.json` sparse SchemaVersion 5 with full
//! SchemaVersion 4 import, untouched v4 backup, and v4 rollback export),
//! lazy `lighting.json`, atomic replacement, Windows DPAPI protection,
//! 14 built-in themes + `CustomTheme`, and single bounded `preysense.log`
//! (20 MB -> 10 MB, no rotations).

pub mod atomic;
pub mod dpapi;
pub mod json_schema;
pub mod lighting_doc;
pub mod logger;
pub mod schema;
pub mod themes;
