# PreySense Design System

PreySense is a compact, native Windows hardware and gaming utility built in Rust with Direct2D and DirectWrite (`crates/preysense-ui/`, `crates/preysense-app/src/views/`, `crates/preysense-app/src/views_hw/`). Keep this document concise, authoritative, and aligned with the shipped Rust implementation.

## 1. Design Principles

- **State first:** Foreground current hardware telemetry, active performance mode, and clear controls.
- **Quiet surfaces:** Use neutral dark/light layers; reserve accent color for selection, active state, focus, and primary pending actions.
- **Minimal copy:** Omit subtitles, redundant status sentences, and helper prose unless a capability limit or hardware safety risk needs explanation.
- **Single source of truth:** Reuse `ThemeTokens`, `TypographyTokens`, `SpacingTokens`, `RadiiTokens`, `Lucide` vector helpers, `MotionEngine`, and shared controls. Do not hardcode per-window palettes or duplicate layout constants.
- **Honest hardware state:** Never fabricate unavailable readings, never write hardware during UI initialization or rendering, and never wake a sleeping dGPU for display purposes.

## 2. Theme and Semantic Tokens

`crates/preysense-ui/src/theme.rs` resolves `ThemeTokens` for all 14 built-in themes plus `Custom` (editable in `General.CustomTheme`).

| Application theme | Window | Card | Accent |
|---|---|---|---|
| Glass (default) | DWM Acrylic (`#8C141418` tint) | Translucent overlay | `#68E4E5` / override |
| Dark | `#000000` | `#080808` | `#00AEC7` |
| Light | `#F3F4F6` | `#FFFFFF` | `#007A8C` |
| Charcoal | `#0C0D10` | `#14161B` | `#00AEC7` |
| Graphite | `#181818` | `#232323` | `#C8DFC3` |
| Midnight | `#0B1120` | `#111B2E` | `#88B6FF` |
| Predator | `#100F1B` | `#19172A` | `#68E4E5` |
| Nord | `#252B36` | `#2E3440` | `#88C0D0` |
| Mocha | `#181825` | `#1E1E2E` | `#F5C2B8` |
| Dusk | `#19131F` | `#251C2E` | `#F49BB6` |
| Obsidian | `#0F1014` | `#171920` | `#A78BFA` |
| Ember | `#171110` | `#221917` | `#F97316` |
| Forest | `#0F1713` | `#16221C` | `#34D399` |
| Paper | `#F6F3EC` | `#FFFDF9` | `#2F6F5E` |

- Fresh configurations default to **Glass** (`DEFAULT_APPLICATION_THEME = ApplicationTheme::Glass` in `crates/preysense-config/src/themes.rs`). Existing configurations keep their saved theme.
- **Backdrop consistency:** Every window uses the host's shared `window_shell_bg` clear color. Never fill a window or footer band with `window_shell_bg.with_alpha(255)`; rely on `push_clip(scroll_viewport)` to clip scrolled content so Glass and solid themes match across every window.
- **Contrast:** Aim for WCAG AA (`4.5:1`) for primary and secondary text across all built-in themes. Pair semantic status colors with text or values.
- **Key semantic token roles:** `window_shell_bg`, `card_bg`, `elevated_card_bg`, `button_main`, `button_hover`, `button_second`, `border_main`, `border_subtle`, `separator`, `text_primary`, `text_secondary`, `text_muted`, `icon_foreground`, `accent`, `success_text`, `warning_text`, `danger_bg`.

## 3. Typography, Spacing and Geometry

Use Segoe UI via `TypographyTokens` and tabular numerals for live metrics and numeric columns. Format live power readings in watts with one decimal digit (`0.0 W`) and locale-aware decimal separators; display unavailable readings as an em dash (`—`). Static configured wattage limits may use integers.

| Role | Token / Value |
|---|---|
| Font family | `Segoe UI` |
| Card radius | `8` DIP (`RadiiTokens::CARD`) |
| Control / popup radius | `6` DIP (`RadiiTokens::CONTROL`) / `8` DIP |
| Tooltip radius | `6` DIP |
| Switch track radius | `13` DIP |

### Spacing tokens (`SpacingTokens`)

| Token / Rule | DIP | Usage |
|---|---:|---|
| `WINDOW_CONTENT_MARGIN` | `14, 8, 14, 12` | Outer margin around cards when no footer is pinned |
| `WINDOW_CONTENT_ABOVE_FOOTER_MARGIN` | `14, 8, 14, 0` | Outer margin above a pinned footer |
| `WINDOW_FOOTER_MARGIN` | `14, 10, 14, 14` | Gap above (`10`) and around (`14`) the footer surface |
| `MAIN_SECTION_MARGIN` | `10` | Vertical gap between sibling cards |
| `CARD_PADDING` | `12` | Inner content padding inside cards |
| `CARD_SECTION_GAP` / `CARD_SEPARATOR_OFFSET` | `14` / `7` | Gap between sibling sections inside one card; separator centered at `next.y - 7` |
| `SETTING_HEADER_HEIGHT` | `24` | Standard switch/section header row height inside tuning cards |
| `STANDARD_ROW_MARGIN_V` | `6` | Vertical gap between sibling rows inside a card |
| `CONTROL_GAP` / `SEGMENTED_TAB_GAP` | `6` | Horizontal gap between paired controls or tabs |
| `FOOTER_PADDING` / `FOOTER_ACTION_GAP` | `8` / `8` | Inset footer padding and gap between paired actions |
| `DASHBOARD_NAV_PADDING` / `DASHBOARD_NAV_GAP` | `12, 8` / `6` | Dashboard 3 × 2 navigation grid |
| `TITLE_BAR_HEIGHT` | `32` | Fixed non-scrolling window header |
| Icon-to-text gap | `8` (`SettingSwitchRow`: `14` icon + `6` gap) | Leading icon to row label; switch-row icons always use `theme.icon_foreground` so an off override toggle never dims a supported feature |
| Grouped navigation rows | `34` high, `6` symmetric inset | Hover pill inset `6` DIP on all sides and between rows; leading icon at `card.x + 12`, trailing chevron right at `card.right() - 12`, separators spanning `card.x + 12` to `card.right() - 12` centered in the `6` DIP gap |
| Multi-section tuning cards (`CardSectionStack`) | Single-pass stack | Height, section Y offsets, and `CARD_SECTION_GAP` come from one `CardSectionStack` pass so hidden/collapsed sections reserve zero extra space |

## 4. Shared Components

Reuse the shared controls in `crates/preysense-ui/src/controls/` across all views:

| Component | Contract |
|---|---|
| Standard buttons & inputs | `34` DIP high (`STANDARD_ACTION_HEIGHT`) |
| Dashboard navigation | `36` DIP high (`DASHBOARD_NAV_HEIGHT`) |
| Segmented tabs / selectors | `38` DIP high (`COMPACT_SELECTION_HEIGHT`) |
| Mode tiles | `66` DIP high (`MODE_TILE_HEIGHT`), centered icon + label + `22 × 3` accent underline |
| Boolean switch | `44 × 24` track, `18` thumb, `3` clearance, `20` travel |
| Checkbox | `18 × 18`, radius `4` |
| Dropdown | `30` DIP high (`DROPDOWN_HEIGHT`), popup radius `8`, width fits longest item within work area |
| Slider (`SettingSliderRow`) | `5` rail, `18` thumb, `30` hit target; uses `SliderDebounce` (immediate draft, debounced commit) |
| Text / Search / Password inputs | `6` DIP radius, pointer vs keyboard-only focus ring; `SearchBox` includes left search icon, inline clear button, no auto-focus on open, `Ctrl+F` focus; `Ctrl+V` and `Shift+Insert` paste (`#RRGGBB` full paste replaces value) |
| Destructive buttons | Subtle danger styling turning high-contrast on hover/press; reset on leave |
| Title bar (`WindowTitleBar`) | `36 × 32` close button flush top-right (`X`); no standalone footer `Close` buttons |
| Footer (`WindowFooterSurface`) | Card surface outside scroll viewport; equal-width paired `34` DIP buttons or full-width single primary action |

## 5. Window Layout and Lifecycle

- Application windows are non-resizable with native DWM rounded corners/shadows and `SizeToContent` height clamped to the monitor work area.
- Keep title bar and action footer fixed outside the scrollable viewport.
- Maintain at most one primary feature subwindow open at a time, coordinated with Dashboard visibility through `MainWindow`.
- Keep GPU surfaces unallocated when a window is hidden; release cached artwork/surfaces on close.
- System tray has exactly two menu items (**PreySense** to show/activate Dashboard, **Quit** to exit cleanly). Clicking the tray icon always shows and activates Dashboard.

## 6. Feature-Specific Design Contracts

- **Dashboard:** Performance mode tiles (`Eco`, `Quiet`, `Balanced`, `Performance`, `Turbo` per capability), GPU mode tiles (`Auto`, `Optimus`, `dGPU`, `iGPU Only`, `dGPU Only`), Display panel + driving GPU + refresh rate controls, pinned clickable Battery card (matching `icon_foreground` color on battery and gear icons), and 3 × 2 navigation grid (`Lighting`, `Games`, `Overlay`, `Tuning`, `Settings`).
- **Tuning & Fans:** Shared active performance mode across panes. Optional tuning sections collapse cleanly when disabled while preserving saved values. **CPU Thermal Limit (PROCHOT)** lives per performance mode AND per game profile alongside CPU Power Limits (`PL1`/`PL2`/`Tau`) using the same slider geometry (`60` DIP offset, `30` DIP track, `66` DIP revealed body in Tuning) and shared footer **Save** / **Reset** lifecycle (no inline PROCHOT buttons). Override precedence is strictly **Enabled Game Profile > Enabled Performance Mode > OEM Factory Policy (`APAT` dedicated profile, or pre-override in-session baseline for modes without one like `Eco`)**. Background probes must preserve active unsaved drafts and slider drags. Fan curves allow 0 RPM targets with coupled CPU/GPU thermal stages; Advanced Stage Editor exposes editable firmware stages only on qualified EC versions.
- **Games & Launcher:** Shared `PortraitGameCard` (2:3 aspect ratio, `10` DIP corners, `12` DIP grid spacing) across Games (`920` DIP wide, 3 × 5 virtualized grid), Game Launcher (`576` DIP wide, 3 × 2 grid), Game Configuration, and Game Tuning. Game Configuration and Quick Game Tuning both expose **CPU Thermal Limit (PROCHOT)** with Tj-Max indication and dynamic `min..=Tj-Max` slider bounds using the shared dirty/Save lifecycle. Game Tuning closes automatically when the tracked game exits.
- **Lighting:** Single unified window (`940` DIP wide) across Keyboard, Turbo Key, Cover Logo, and Light Bar tabs. Only multi-LED Light Bars offer independent software effects; single-LED accessories (Turbo key, Cover Logo) show native/sync/static modes only. Effect Gallery and Animations initialize lazily on first visit.
- **Settings:** Application card (`Run on Startup`, `Check for Updates` frequency), conditional Hardware card (`LCD Overdrive`), grouped navigation card (`Personalization`, `Hotkeys`, `Hardware Diagnostics`), and pinned footer (`Check for Updates`, `Quit`).
- **Battery:** Preloads EC/battery/calibration state before show so height/position stay stable. Shows live power (`0.0 W`), charge limit where supported, calibration strictly gated by firmware mask and AC power.
- **Display targeting:** Manual refresh rate supports active internal and external displays after identity revalidation; Auto AC/battery refresh and DDS restoration target only the verified built-in panel.

## 7. Hardware Diagnostics

On-screen Diagnostics is **curated for readability**, while **Generate Report** remains comprehensive for issue triage and hardware research.

- **Section order & default expansion:**
  - `System Information` — **Expanded** (Manufacturer & Model, CPU, GPU, Motherboard, BIOS, EC Firmware, Windows, PreySense, Active Performance Mode)
  - `CPU & Power Limits` — **Collapsed** (unified `PL1 | PL2 | Tau` table showing `Configured` only when an explicit override exists, `EC Requested`, `MSR`, `MMIO`; CPU Boost, PROCHOT with Factory/Tj-Max/lock, CPU Frequencies, Intel EPO, MSR/MMIO status)
  - `Factory Mode Limits` — **Collapsed**, **hidden when empty** (header `Mode`, active mode highlighted, right-aligned `PL1 | PL2 | Tau` plus optional `GPU` and `PROCHOT` columns with `—` for missing numeric values; effective OEM DTT `APAT` limits used only for dedicated mode profiles while retaining `ERM4` fallback for modes without one)
  - `GPU & Display` — **Collapsed** (Current/Available GPU Modes, MUX, separate `GPU Power Limit Range` and `Configured GPU Power Limit`, vBIOS Default/Version, dGPU Power State, Display Panel, Current & Supported Refresh Rates)
  - `Fans & Thermal` — **Collapsed** (Backend, Variant if non-default, Factory Max RPM, Current RPM, verified CPU/GPU temps when available, Native Fan Control, CoolBoost only when supported)
  - `Battery & AC Adapter` — **Collapsed** (Active Power Source, USB-C Contract when present, Factory Adapter Rating, Configured Adapter Limit when set, Charge Limit when supported, Capacity, Health, Cycle Count, Battery Power, Calibration when supported)
  - `Lighting & Embedded Controller` — **Collapsed** (EC Chip, Backlight State, consolidated Brightness & Backlight Timeout showing one value when configured and EC match or both when they differ, Lighting Devices, Timeout Control Backend; no duplicate EC Firmware)
  - `Initialization Failures` — **Hidden when empty**; auto-shown and expanded when errors or warnings exist
  - `Logging` — Always visible (`Debug Logging` switch, Log Size, `Open Logs`, subtle-danger `Clear Logs`)
- **Conditional visibility rules:** Hide unsupported optional rows, override-only unset fields, and empty sections. Consolidate matching configured/observed pairs. Never hide genuine zeros, meaningful disabled states, or failures. Raw transport lists, interface enumerations, register IDs, and full error details stay in the generated report.
- **Collection safety:** Reuse the existing diagnostics collector without extra polling, hardware writes, or waking a sleeping dGPU.

## 8. Motion and Interaction

- Drive transitions through `MotionEngine` (capped at `60` Hz, zero timers when idle) and respect OS reduced-motion preferences.
- Track input modality globally: show keyboard/controller focus rings only during keyboard navigation; clear on pointer or programmatic focus.
- Never block the UI thread on hardware, WMI, driver, file, image, or network calls. Use optimistic updates with revision guards and rollback on failure.
- Support `Escape` to dismiss open popovers/modals before closing the host window.

## 9. Accessibility and Localization

- Register full UIA trees (root + interactive controls, proper roles, states, ranges, and masked password values) synchronized with HWND bounds and DPI.
- Use `locales/Strings*.resx` and `preysense-i18n` compile-time tables across all 7 languages (`en-US`, `zh-CN`, `zh-TW`, `hi-IN`, `es-ES`, `fr-FR`, `tr-TR`).
- Use English title case and US spelling for titles, headings, and control labels; sentence case for status/tooltips. Keep technical abbreviations and units consistent across locales. Allow long values to wrap cleanly rather than truncating silently.

## 10. Visual Verification

- Validate UI layout and UIA trees across all supported DPIs (`96`, `120`, `144`, `168`, `192`).
- Spot-check representative themes: **Glass**, **Dark**, **Light**, and **Graphite** (verifying translucent backdrop consistency and text contrast).
- Check clipped/scrolled states, long localized labels, empty optional sections, and expanded Diagnostics cards on constrained monitor work areas.
- Store genuine PNG captures from the current Release binary under disposable simulated configs (`--simulate=phn16s-71`).
