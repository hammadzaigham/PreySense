//! Build-time compiler for Lucide/Vadivam icon vectors and brand/keyboard SVG emblems.
//!
//! Reads `PreySense.Frontend/Styles/LucideIcons.xaml`, `PreySense.Frontend/Assets/predator_neo_logo.svg`,
//! and static emblem paths once at compile time so `preysense-ui` performs zero runtime XML parsing.

use std::env;
use std::fs;
use std::path::PathBuf;

#[path = "src/svg_path.rs"]
mod svg_path;

use svg_path::{FillRule, PathCommand};

fn extract_lucide_icons(xaml: &str) -> Vec<(String, String)> {
    let mut icons = Vec::new();
    let mut cursor = xaml;
    let marker = "<Geometry x:Key=\"";
    let end_marker = "</Geometry>";
    while let Some(idx) = cursor.find(marker) {
        let after_marker = &cursor[idx + marker.len()..];
        let Some(quote_end) = after_marker.find('"') else {
            panic!("Unterminated x:Key attribute in LucideIcons.xaml");
        };
        let key = &after_marker[..quote_end];
        let Some(tag_end) = after_marker[quote_end..].find('>') else {
            panic!("Unterminated <Geometry> opening tag for {key}");
        };
        let body_start = &after_marker[quote_end + tag_end + 1..];
        let Some(close_idx) = body_start.find(end_marker) else {
            panic!("Missing </Geometry> closing tag for {key}");
        };
        let path_data = body_start[..close_idx].trim();
        icons.push((key.to_string(), path_data.to_string()));
        cursor = &body_start[close_idx + end_marker.len()..];
    }
    icons
}

fn extract_svg_paths_combined(svg: &str) -> String {
    let mut combined = String::new();
    let mut cursor = svg;
    while let Some(idx) = cursor.find("<path") {
        let after = &cursor[idx + 5..];
        let Some(d_idx) = after.find("d=\"") else {
            break;
        };
        let data_start = &after[d_idx + 3..];
        let Some(data_end) = data_start.find('"') else {
            panic!("Unterminated d attribute in predator_neo_logo.svg");
        };
        if !combined.is_empty() {
            combined.push(' ');
        }
        combined.push_str(data_start[..data_end].trim());
        cursor = &data_start[data_end + 1..];
    }
    if combined.is_empty() {
        panic!("No <path> elements found in predator_neo_logo.svg");
    }
    format!("F1 {combined}")
}

fn fmt_f32(v: f32) -> String {
    let clean = if v == 0.0 { 0.0 } else { v };
    format!("{clean:?}")
}

fn write_icon_def(out: &mut String, const_name: &str, key: &str, raw_path: &str) {
    let parsed = svg_path::parse_svg_path(raw_path)
        .unwrap_or_else(|e| panic!("Failed to parse SVG path for {key}: {e}"));
    if parsed.commands.is_empty() {
        panic!("SVG path for {key} produced zero commands");
    }
    let fill_rule = match parsed.fill_rule {
        FillRule::EvenOdd => "FillRule::EvenOdd",
        FillRule::NonZero => "FillRule::NonZero",
    };
    out.push_str(&format!(
        "#[allow(clippy::approx_constant)]\npub const {const_name}: IconDef = IconDef {{\n    key: {key:?},\n    fill_rule: {fill_rule},\n    commands: &[\n"
    ));
    for cmd in &parsed.commands {
        match *cmd {
            PathCommand::MoveTo(x, y) => {
                out.push_str(&format!(
                    "        PathCommand::MoveTo({}, {}),\n",
                    fmt_f32(x),
                    fmt_f32(y)
                ));
            }
            PathCommand::LineTo(x, y) => {
                out.push_str(&format!(
                    "        PathCommand::LineTo({}, {}),\n",
                    fmt_f32(x),
                    fmt_f32(y)
                ));
            }
            PathCommand::CubicTo {
                c1x,
                c1y,
                c2x,
                c2y,
                x,
                y,
            } => {
                out.push_str(&format!(
                    "        PathCommand::CubicTo {{ c1x: {}, c1y: {}, c2x: {}, c2y: {}, x: {}, y: {} }},\n",
                    fmt_f32(c1x),
                    fmt_f32(c1y),
                    fmt_f32(c2x),
                    fmt_f32(c2y),
                    fmt_f32(x),
                    fmt_f32(y),
                ));
            }
            PathCommand::Close => {
                out.push_str("        PathCommand::Close,\n");
            }
        }
    }
    out.push_str("    ],\n};\n\n");
}

fn sanitize_ident(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 4);
    for ch in key.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push('_');
        }
    }
    out
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let repo_root = manifest_dir
        .join("..")
        .join("..")
        .join("..")
        .canonicalize()
        .expect("Failed to locate PreySense repository root");

    let lucide_path = repo_root
        .join("PreySense.Frontend")
        .join("Styles")
        .join("LucideIcons.xaml");
    let neo_logo_path = repo_root
        .join("PreySense.Frontend")
        .join("Assets")
        .join("predator_neo_logo.svg");

    println!("cargo:rerun-if-changed={}", lucide_path.display());
    println!("cargo:rerun-if-changed={}", neo_logo_path.display());
    println!("cargo:rerun-if-changed=src/svg_path.rs");

    let lucide_xaml = fs::read_to_string(&lucide_path)
        .unwrap_or_else(|e| panic!("Failed to read {}: {e}", lucide_path.display()));
    let icons = extract_lucide_icons(&lucide_xaml);
    if icons.is_empty() {
        panic!("LucideIcons.xaml yielded zero icons");
    }

    let neo_svg = fs::read_to_string(&neo_logo_path)
        .unwrap_or_else(|e| panic!("Failed to read {}: {e}", neo_logo_path.display()));
    let neo_path_data = extract_svg_paths_combined(&neo_svg);

    let mut out = String::new();
    out.push_str("// @generated by preysense-ui/build.rs — zero runtime XML parsing.\n\n");

    let mut table_entries = Vec::with_capacity(icons.len());
    for (key, path_data) in &icons {
        let ident = sanitize_ident(key);
        write_icon_def(&mut out, &ident, key, path_data);
        table_entries.push((key.clone(), ident));
    }

    out.push_str("pub const LUCIDE_ICONS: &[IconDef] = &[\n");
    for (_, ident) in &table_entries {
        out.push_str(&format!("    {ident},\n"));
    }
    out.push_str("];\n\n");

    // Brand & keyboard emblem geometries matching Controls.xaml, predator_neo_logo.svg,
    // and RgbKeyboardLayout.cs.
    write_icon_def(
        &mut out,
        "BRAND_PREDATOR_LOGO",
        "Brand.PredatorLogo",
        "F1 M 0,0 L 17,41 L 45.5,71 L 63,21 L 63,124.5 L 48,139.5 L 34,172 L 34,92 L 19.5,69 L 19.5,93 L 29.5,103 L 29.5,127 L 0.5,99 Z M 133,0 L 116,41 L 87.5,71 L 70,21 L 70,124.5 L 85,139.5 L 99,172 L 99,92 L 113.5,69 L 113.5,93 L 103.5,103 L 103.5,127 L 132.5,99 Z",
    );
    write_icon_def(
        &mut out,
        "BRAND_PREDATOR_NEO_LOGO",
        "Brand.PredatorNeoLogo",
        &neo_path_data,
    );
    write_icon_def(
        &mut out,
        "KEY_MEDIA_PREV",
        "Key.MediaPrev",
        "F1 M 4,6.5 H 6.2 V 17.5 H 4 Z M 13,6.5 L 7,12 L 13,17.5 Z M 19.5,6.5 L 13.5,12 L 19.5,17.5 Z",
    );
    write_icon_def(
        &mut out,
        "KEY_MEDIA_PLAY_PAUSE",
        "Key.MediaPlayPause",
        "F1 M 4.5,6.5 L 12.2,12 L 4.5,17.5 Z M 14.5,6.5 H 16.5 V 17.5 H 14.5 Z M 18.2,6.5 H 20.2 V 17.5 H 18.2 Z",
    );
    write_icon_def(
        &mut out,
        "KEY_MEDIA_NEXT",
        "Key.MediaNext",
        "F1 M 4.5,6.5 L 10.5,12 L 4.5,17.5 Z M 11,6.5 L 17,12 L 11,17.5 Z M 17.8,6.5 H 20 V 17.5 H 17.8 Z",
    );
    write_icon_def(
        &mut out,
        "KEY_POWER",
        "Key.Power",
        "M 8.2,6.4 A 6.6,6.6 0 1 0 15.8,6.4 M 12,4.5 V 11.5",
    );
    write_icon_def(
        &mut out,
        "KEY_WINDOWS",
        "Key.Windows",
        "F1 M 4.5,4.5 H 11.2 V 11.2 H 4.5 Z M 12.8,4.5 H 19.5 V 11.2 H 12.8 Z M 4.5,12.8 H 11.2 V 19.5 H 4.5 Z M 12.8,12.8 H 19.5 V 19.5 H 12.8 Z",
    );
    write_icon_def(
        &mut out,
        "KEY_MENU",
        "Key.Menu",
        "M 5.5,5 H 18.5 V 19 H 5.5 Z M 8.5,9 H 15.5 M 8.5,12 H 15.5 M 8.5,15 H 15.5",
    );
    write_icon_def(
        &mut out,
        "KEY_COPILOT",
        "Key.Copilot",
        "F1 m711.19 265.2c-27.333 0-46.933 3.07-58.8 9.33 27.067-80.267 47.6-210.13 168-210.13 114.93 0 108.4 138.27 157.87 200.8zm107.33 112.93c-35.467 125.2-70 251.2-110.13 375.33-12.133 36.4-45.733 61.6-84 61.6h-136.27c9.3333-14 16.8-28.933 21.467-45.733 35.467-125.07 70-251.07 110.13-375.33 12.133-36.4 45.733-61.6 84-61.6h136.27c-9.3333 14-16.8 28.934-21.467 45.734m-316.13 704.8c-114.93 0-108.4-138.13-157.87-200.67h267.07c27.467 0 47.067-3.07 58.8-9.33-27.067 80.266-47.6 210-168 210m777.47-758.93h0.93c-32.667-38.266-82.267-57.866-146.67-57.866h-36.4c-34.533-2.8-65.333-26.134-76.533-58.8l-36.4-103.6c-21.463-61.737-80.263-103.74-145.73-103.74h-475.07c-175.6 0-251.2 225.07-292.27 361.33-38.267 127.07-126 341.73-24.267 462.13 46.667 55.067 116.67 57.867 183.07 57.867 34.533 2.8 65.333 26.133 76.533 58.8l36.4 103.6c21.467 61.733 80.267 103.73 145.6 103.73h475.2c175.47 0 251.07-225.07 292.27-361.33 30.8-100.8 68.133-224.93 66.267-324.8 0-50.534-11.2-100-42.933-137.33",
    );
    write_icon_def(
        &mut out,
        "MODE_OPTIMUS_GPU",
        "Mode.OptimusGpu",
        "M3 4H21V17H3ZM1 20H23M8 9H17M14 6L17 9L14 12M16 13H7M10 10L7 13L10 16",
    );

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out_dir.join("generated_icons.rs"), out).expect("Failed to write generated_icons.rs");
}
