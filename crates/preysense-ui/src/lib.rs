//! Focused retained-mode native Win32 + Direct2D 1.1 + DirectWrite UI toolkit
//! matching `DESIGN.md`, with dirty invalidation, software-capable D2D baseline,
//! qualified iGPU acceleration only, DWM Glass/corners/shadows, Per-Monitor V2 DPI,
//! native text editing/IME/TSF, UI Automation providers, and virtualized grids.

pub mod controls;
pub mod dpi;
pub mod icons;
pub mod layout;
pub mod motion;
pub mod renderer;
pub mod svg_path;
pub mod theme;
pub mod uia;
pub mod window;
