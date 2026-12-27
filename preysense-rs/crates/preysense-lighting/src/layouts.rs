// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later
//
// KeyMap cell coordinates are derived from the verified key map in TrueSense
// (https://github.com/Order52/truesense, MIT License, Copyright (c) 2026 The TrueSense contributors).

//! Physical keyboard layout geometry, scan-code mappings, N-zone projections,
//! OEM USB key bridge, and zero-dependency JSON loader for embedded OEM layouts.

use std::collections::HashMap;
use std::sync::OnceLock;

use preysense_contracts::lighting::LightingRgb;

/// Number of addressable lighting cells in a canonical keyboard frame.
pub const FRAME_CELL_COUNT: usize = 128;

/// A key and the lighting cell under it. Row 0 is the bottom row (Ctrl, Space), row 5 the F-key row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub cell: usize,
    pub label: &'static str,
    pub confirmed: bool,
}

impl Key {
    pub const fn new(cell: usize, label: &'static str) -> Self {
        Self {
            cell,
            label,
            confirmed: true,
        }
    }

    pub const fn column(self) -> usize {
        self.cell / KeyMap::ROWS
    }

    pub const fn row(self) -> usize {
        self.cell % KeyMap::ROWS
    }
}

/// Cell layout of the Predator Helios 16 PH16-71 keyboard (Chicony 04F2:0117): cell = column * 6 + row.
#[derive(Debug)]
pub struct KeyMap;

impl KeyMap {
    pub const COLUMNS: usize = 22;
    pub const ROWS: usize = 6;

    pub const KEYS: &'static [Key] = &[
        Key::new(0, "Ctrl"),
        Key::new(1, "Shift"),
        Key::new(2, "Caps"),
        Key::new(3, "Tab"),
        Key::new(4, "`"),
        Key::new(5, "Esc"),
        Key::new(6, "Fn"),
        Key::new(10, "1"),
        Key::new(11, "F1"),
        Key::new(12, "Win"),
        Key::new(13, "\\"),
        Key::new(15, "Q"),
        Key::new(16, "2"),
        Key::new(17, "F2"),
        Key::new(18, "Alt"),
        Key::new(19, "Z"),
        Key::new(20, "A"),
        Key::new(21, "W"),
        Key::new(22, "3"),
        Key::new(23, "F3"),
        Key::new(24, "Space"),
        Key::new(25, "X"),
        Key::new(26, "S"),
        Key::new(27, "E"),
        Key::new(28, "4"),
        Key::new(29, "F4"),
        Key::new(31, "C"),
        Key::new(32, "D"),
        Key::new(33, "R"),
        Key::new(34, "5"),
        Key::new(35, "F5"),
        Key::new(37, "V"),
        Key::new(38, "F"),
        Key::new(39, "T"),
        Key::new(40, "6"),
        Key::new(41, "F6"),
        Key::new(43, "B"),
        Key::new(44, "G"),
        Key::new(45, "Y"),
        Key::new(46, "7"),
        Key::new(47, "F7"),
        Key::new(49, "N"),
        Key::new(50, "H"),
        Key::new(51, "U"),
        Key::new(52, "8"),
        Key::new(53, "F8"),
        Key::new(55, "M"),
        Key::new(56, "J"),
        Key::new(57, "I"),
        Key::new(58, "9"),
        Key::new(59, "F9"),
        Key::new(60, "AltGr"),
        Key::new(61, ","),
        Key::new(62, "K"),
        Key::new(63, "O"),
        Key::new(64, "0"),
        Key::new(65, "F10"),
        Key::new(67, "."),
        Key::new(68, "L"),
        Key::new(69, "P"),
        Key::new(70, "-"),
        Key::new(71, "F11"),
        Key::new(72, "Menu"),
        Key::new(73, "/"),
        Key::new(74, ";"),
        Key::new(75, "["),
        Key::new(76, "="),
        Key::new(77, "F12"),
        Key::new(78, "RCtrl"),
        Key::new(80, "'"),
        Key::new(81, "]"),
        Key::new(82, "Bksp"),
        Key::new(83, "PrtSc"),
        Key::new(84, "Left"),
        Key::new(85, "RShift"),
        Key::new(86, "Enter"),
        Key::new(89, "Ins"),
        Key::new(90, "Up"),
        Key::new(95, "Del"),
        Key::new(96, "Down"),
        Key::new(99, "Num7"),
        Key::new(100, "Num1"),
        Key::new(101, "Num4"),
        Key::new(102, "Right"),
        Key::new(103, "Next"),
        Key::new(104, "Prev"),
        Key::new(105, "Play"),
        Key::new(106, "Predator"),
        Key::new(107, "Power"),
        Key::new(108, "Num0"),
        Key::new(109, "Num2"),
        Key::new(110, "Num5"),
        Key::new(111, "Num8"),
        Key::new(112, "NumLk"),
        Key::new(114, "Num."),
        Key::new(115, "Num3"),
        Key::new(116, "Num6"),
        Key::new(117, "Num9"),
        Key::new(118, "Num/"),
        Key::new(120, "NumEnt"),
        Key::new(122, "Num+"),
        Key::new(123, "Num-"),
        Key::new(124, "Num*"),
    ];

    pub fn find(label: &str) -> Option<Key> {
        static BY_LABEL: OnceLock<HashMap<String, Key>> = OnceLock::new();
        let map = BY_LABEL.get_or_init(|| {
            let mut m = HashMap::with_capacity(Self::KEYS.len());
            for &key in Self::KEYS {
                m.insert(key.label.to_ascii_lowercase(), key);
            }
            m
        });
        map.get(&label.to_ascii_lowercase()).copied()
    }
}

/// Physical shape and position of a key in layout units (one key pitch = `PhysicalLayout::PITCH`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl KeyRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn center_x(self) -> f64 {
        self.x + self.width / 2.0
    }

    pub fn center_y(self) -> f64 {
        self.y + self.height / 2.0
    }

    pub fn contains(self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.width && py >= self.y && py <= self.y + self.height
    }
}

struct PhysicalData {
    by_label: HashMap<String, KeyRect>,
    by_cell: [Option<KeyRect>; FRAME_CELL_COUNT],
    width: f64,
    height: f64,
}

fn physical_data() -> &'static PhysicalData {
    static DATA: OnceLock<PhysicalData> = OnceLock::new();
    DATA.get_or_init(|| {
        const PITCH: f64 = PhysicalLayout::PITCH;
        const KEY_W: f64 = 52.0;
        const SMALL_W: f64 = 46.0;
        const F_W: f64 = 45.0;
        const ROW_H: f64 = 52.0;
        const F_ROW_H: f64 = 34.0;
        const F_ROW: f64 = 0.0;
        const ROW1: f64 = 48.0;
        const ROW2: f64 = 114.0;
        const ROW3: f64 = 180.0;
        const ROW4: f64 = 246.0;
        const ROW5: f64 = 312.0;
        const NUMPAD_X: [f64; 4] = [967.0, 1025.0, 1082.0, 1139.0];

        let mut r: HashMap<String, KeyRect> = HashMap::with_capacity(KeyMap::KEYS.len());
        fn add_key(r: &mut HashMap<String, KeyRect>, label: &str, x: f64, y: f64, w: f64, h: f64) {
            r.insert(label.to_ascii_lowercase(), KeyRect::new(x, y, w, h));
        }
        fn run_keys(r: &mut HashMap<String, KeyRect>, labels: &[&str], start_x: f64, y: f64) {
            for (i, &label) in labels.iter().enumerate() {
                add_key(r, label, start_x + (i as f64) * PITCH, y, KEY_W, ROW_H);
            }
        }

        let f_row = [
            "Esc", "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
            "PrtSc", "Ins", "Del",
        ];
        let f_x = [
            0.0, 69.0, 126.0, 183.0, 240.0, 309.0, 366.0, 423.0, 480.0, 549.0, 606.0, 663.0, 720.0,
            789.0, 846.0, 903.0,
        ];
        for (i, &label) in f_row.iter().enumerate() {
            add_key(
                &mut r,
                label,
                f_x[i],
                F_ROW,
                if i == 0 { 47.0 } else { F_W },
                F_ROW_H,
            );
        }
        for (i, &label) in ["Prev", "Play", "Next", "Power"].iter().enumerate() {
            add_key(&mut r, label, NUMPAD_X[i], F_ROW, F_W, F_ROW_H);
        }

        add_key(&mut r, "`", 0.0, ROW1, 50.0, ROW_H);
        run_keys(
            &mut r,
            &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "="],
            57.0,
            ROW1,
        );
        add_key(&mut r, "Bksp", 828.0, ROW1, 117.0, ROW_H);

        add_key(&mut r, "Tab", 0.0, ROW2, 75.0, ROW_H);
        run_keys(
            &mut r,
            &["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "[", "]"],
            87.0,
            ROW2,
        );
        add_key(&mut r, "\\", 859.0, ROW2, 86.0, ROW_H);

        add_key(&mut r, "Caps", 0.0, ROW3, 87.0, ROW_H);
        run_keys(
            &mut r,
            &["A", "S", "D", "F", "G", "H", "J", "K", "L", ";", "'"],
            97.0,
            ROW3,
        );
        add_key(&mut r, "Enter", 805.0, ROW3, 140.0, ROW_H);

        add_key(&mut r, "Shift", 0.0, ROW4, 117.0, ROW_H);
        run_keys(
            &mut r,
            &["Z", "X", "C", "V", "B", "N", "M", ",", ".", "/"],
            129.0,
            ROW4,
        );
        add_key(&mut r, "RShift", 773.0, ROW4, 112.0, ROW_H);
        add_key(&mut r, "Up", 897.0, ROW4, 50.0, ROW_H);

        run_keys(&mut r, &["Ctrl", "Fn", "Win", "Alt"], 0.0, ROW5);
        add_key(&mut r, "Space", 257.0, ROW5, 312.0, ROW_H);
        run_keys(&mut r, &["AltGr", "Menu"], 580.0, ROW5);
        add_key(&mut r, "RCtrl", 709.0, ROW5, 110.0, ROW_H);
        add_key(&mut r, "Left", 832.0, ROW5, 50.0, ROW_H);
        add_key(&mut r, "Down", 897.0, ROW5, 50.0, ROW_H);
        add_key(&mut r, "Right", 961.0, ROW5, 50.0, ROW_H);

        let numpad: [&[&str]; 4] = [
            &["Predator", "NumLk", "Num/", "Num*"],
            &["Num7", "Num8", "Num9", "Num-"],
            &["Num4", "Num5", "Num6", "Num+"],
            &["Num1", "Num2", "Num3"],
        ];
        let numpad_y = [ROW1, ROW2, ROW3, ROW4];
        for (row, labels) in numpad.iter().enumerate() {
            for (col, &label) in labels.iter().enumerate() {
                add_key(&mut r, label, NUMPAD_X[col], numpad_y[row], SMALL_W, ROW_H);
            }
        }
        add_key(
            &mut r,
            "NumEnt",
            NUMPAD_X[3],
            ROW4,
            SMALL_W,
            ROW5 + ROW_H - ROW4,
        );
        add_key(&mut r, "Num0", NUMPAD_X[1], ROW5, SMALL_W, ROW_H);
        add_key(&mut r, "Num.", NUMPAD_X[2], ROW5, SMALL_W, ROW_H);

        let mut width = 0.0_f64;
        let mut height = 0.0_f64;
        for rect in r.values() {
            width = width.max(rect.x + rect.width);
            height = height.max(rect.y + rect.height);
        }

        let mut by_cell = [None; FRAME_CELL_COUNT];
        for &key in KeyMap::KEYS {
            if key.cell < FRAME_CELL_COUNT {
                by_cell[key.cell] = r.get(&key.label.to_ascii_lowercase()).copied();
            }
        }

        PhysicalData {
            by_label: r,
            by_cell,
            width,
            height,
        }
    })
}

/// Physical layout lookup for the PH16-71 keyboard.
#[derive(Debug)]
pub struct PhysicalLayout;

impl PhysicalLayout {
    /// Distance between neighbouring keys in the main block.
    pub const PITCH: f64 = 64.3;

    pub fn width() -> f64 {
        physical_data().width
    }

    pub fn height() -> f64 {
        physical_data().height
    }

    pub fn for_label(label: &str) -> Option<KeyRect> {
        physical_data()
            .by_label
            .get(&label.to_ascii_lowercase())
            .copied()
    }

    pub fn for_cell(cell: usize) -> Option<KeyRect> {
        physical_data().by_cell.get(cell).copied().flatten()
    }
}

struct GeometryData {
    cells: Vec<usize>,
    xs: [f64; FRAME_CELL_COUNT],
    ys: [f64; FRAME_CELL_COUNT],
    width: f64,
    height: f64,
    has_key: [bool; FRAME_CELL_COUNT],
    grid_col: [usize; FRAME_CELL_COUNT],
    grid_row: [usize; FRAME_CELL_COUNT],
}

fn geometry_data() -> &'static GeometryData {
    static DATA: OnceLock<GeometryData> = OnceLock::new();
    DATA.get_or_init(|| {
        let mut xs = [0.0; FRAME_CELL_COUNT];
        let mut ys = [0.0; FRAME_CELL_COUNT];
        let mut has_key = [false; FRAME_CELL_COUNT];
        let mut cells = Vec::with_capacity(KeyMap::KEYS.len());

        for cell in 0..FRAME_CELL_COUNT {
            if let Some(rect) = PhysicalLayout::for_cell(cell) {
                xs[cell] = rect.center_x() / PhysicalLayout::PITCH;
                ys[cell] = rect.center_y() / PhysicalLayout::PITCH;
                has_key[cell] = true;
                cells.push(cell);
            }
        }
        cells.sort_by(|&a, &b| {
            let ya = (ys[a] * 10.0).round() / 10.0;
            let yb = (ys[b] * 10.0).round() / 10.0;
            ya.total_cmp(&yb).then_with(|| xs[a].total_cmp(&xs[b]))
        });

        let mut grid_col = [0usize; FRAME_CELL_COUNT];
        let mut grid_row = [0usize; FRAME_CELL_COUNT];
        for &cell in &cells {
            grid_col[cell] =
                (xs[cell].floor() as isize).clamp(0, (KeyGrid::COLUMNS - 1) as isize) as usize;
            grid_row[cell] =
                (ys[cell].round() as isize).clamp(0, (KeyGrid::ROWS - 1) as isize) as usize;
        }

        GeometryData {
            cells,
            xs,
            ys,
            width: PhysicalLayout::width() / PhysicalLayout::PITCH,
            height: PhysicalLayout::height() / PhysicalLayout::PITCH,
            has_key,
            grid_col,
            grid_row,
        }
    })
}

/// Key positions for effects, in key pitches (1 = one key).
#[derive(Debug)]
pub struct KeyGeometry;

impl KeyGeometry {
    pub fn cells() -> &'static [usize] {
        &geometry_data().cells
    }

    pub fn has_key(cell: usize) -> bool {
        geometry_data().has_key.get(cell).copied().unwrap_or(false)
    }

    pub fn width() -> f64 {
        geometry_data().width
    }

    pub fn height() -> f64 {
        geometry_data().height
    }

    pub fn x(cell: usize) -> f64 {
        geometry_data().xs.get(cell).copied().unwrap_or(0.0)
    }

    pub fn y(cell: usize) -> f64 {
        geometry_data().ys.get(cell).copied().unwrap_or(0.0)
    }

    /// 0 at the left edge, 1 at the right.
    pub fn u(cell: usize) -> f64 {
        Self::x(cell) / Self::width()
    }

    /// 0 at the top (F row), 1 at the bottom (space row).
    pub fn v(cell: usize) -> f64 {
        Self::y(cell) / Self::height()
    }

    pub fn distance(cell: usize, x: f64, y: f64) -> f64 {
        let dx = Self::x(cell) - x;
        let dy = Self::y(cell) - y;
        (dx * dx + dy * dy).sqrt()
    }
}

/// Coarse 19x6 grid projection for pixel-oriented effects (games, bars).
#[derive(Debug)]
pub struct KeyGrid;

impl KeyGrid {
    pub const COLUMNS: usize = 19;
    pub const ROWS: usize = 6;

    pub fn column(cell: usize) -> usize {
        geometry_data().grid_col.get(cell).copied().unwrap_or(0)
    }

    pub fn row(cell: usize) -> usize {
        geometry_data().grid_row.get(cell).copied().unwrap_or(0)
    }
}

/// PC scan code (set 1) to `KeyMap` cell resolver.
#[derive(Debug)]
pub struct ScanCodes;

impl ScanCodes {
    pub fn cell_for(scan_code: i32, extended: bool) -> Option<usize> {
        Self::cell_for_with_vk(scan_code, extended, 0)
    }

    pub fn cell_for_with_vk(scan_code: i32, extended: bool, vk_code: u32) -> Option<usize> {
        let label = if extended {
            match scan_code {
                0x10 => Some("Prev"),
                0x19 => Some("Next"),
                0x1C => Some("NumEnt"),
                0x1D => Some("RCtrl"),
                0x20 => Some("Next"),
                0x22 => Some("Play"),
                0x2E => Some("Prev"),
                0x30 => Some("Play"),
                0x35 => Some("Num/"),
                0x36 => Some("RShift"),
                0x37 => Some("PrtSc"),
                0x38 => Some("AltGr"),
                0x45 => Some("NumLk"),
                0x48 => Some("Up"),
                0x4B => Some("Left"),
                0x4D => Some("Right"),
                0x50 => Some("Down"),
                0x52 => Some("Ins"),
                0x53 => Some("Del"),
                0x5B | 0x5C => Some("Win"),
                0x5D => Some("Menu"),
                0x75 => Some("Predator"),
                _ => None,
            }
        } else {
            match scan_code {
                0x01 => Some("Esc"),
                0x02 => Some("1"),
                0x03 => Some("2"),
                0x04 => Some("3"),
                0x05 => Some("4"),
                0x06 => Some("5"),
                0x07 => Some("6"),
                0x08 => Some("7"),
                0x09 => Some("8"),
                0x0A => Some("9"),
                0x0B => Some("0"),
                0x0C => Some("-"),
                0x0D => Some("="),
                0x0E => Some("Bksp"),
                0x0F => Some("Tab"),
                0x10 => Some("Q"),
                0x11 => Some("W"),
                0x12 => Some("E"),
                0x13 => Some("R"),
                0x14 => Some("T"),
                0x15 => Some("Y"),
                0x16 => Some("U"),
                0x17 => Some("I"),
                0x18 => Some("O"),
                0x19 => Some("P"),
                0x1A => Some("["),
                0x1B => Some("]"),
                0x1C => Some("Enter"),
                0x1D => Some("Ctrl"),
                0x1E => Some("A"),
                0x1F => Some("S"),
                0x20 => Some("D"),
                0x21 => Some("F"),
                0x22 => Some("G"),
                0x23 => Some("H"),
                0x24 => Some("J"),
                0x25 => Some("K"),
                0x26 => Some("L"),
                0x27 => Some(";"),
                0x28 => Some("'"),
                0x29 => Some("`"),
                0x2A => Some("Shift"),
                0x2B => Some("\\"),
                0x2C | 0x56 => Some("Z"),
                0x2D => Some("X"),
                0x2E => Some("C"),
                0x2F => Some("V"),
                0x30 => Some("B"),
                0x31 => Some("N"),
                0x32 => Some("M"),
                0x33 => Some(","),
                0x34 => Some("."),
                0x35 => Some("/"),
                0x36 => Some("RShift"),
                0x37 => Some("Num*"),
                0x38 => Some("Alt"),
                0x39 => Some("Space"),
                0x3A => Some("Caps"),
                0x3B => Some("F1"),
                0x3C => Some("F2"),
                0x3D => Some("F3"),
                0x3E => Some("F4"),
                0x3F => Some("F5"),
                0x40 => Some("F6"),
                0x41 => Some("F7"),
                0x42 => Some("F8"),
                0x43 => Some("F9"),
                0x44 => Some("F10"),
                0x57 => Some("F11"),
                0x58 => Some("F12"),
                0x45 => Some("NumLk"),
                0x47 => Some("Num7"),
                0x48 => Some("Num8"),
                0x49 => Some("Num9"),
                0x4A => Some("Num-"),
                0x4B => Some("Num4"),
                0x4C => Some("Num5"),
                0x4D => Some("Num6"),
                0x4E => Some("Num+"),
                0x4F => Some("Num1"),
                0x50 => Some("Num2"),
                0x51 => Some("Num3"),
                0x52 => Some("Num0"),
                0x53 => Some("Num."),
                _ => None,
            }
        };

        if let Some(lbl) = label {
            return KeyMap::find(lbl).map(|k| k.cell);
        }
        if vk_code != 0 {
            let vk_label = match vk_code {
                0xA0 => Some("Shift"),
                0xA1 => Some("RShift"),
                0xAD | 0xB0 => Some("Next"),
                0xAE | 0xB1 => Some("Prev"),
                0xAF | 0xB3 => Some("Play"),
                0xE2 => Some("Z"),
                _ => None,
            };
            return vk_label.and_then(|l| KeyMap::find(l).map(|k| k.cell));
        }
        None
    }
}

/// Special keys reported on usage page `0x0088`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpecialKey {
    None,
    Predator,
    BrightnessDown,
    BrightnessUp,
}

/// Special key HID report decoder (usage page `0x0088`, report id `4`, 3 bytes).
#[derive(Debug)]
pub struct SpecialKeyReports;

impl SpecialKeyReports {
    pub const USAGE_PAGE: u16 = 0x0088;
    const REPORT_ID: u8 = 4;
    const PRESSED: u8 = 0xFF;

    pub fn parse(report: &[u8]) -> SpecialKey {
        if report.len() < 3 || report[0] != Self::REPORT_ID || report[2] != Self::PRESSED {
            return SpecialKey::None;
        }
        match report[1] {
            0x81 => SpecialKey::Predator,
            0x7D => SpecialKey::BrightnessDown,
            0x7C => SpecialKey::BrightnessUp,
            _ => SpecialKey::None,
        }
    }
}

/// Discrete brightness steps used by Fn+F11 / Fn+F12 on PH16-71.
#[derive(Debug)]
pub struct BrightnessSteps;

impl BrightnessSteps {
    pub const LEVELS: &'static [i32] = &[0, 12, 25, 37, 50];

    pub fn next(current: i32, brighter: bool) -> i32 {
        if brighter {
            for &level in Self::LEVELS {
                if level > current {
                    return level;
                }
            }
            return Self::LEVELS[Self::LEVELS.len() - 1];
        }
        for &level in Self::LEVELS.iter().rev() {
            if level < current {
                return level;
            }
        }
        Self::LEVELS[0]
    }
}

/// Which keyboard layout the engine draws and drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LaptopLayout {
    Helios,
    Nitro,
    FourZones,
    ThreeZones,
}

impl LaptopLayout {
    pub const fn has_zones(self) -> bool {
        matches!(self, Self::Nitro | Self::FourZones | Self::ThreeZones)
    }

    pub const fn zone_count(self) -> usize {
        match self {
            Self::ThreeZones => 3,
            Self::Nitro | Self::FourZones => 4,
            Self::Helios => 0,
        }
    }
}

/// Model-to-layout classifier and metadata helpers.
#[derive(Debug)]
pub struct LaptopLayouts;

impl LaptopLayouts {
    pub fn for_model(model: Option<&str>, four_zones: bool) -> LaptopLayout {
        if Self::is_known_four_zone_model(model) {
            LaptopLayout::Nitro
        } else if Self::is_known_three_zone_model(model) {
            LaptopLayout::ThreeZones
        } else if four_zones && !Self::is_known_per_key_model(model) {
            LaptopLayout::FourZones
        } else {
            LaptopLayout::Helios
        }
    }

    pub fn for_zone_count(model: Option<&str>, zone_count: usize) -> LaptopLayout {
        match zone_count {
            3 => LaptopLayout::ThreeZones,
            4 => {
                if Self::is_known_four_zone_model(model) {
                    LaptopLayout::Nitro
                } else {
                    LaptopLayout::FourZones
                }
            }
            _ => Self::for_model(model, false),
        }
    }

    pub fn short_name(layout: LaptopLayout, model: Option<&str>) -> &'static str {
        match layout {
            LaptopLayout::Nitro => "Nitro",
            LaptopLayout::ThreeZones | LaptopLayout::FourZones => {
                if Self::is_nitro(model) {
                    "Nitro"
                } else {
                    "Predator"
                }
            }
            LaptopLayout::Helios => "Helios",
        }
    }

    pub fn caps_for(
        layout: LaptopLayout,
        model: Option<&str>,
    ) -> &'static [(&'static str, &'static str)] {
        if layout == LaptopLayout::Nitro || (layout.has_zones() && Self::is_nitro(model)) {
            &[("Predator", "Nitro")]
        } else {
            &[]
        }
    }

    pub fn describe(layout: LaptopLayout, model: Option<&str>) -> String {
        let model_label = model
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown laptop");
        match layout {
            LaptopLayout::ThreeZones => format!("{model_label} · 3 lighting zones"),
            LaptopLayout::Nitro | LaptopLayout::FourZones => {
                format!("{model_label} · 4 lighting zones")
            }
            LaptopLayout::Helios if Self::is_known_per_key_model(model) => {
                format!("{model_label} · every key lit on its own")
            }
            LaptopLayout::Helios => format!("Helios 16 layout · this laptop: {model_label}"),
        }
    }

    fn contains_ci(haystack: Option<&str>, needle_lower: &str) -> bool {
        haystack.is_some_and(|h| h.to_ascii_lowercase().contains(needle_lower))
    }

    fn is_nitro(model: Option<&str>) -> bool {
        Self::contains_ci(model, "nitro")
    }

    fn is_known_four_zone_model(model: Option<&str>) -> bool {
        Self::contains_ci(model, "an515-57")
    }

    fn is_known_three_zone_model(model: Option<&str>) -> bool {
        Self::contains_ci(model, "pt314-51s")
    }

    fn is_known_per_key_model(model: Option<&str>) -> bool {
        Self::contains_ci(model, "ph16-71")
    }
}

/// 3-zone balanced left-to-right keyboard mapping (e.g., Predator Triton PT314-51s / Clubman).
#[derive(Debug)]
pub struct ThreeZoneLayout;

impl ThreeZoneLayout {
    pub const ZONES: usize = 3;
    pub const ZONE_STARTS: &'static [f64] = &[395.0, 790.0];

    fn zone_by_cell() -> &'static [i8; FRAME_CELL_COUNT] {
        static MAP: OnceLock<[i8; FRAME_CELL_COUNT]> = OnceLock::new();
        MAP.get_or_init(|| {
            let mut zones = [-1i8; FRAME_CELL_COUNT];
            for &key in KeyMap::KEYS {
                if let Some(rect) = PhysicalLayout::for_label(key.label) {
                    zones[key.cell] = Self::zone_at(rect.center_x()) as i8;
                }
            }
            zones
        })
    }

    pub fn zone_at(center_x: f64) -> usize {
        let mut zone = 0;
        while zone < Self::ZONE_STARTS.len() && center_x >= Self::ZONE_STARTS[zone] {
            zone += 1;
        }
        zone
    }

    pub fn zone_of(cell: usize) -> Option<usize> {
        let z = *Self::zone_by_cell().get(cell)?;
        (z >= 0).then_some(z as usize)
    }

    pub fn average_into(cells: &[LightingRgb], destination: &mut [LightingRgb]) {
        assert!(
            destination.len() >= Self::ZONES,
            "destination must hold at least 3 zones"
        );
        let mut r = [0u32; Self::ZONES];
        let mut g = [0u32; Self::ZONES];
        let mut b = [0u32; Self::ZONES];
        let mut n = [0u32; Self::ZONES];
        let map = Self::zone_by_cell();
        let len = cells.len().min(FRAME_CELL_COUNT);
        for (cell, c) in cells.iter().enumerate().take(len) {
            let zone = map[cell];
            if zone < 0 {
                continue;
            }
            let z = zone as usize;
            r[z] += c.r as u32;
            g[z] += c.g as u32;
            b[z] += c.b as u32;
            n[z] += 1;
        }
        for z in 0..Self::ZONES {
            destination[z] = match (
                r[z].checked_div(n[z]),
                g[z].checked_div(n[z]),
                b[z].checked_div(n[z]),
            ) {
                (Some(rr), Some(gg), Some(bb)) => LightingRgb::new(rr as u8, gg as u8, bb as u8),
                _ => LightingRgb::BLACK,
            };
        }
    }

    pub fn spread(zones: &[LightingRgb], cells: &mut [LightingRgb]) {
        let map = Self::zone_by_cell();
        let len = cells.len().min(FRAME_CELL_COUNT);
        for (cell, out) in cells.iter_mut().enumerate().take(len) {
            let z = map[cell];
            *out = if z >= 0 && (z as usize) < zones.len() {
                zones[z as usize]
            } else {
                LightingRgb::BLACK
            };
        }
    }
}

/// 4-zone Nitro 5 AN515-57 / ENE / EC layout mapping.
#[derive(Debug)]
pub struct FourZoneLayout;

impl FourZoneLayout {
    pub const ZONES: usize = 4;
    pub const ZONE_STARTS: &'static [f64] = &[295.0, 600.0, 950.0];

    fn zone_by_cell() -> &'static [i8; FRAME_CELL_COUNT] {
        static MAP: OnceLock<[i8; FRAME_CELL_COUNT]> = OnceLock::new();
        MAP.get_or_init(|| {
            let mut zones = [-1i8; FRAME_CELL_COUNT];
            for &key in KeyMap::KEYS {
                if let Some(rect) = PhysicalLayout::for_label(key.label) {
                    zones[key.cell] = Self::zone_at(rect.center_x()) as i8;
                }
            }
            zones
        })
    }

    pub fn zone_at(center_x: f64) -> usize {
        let mut zone = 0;
        while zone < Self::ZONE_STARTS.len() && center_x >= Self::ZONE_STARTS[zone] {
            zone += 1;
        }
        zone
    }

    pub fn zone_of(cell: usize) -> Option<usize> {
        let z = *Self::zone_by_cell().get(cell)?;
        (z >= 0).then_some(z as usize)
    }

    pub fn average_into(cells: &[LightingRgb], destination: &mut [LightingRgb]) {
        assert!(
            destination.len() >= Self::ZONES,
            "destination must hold at least 4 zones"
        );
        let mut r = [0u32; Self::ZONES];
        let mut g = [0u32; Self::ZONES];
        let mut b = [0u32; Self::ZONES];
        let mut n = [0u32; Self::ZONES];
        let map = Self::zone_by_cell();
        let len = cells.len().min(FRAME_CELL_COUNT);
        for (cell, c) in cells.iter().enumerate().take(len) {
            let zone = map[cell];
            if zone < 0 {
                continue;
            }
            let z = zone as usize;
            r[z] += c.r as u32;
            g[z] += c.g as u32;
            b[z] += c.b as u32;
            n[z] += 1;
        }
        for z in 0..Self::ZONES {
            destination[z] = match (
                r[z].checked_div(n[z]),
                g[z].checked_div(n[z]),
                b[z].checked_div(n[z]),
            ) {
                (Some(rr), Some(gg), Some(bb)) => LightingRgb::new(rr as u8, gg as u8, bb as u8),
                _ => LightingRgb::BLACK,
            };
        }
    }

    pub fn spread(zones: &[LightingRgb], cells: &mut [LightingRgb]) {
        let map = Self::zone_by_cell();
        let len = cells.len().min(FRAME_CELL_COUNT);
        for (cell, out) in cells.iter_mut().enumerate().take(len) {
            let z = map[cell];
            *out = if z >= 0 && (z as usize) < zones.len() {
                zones[z as usize]
            } else {
                LightingRgb::BLACK
            };
        }
    }
}

/// Generalized N-zone keyboard layout projection (1..=16 cached, arbitrary N supported).
#[derive(Debug)]
pub struct ZoneLayout;

impl ZoneLayout {
    pub const MAX_CACHED_ZONES: usize = 16;

    fn cached_maps() -> &'static [[i8; FRAME_CELL_COUNT]; Self::MAX_CACHED_ZONES + 1] {
        static MAPS: OnceLock<[[i8; FRAME_CELL_COUNT]; ZoneLayout::MAX_CACHED_ZONES + 1]> =
            OnceLock::new();
        MAPS.get_or_init(|| {
            let mut maps = [[-1i8; FRAME_CELL_COUNT]; Self::MAX_CACHED_ZONES + 1];
            let width = PhysicalLayout::width();
            for (count, map) in maps.iter_mut().enumerate().skip(1) {
                if count == 3 || count == 4 {
                    continue;
                }
                for &key in KeyMap::KEYS {
                    if let Some(rect) = PhysicalLayout::for_label(key.label) {
                        map[key.cell] = if count == 1 {
                            0
                        } else {
                            ((rect.center_x() / width * count as f64) as isize)
                                .clamp(0, (count - 1) as isize) as i8
                        };
                    }
                }
            }
            maps
        })
    }

    pub fn zone_of(cell: usize, zone_count: usize) -> Option<usize> {
        if zone_count == 0 || cell >= FRAME_CELL_COUNT {
            return None;
        }
        if zone_count == 4 {
            return FourZoneLayout::zone_of(cell);
        }
        if zone_count == 3 {
            return ThreeZoneLayout::zone_of(cell);
        }
        if zone_count <= Self::MAX_CACHED_ZONES {
            let z = Self::cached_maps()[zone_count][cell];
            return (z >= 0).then_some(z as usize);
        }
        let rect = PhysicalLayout::for_cell(cell)?;
        Some(
            ((rect.center_x() / PhysicalLayout::width() * zone_count as f64) as isize)
                .clamp(0, (zone_count - 1) as isize) as usize,
        )
    }

    pub fn average_into(cells: &[LightingRgb], zone_count: usize, destination: &mut [LightingRgb]) {
        assert!(zone_count > 0, "zone_count must be positive");
        assert!(
            destination.len() >= zone_count,
            "destination must hold at least {zone_count} zones"
        );
        if zone_count == 4 {
            FourZoneLayout::average_into(cells, destination);
            return;
        }
        if zone_count == 3 {
            ThreeZoneLayout::average_into(cells, destination);
            return;
        }

        let mut stack_r = [0u32; 64];
        let mut stack_g = [0u32; 64];
        let mut stack_b = [0u32; 64];
        let mut stack_n = [0u32; 64];
        let mut heap_r;
        let mut heap_g;
        let mut heap_b;
        let mut heap_n;

        let (r, g, b, n): (&mut [u32], &mut [u32], &mut [u32], &mut [u32]) = if zone_count <= 64 {
            (
                &mut stack_r[..zone_count],
                &mut stack_g[..zone_count],
                &mut stack_b[..zone_count],
                &mut stack_n[..zone_count],
            )
        } else {
            heap_r = vec![0u32; zone_count];
            heap_g = vec![0u32; zone_count];
            heap_b = vec![0u32; zone_count];
            heap_n = vec![0u32; zone_count];
            (&mut heap_r, &mut heap_g, &mut heap_b, &mut heap_n)
        };

        let cached =
            (zone_count <= Self::MAX_CACHED_ZONES).then(|| &Self::cached_maps()[zone_count]);
        let len = cells.len().min(FRAME_CELL_COUNT);
        for (cell, c) in cells.iter().enumerate().take(len) {
            let zone = if let Some(map) = cached {
                let z = map[cell];
                if z < 0 {
                    continue;
                }
                z as usize
            } else {
                match Self::zone_of(cell, zone_count) {
                    Some(z) => z,
                    None => continue,
                }
            };
            r[zone] += c.r as u32;
            g[zone] += c.g as u32;
            b[zone] += c.b as u32;
            n[zone] += 1;
        }
        for z in 0..zone_count {
            destination[z] = match (
                r[z].checked_div(n[z]),
                g[z].checked_div(n[z]),
                b[z].checked_div(n[z]),
            ) {
                (Some(rr), Some(gg), Some(bb)) => LightingRgb::new(rr as u8, gg as u8, bb as u8),
                _ => LightingRgb::BLACK,
            };
        }
    }

    pub fn average(cells: &[LightingRgb], zone_count: usize) -> Vec<LightingRgb> {
        let mut zones = vec![LightingRgb::BLACK; zone_count];
        Self::average_into(cells, zone_count, &mut zones);
        zones
    }

    pub fn spread(zones: &[LightingRgb], cells: &mut [LightingRgb], zone_count: usize) {
        assert!(zone_count > 0, "zone_count must be positive");
        if zone_count == 4 {
            FourZoneLayout::spread(zones, cells);
            return;
        }
        if zone_count == 3 {
            ThreeZoneLayout::spread(zones, cells);
            return;
        }
        let cached =
            (zone_count <= Self::MAX_CACHED_ZONES).then(|| &Self::cached_maps()[zone_count]);
        let len = cells.len().min(FRAME_CELL_COUNT);
        for (cell, out) in cells.iter_mut().enumerate().take(len) {
            let zone = if let Some(map) = cached {
                let z = map[cell];
                (z >= 0).then_some(z as usize)
            } else {
                Self::zone_of(cell, zone_count)
            };
            *out = zone
                .and_then(|z| zones.get(z).copied())
                .unwrap_or(LightingRgb::BLACK);
        }
    }
}

/// Bridges PreySense OEM USB keyboard key names/indexes (Acer, Darfon, Sunrex)
/// and EC/HID zone arrays to the 128-cell frame and `KeyMap` coordinates.
#[derive(Debug)]
pub struct OemKeyBridge;

impl OemKeyBridge {
    fn map_oem_alias(name: &str) -> Option<&'static str> {
        match name.to_ascii_lowercase().as_str() {
            "left control" => Some("Ctrl"),
            "left shift" => Some("Shift"),
            "caps lock" => Some("Caps"),
            "left fn" => Some("Fn"),
            "left windows" => Some("Win"),
            "left alt" => Some("Alt"),
            "left space" | "right space" => Some("Space"),
            "right alt" => Some("AltGr"),
            "option" => Some("Menu"),
            "right control" => Some("RCtrl"),
            "right shift" => Some("RShift"),
            "escape" => Some("Esc"),
            "backspace" | "014" => Some("Bksp"),
            "left enter" => Some("Enter"),
            "\\ (ansi)" | "042" | "045" => Some("\\"),
            "print screen" | "pause/break" | "my key" => Some("PrtSc"),
            "insert" | "home" | "page up" => Some("Ins"),
            "delete" | "page down" => Some("Del"),
            "left arrow" => Some("Left"),
            "right arrow" => Some("Right"),
            "up arrow" => Some("Up"),
            "down arrow" => Some("Down"),
            "num lock" => Some("NumLk"),
            "number pad 0" => Some("Num0"),
            "number pad 1" => Some("Num1"),
            "number pad 2" => Some("Num2"),
            "number pad 3" => Some("Num3"),
            "number pad 4" => Some("Num4"),
            "number pad 5" => Some("Num5"),
            "number pad 6" => Some("Num6"),
            "number pad 7" => Some("Num7"),
            "number pad 8" => Some("Num8"),
            "number pad 9" => Some("Num9"),
            "number pad ." => Some("Num."),
            "number pad /" => Some("Num/"),
            "number pad *" => Some("Num*"),
            "number pad -" => Some("Num-"),
            "number pad +" => Some("Num+"),
            "number pad enter" => Some("NumEnt"),
            "predatorsense" => Some("Predator"),
            "media previous" | "volume down" => Some("Prev"),
            "media play/pause" | "volume up" => Some("Play"),
            "media next track" | "mute" => Some("Next"),
            "056" => Some("/"),
            "130" | "131" => Some("Space"),
            _ => None,
        }
    }

    pub fn to_keymap_label(oem_key_name: Option<&str>) -> Option<&'static str> {
        let trimmed = oem_key_name?.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(direct) = KeyMap::find(trimmed) {
            return Some(direct.label);
        }
        let mapped = Self::map_oem_alias(trimmed)?;
        KeyMap::find(mapped).map(|k| k.label)
    }

    pub fn cell_for_oem_key_name(oem_key_name: Option<&str>, fallback_oem_index: i32) -> i32 {
        if let Some(label) = Self::to_keymap_label(oem_key_name)
            && let Some(key) = KeyMap::find(label)
        {
            return key.cell as i32;
        }
        if (0..FRAME_CELL_COUNT as i32).contains(&fallback_oem_index) {
            fallback_oem_index
        } else {
            -1
        }
    }

    pub fn build_oem_index_to_frame_cell_map<'a>(
        oem_keys: impl IntoIterator<Item = (i32, &'a str)>,
        oem_buffer_length: usize,
    ) -> Vec<i32> {
        let pairs: Vec<(i32, &'a str)> = oem_keys.into_iter().collect();
        let mut max_index = oem_buffer_length as i32 - 1;
        for &(oem_index, _) in &pairs {
            if oem_index > max_index {
                max_index = oem_index;
            }
        }
        let mut map = vec![-1i32; (max_index + 1).max(0) as usize];
        for (oem_index, name) in pairs {
            if oem_index < 0 || oem_index as usize >= map.len() {
                continue;
            }
            if name.eq_ignore_ascii_case("Unused") {
                continue;
            }
            map[oem_index as usize] = Self::cell_for_oem_key_name(Some(name), oem_index);
        }
        map
    }

    pub fn map_frame_to_oem_buffer(
        frame_cells: &[LightingRgb],
        oem_index_to_frame_cell: &[i32],
        oem_colors: &mut [LightingRgb],
    ) {
        let count = oem_colors.len().min(oem_index_to_frame_cell.len());
        oem_colors[count..].fill(LightingRgb::BLACK);
        for i in 0..count {
            let cell = oem_index_to_frame_cell[i];
            oem_colors[i] = if cell >= 0 && (cell as usize) < frame_cells.len() {
                frame_cells[cell as usize]
            } else {
                LightingRgb::BLACK
            };
        }
    }

    pub fn map_oem_colors_to_frame(
        oem_colors: &[LightingRgb],
        oem_index_to_frame_cell: &[i32],
        frame_cells: &mut [LightingRgb],
    ) {
        frame_cells.fill(LightingRgb::BLACK);
        let count = oem_colors.len().min(oem_index_to_frame_cell.len());
        for i in 0..count {
            let cell = oem_index_to_frame_cell[i];
            if cell >= 0 && (cell as usize) < frame_cells.len() {
                let dst = &mut frame_cells[cell as usize];
                let src = oem_colors[i];
                *dst = LightingRgb::new(dst.r.max(src.r), dst.g.max(src.g), dst.b.max(src.b));
            }
        }
    }

    pub fn map_frame_to_zones(frame_cells: &[LightingRgb], zone_colors: &mut [LightingRgb]) {
        if zone_colors.is_empty() {
            return;
        }
        ZoneLayout::average_into(frame_cells, zone_colors.len(), zone_colors);
    }

    pub fn map_zone_colors_to_frame(zone_colors: &[LightingRgb], frame_cells: &mut [LightingRgb]) {
        if zone_colors.is_empty() {
            frame_cells.fill(LightingRgb::BLACK);
            return;
        }
        ZoneLayout::spread(zone_colors, frame_cells, zone_colors.len());
    }
}

/// Minimal zero-dependency recursive-descent JSON parser for loading the
/// build-time decompressed `preysense_defs::assets::OEM_USB_KEYBOARD_LAYOUTS_JSON`.
pub(crate) mod mini_json {
    use std::collections::HashMap;

    #[derive(Debug, Clone, PartialEq)]
    pub(crate) enum Value {
        Null,
        Bool(bool),
        Number(f64),
        String(String),
        Array(Vec<Value>),
        Object(HashMap<String, Value>),
    }

    impl Value {
        pub(crate) fn as_object(&self) -> Option<&HashMap<String, Value>> {
            match self {
                Self::Object(map) => Some(map),
                _ => None,
            }
        }

        pub(crate) fn as_array(&self) -> Option<&[Value]> {
            match self {
                Self::Array(arr) => Some(arr),
                _ => None,
            }
        }

        pub(crate) fn as_str(&self) -> Option<&str> {
            match self {
                Self::String(s) => Some(s),
                _ => None,
            }
        }

        pub(crate) fn as_i64(&self) -> Option<i64> {
            match self {
                Self::Number(n) if n.is_finite() => Some(*n as i64),
                _ => None,
            }
        }

        pub(crate) fn get(&self, key: &str) -> Option<&Value> {
            self.as_object()?.get(key)
        }
    }

    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
    }

    impl<'a> Parser<'a> {
        fn new(input: &'a str) -> Self {
            Self {
                bytes: input.as_bytes(),
                pos: 0,
            }
        }

        fn skip_ws(&mut self) {
            while self.pos < self.bytes.len()
                && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
            {
                self.pos += 1;
            }
        }

        fn peek(&self) -> Option<u8> {
            self.bytes.get(self.pos).copied()
        }

        fn next(&mut self) -> Option<u8> {
            let b = self.peek()?;
            self.pos += 1;
            Some(b)
        }

        fn expect(&mut self, expected: u8) -> Result<(), String> {
            match self.next() {
                Some(b) if b == expected => Ok(()),
                other => Err(format!(
                    "expected {:?} at byte {}, got {:?}",
                    expected as char, self.pos, other
                )),
            }
        }

        fn parse_value(&mut self, depth: usize) -> Result<Value, String> {
            if depth > 64 {
                return Err("JSON nesting too deep".into());
            }
            self.skip_ws();
            match self.peek() {
                Some(b'{') => self.parse_object(depth + 1),
                Some(b'[') => self.parse_array(depth + 1),
                Some(b'"') => self.parse_string().map(Value::String),
                Some(b't') => self.parse_lit(b"true", Value::Bool(true)),
                Some(b'f') => self.parse_lit(b"false", Value::Bool(false)),
                Some(b'n') => self.parse_lit(b"null", Value::Null),
                Some(b'-' | b'0'..=b'9') => self.parse_number(),
                other => Err(format!("unexpected byte {:?} at {}", other, self.pos)),
            }
        }

        fn parse_lit(&mut self, lit: &[u8], val: Value) -> Result<Value, String> {
            if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
                self.pos += lit.len();
                Ok(val)
            } else {
                Err(format!("invalid literal at byte {}", self.pos))
            }
        }

        fn parse_object(&mut self, depth: usize) -> Result<Value, String> {
            self.expect(b'{')?;
            let mut map = HashMap::new();
            self.skip_ws();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(Value::Object(map));
            }
            loop {
                self.skip_ws();
                let key = self.parse_string()?;
                self.skip_ws();
                self.expect(b':')?;
                let val = self.parse_value(depth)?;
                map.insert(key, val);
                self.skip_ws();
                match self.next() {
                    Some(b',') => continue,
                    Some(b'}') => break,
                    other => {
                        return Err(format!(
                            "expected ',' or '}}' at byte {}, got {:?}",
                            self.pos, other
                        ));
                    }
                }
            }
            Ok(Value::Object(map))
        }

        fn parse_array(&mut self, depth: usize) -> Result<Value, String> {
            self.expect(b'[')?;
            let mut arr = Vec::new();
            self.skip_ws();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(Value::Array(arr));
            }
            loop {
                let val = self.parse_value(depth)?;
                arr.push(val);
                self.skip_ws();
                match self.next() {
                    Some(b',') => continue,
                    Some(b']') => break,
                    other => {
                        return Err(format!(
                            "expected ',' or ']' at byte {}, got {:?}",
                            self.pos, other
                        ));
                    }
                }
            }
            Ok(Value::Array(arr))
        }

        fn parse_hex4(&mut self) -> Result<u16, String> {
            let slice = self
                .bytes
                .get(self.pos..self.pos + 4)
                .ok_or_else(|| "truncated unicode escape".to_string())?;
            let s = std::str::from_utf8(slice).map_err(|_| "invalid unicode escape".to_string())?;
            let code =
                u16::from_str_radix(s, 16).map_err(|_| format!("invalid hex escape '\\u{s}'"))?;
            self.pos += 4;
            Ok(code)
        }

        fn parse_string(&mut self) -> Result<String, String> {
            self.expect(b'"')?;
            let mut out = Vec::new();
            while let Some(b) = self.next() {
                match b {
                    b'"' => {
                        return String::from_utf8(out)
                            .map_err(|_| "invalid UTF-8 in JSON string".into());
                    }
                    b'\\' => {
                        let esc = self
                            .next()
                            .ok_or_else(|| "truncated escape sequence".to_string())?;
                        match esc {
                            b'"' => out.push(b'"'),
                            b'\\' => out.push(b'\\'),
                            b'/' => out.push(b'/'),
                            b'b' => out.push(0x08),
                            b'f' => out.push(0x0C),
                            b'n' => out.push(b'\n'),
                            b'r' => out.push(b'\r'),
                            b't' => out.push(b'\t'),
                            b'u' => {
                                let code = self.parse_hex4()?;
                                let ch = if (0xD800..=0xDBFF).contains(&code) {
                                    if self.next() != Some(b'\\') || self.next() != Some(b'u') {
                                        return Err("missing low surrogate".into());
                                    }
                                    let low = self.parse_hex4()?;
                                    let combined = 0x10000
                                        + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                    char::from_u32(combined)
                                        .ok_or_else(|| "invalid surrogate pair".to_string())?
                                } else {
                                    char::from_u32(code as u32)
                                        .ok_or_else(|| "invalid unicode scalar".to_string())?
                                };
                                let mut buf = [0u8; 4];
                                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                            }
                            other => return Err(format!("invalid escape '\\{}'", other as char)),
                        }
                    }
                    other => out.push(other),
                }
            }
            Err("unterminated JSON string".into())
        }

        fn parse_number(&mut self) -> Result<Value, String> {
            let start = self.pos;
            if self.peek() == Some(b'-') {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.peek() == Some(b'.') {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            if matches!(self.peek(), Some(b'e' | b'E')) {
                self.pos += 1;
                if matches!(self.peek(), Some(b'+' | b'-')) {
                    self.pos += 1;
                }
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            let slice = std::str::from_utf8(&self.bytes[start..self.pos])
                .map_err(|_| "invalid number UTF-8".to_string())?;
            let n = slice
                .parse::<f64>()
                .map_err(|e| format!("invalid number '{slice}': {e}"))?;
            Ok(Value::Number(n))
        }
    }

    pub(crate) fn parse(input: &str) -> Result<Value, String> {
        let mut p = Parser::new(input);
        let value = p.parse_value(0)?;
        p.skip_ws();
        if p.pos != p.bytes.len() {
            return Err(format!("trailing bytes at offset {}", p.pos));
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oem_key_bridge_maps_sunrex_2026_aliases_130_and_my_key() {
        assert_eq!(OemKeyBridge::to_keymap_label(Some("130")), Some("Space"));
        assert_eq!(OemKeyBridge::to_keymap_label(Some(" 130 ")), Some("Space"));
        assert_eq!(OemKeyBridge::to_keymap_label(Some("131")), Some("Space"));
        assert_eq!(OemKeyBridge::to_keymap_label(Some("My Key")), Some("PrtSc"));
        assert_eq!(
            OemKeyBridge::to_keymap_label(Some("  my key  ")),
            Some("PrtSc")
        );
        assert_eq!(OemKeyBridge::to_keymap_label(Some("MY KEY")), Some("PrtSc"));

        assert_eq!(OemKeyBridge::cell_for_oem_key_name(Some("130"), -1), 24);
        assert_eq!(OemKeyBridge::cell_for_oem_key_name(Some("My Key"), -1), 83);

        let map = OemKeyBridge::build_oem_index_to_frame_cell_map(
            [(24, "131"), (48, "130"), (83, "My Key")],
            126,
        );
        assert_eq!(map[24], 24);
        assert_eq!(map[48], 24);
        assert_eq!(map[83], 83);
    }
}
