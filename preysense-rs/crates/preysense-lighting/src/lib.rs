//! Transport-agnostic lighting engine (128-cell frames), effects & collections,
//! animations, physical layouts, demand-driven WASAPI loopback audio spectrum,
//! DXGI Desktop Duplication Screen Mirror, and device transports.

pub mod audio;
pub mod effects;
pub mod engine;
pub mod layouts;
pub mod profiles;
pub mod screen_mirror;
pub mod transports;
