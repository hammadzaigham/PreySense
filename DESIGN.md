# PreySense Design System

The interface is a compact, native Windows hardware and gaming utility. Prioritize current hardware state, active performance mode, readable controls and predictable actions. Use quiet neutral surfaces; accent color conveys selection, focus or a meaningful action. Prefer shared UI tokens and controls (`crates/preysense-ui/`) to per-window styling. Keep this document about enduring UI contracts, not development history or test reports.

> **Implementation note:** The contracts below apply to the native Rust Direct2D/DirectWrite app (`crates/preysense-ui/`, `crates/preysense-app/src/views/`, `crates/preysense-app/src/views_hw/`), where `ThemeTokens`, Lucide vector helpers, `MotionEngine`, and `Tooltip` anchoring helpers implement the roles originally named after legacy WPF resources (`*.xaml`).

## 1. Foundations

### Theme system

`Colors.xaml` defines semantic resources; `ThemeManager` and `Themes/*.xaml` supply the application themes. Bind theme-dependent properties with `DynamicResource`. Do not hardcode palette colors in individual views.

| Application theme | Window | Card | Accent |
|---|---|---|---|
| Dark | `#000000` | `#080808` | `#00AEC7` |
| Light | `#F3F4F6` | `#FFFFFF` | `#007A8C` |
| Glass | DWM-backed translucency | Theme-aware | Theme-aware |
| Charcoal | `#0C0D10` | `#14161B` | `#00AEC7` |
| Graphite (default) | `#181818` | `#232323` | `#C8DFC3` |
| Midnight | `#0B1120` | `#111B2E` | `#88B6FF` |
| Predator | `#100F1B` | `#19172A` | `#68E4E5` |
| Nord | `#252B36` | `#2E3440` | `#88C0D0` |
| Mocha | `#181825` | `#1E1E2E` | `#F5C2B8` |
| Dusk | `#19131F` | `#251C2E` | `#F49BB6` |
| Obsidian | `#0F1014` | `#171920` | `#A78BFA` |
| Ember | `#171110` | `#221917` | `#F97316` |
| Forest | `#0F1713` | `#16221C` | `#34D399` |
| Paper | `#F6F3EC` | `#FFFDF9` | `#2F6F5E` |

Fresh configurations and Reset to Defaults use Graphite. Existing configurations keep their saved theme, including Dark.

| Surface/state | Dark | Light |
|---|---|---|
| Elevated/telemetry surface | `#101010` | `#E8EBEF` |
| Control | `#181818` | `#E3E6EB` |
| Hover | `#222222` | `#D7DBE1` |
| Pressed | `#2A2A2A` | `#C9CED6` |

Glass offers Acrylic (default) and falls back to a solid background if Windows rejects it. Preserve existing performance-mode colors. Pair color-coded states with labels or values. Aim for WCAG AA text contrast (4.5:1 for normal text) and distinguishable interactive states, including the Light-theme slider thumb.

### Semantic resources

| Role | Shared resources |
|---|---|
| Surfaces | `WindowShellBgBrush`, `CardBgBrush`, `ElevatedCardBgBrush` |
| Text and icons | `TextPrimaryBrush`, `TextSecondaryBrush`, `TextMutedBrush`, `IconForegroundBrush` |
| Interaction | `AccentBrush`, `ControlFocusedBorderBrush`, `ButtonHoverBrush` |
| Boundaries | `SeparatorBrush`, `BorderMainBrush`, `BorderSubtleBrush` |
| Popups | `PopupBgBrush`, `PopupBorderBrush`, `PopupItemHoverBrush` |
| Feedback | `SuccessTextBrush`, `WarningTextBrush`, `DangerBrush`, `DangerPressedBrush` |

Use tonal surface elevation instead of decorative outlines. Reserve visible borders for actual focus, validation and floating popup boundaries. Use native DWM shadows and rounded outer window corners; do not use transparent WPF windows just to obtain rounded corners.

### Typography and spacing

Use `Typography.xaml`, `Spacing.xaml`, Segoe UI and native WPF layout. All dimensions below are DIPs unless otherwise specified.

| Role | Size / treatment |
|---|---|
| Window title | 14 (`FontSizeTitle`) |
| Section heading | 13, semibold (`FontSizeSection`) |
| Body and row label | 13, medium (`FontSizeBody`) |
| Compact control/tile | 12 (`FontSizeControl`, `FontSizeTile`) |
| Caption and tooltip | 11.5 (`FontSizeCaption`) |
| Telemetry values | Tabular numerals (`TelemetryValueTextStyle`, `SettingValueStyle`) |
| Section card radius | 8 |
| Control radius | 6 |
| Switch radius | 13 |

Use shared spacing tokens (`WindowContentMargin`, `WindowFooterMargin`, `MainSectionMargin`, `StandardActionHeight`, `CompactSelectionHeight`). Align rows, labels and values. Prefer flexible columns and wrapping over arbitrary fixed text widths. Design for every supported locale, including Traditional Chinese (Taiwan). Localize user-facing strings through RESX and `LocalizationService` / `{loc:Translate Key}`. Use concise, consistent labels: Game Launcher, Game Tuning, Game Profile, Additional Executables, Launch & Detection, Custom Animation, Rainbow Wave, Static Color, Color Wave. Preserve standard technical abbreviations and units. Use English title case and US spelling for user-facing window titles, section headings, control labels, menu actions, lighting effect names and metric names: capitalize the first letter of nouns, verbs, adjectives and other principal words — including subsequent segments and labels (e.g., `Battery Charge`, `AC Connected`, `Live Power`, `Battery Health`, `Full-Charge Capacity`, `Cell Voltage Difference`, `Last Calibrated`, `Keyboard · 4 Zones · Hardware Effects`, `Custom Animation`, `Rainbow Wave`). Keep short articles, conjunctions and prepositions lowercase unless first or last; use sentence case for explanatory prose, tooltips and status sentences. Apply capitalization through RESX, respecting each locale's conventions. Format live power readings in watts with exactly one fractional digit (`0.0 W`, `45.0 W`, `45.3 W`), including signed battery power; use locale-aware decimal separators and tabular numerals. Keep unavailable readings as an em dash rather than fabricated zero. Do not alternate between integer and fractional formatting as readings change; static configured wattage limits may remain integers.

Reuse `LucideIcons.xaml` vector geometry and `ThemedIcon`. The shared `Lucide.*` keys use Vadivam artwork from icons-d2 with Lucide icons for the CPU, GPU, cooling fan and all battery states. Icon-only controls need accessible names and, when helpful, localized tooltips.

## 2. Shared components

Compose settings from `OriginalSectionPanelStyle` cards and the shared `SettingSwitchRow`, `SettingDropdownRow`, `SettingSliderRow`, `SettingActionRow` and `SettingValueRow` controls. Put reusable control styles and states in `Controls.xaml`. Do not fork styles per window to solve the same problem.

Keep labels and descriptions minimal — most controls are self-explanatory. Omit helper subtitles, redundant status sentences, and prose paragraphs unless a control's behavior, capability limit, or hardware safety risk genuinely isn't clear from its label and live state.

| Component | Contract |
|---|---|
| Standard actions and paired inputs | 34 high (`StandardActionHeight`); align controls sharing a row |
| Dashboard navigation | 36 high |
| Segmented tabs/compact selectors | 38 high (`CompactSelectionHeight`); equal-width where applicable |
| Performance/GPU mode tiles | 66 high |
| Boolean switch | 44 × 24 track, 18 thumb, 3 edge clearance, 20 travel |
| Labeled binary choice | Equal segments, 34 minimum height, 20 × 2 underline; both labels visible |
| Checkbox | 18 × 18, radius 4; contrasting check on accent fill |
| Dropdown | 30 high; popup radius 8 |
| Slider | Continuous 5 rail, 18 thumb, 30 hit target; rail endpoints align to thumb centers |
| Title-bar close | 36 × 32 hit area, 18 DIP X, flush to native upper-right corner |

Use neutral selected surfaces and a centered 22 × 3 accent underline (radius 1.5) for tabs, mode tiles, selectors and swatches. Preserve indicator space and text weight across states. Center mode icon, label and underline as a group with a 5 gap below the label; compact text-only Dashboard selectors center their text independently. Keep two-option tabs on a continuous track and lighting device tabs separated by 6.

Use `KeyboardFocusVisualStyle` or the existing equivalent with global input-modality tracking (`DashboardNavigationFocus.IsKeyboardNavigationActive`): visible keyboard/controller focus, no default dotted rectangles, no persistent pointer-triggered or programmatic focus rings (mouse/touch/stylus and programmatic focus clear `IsKeyboardNavigationActive`), and no forced focus decoration on initial display. Preserve tab order, access keys and controller navigation. Disabled controls retain readable state and geometry. Destructive actions use shared `SubtleDangerButtonStyle` / danger colors with white text and icons on hover/press; reset on leave.

Shared text inputs use `RoundedTextBoxStyle` (6 DIP corner radius, `InputBgBrush`, 1 DIP `BorderSubtleBrush`, `ButtonHoverBrush` + `BorderMainBrush` on hover, `InputFocusBgBrush` + `BorderMainBrush` on pointer focus, `AccentMutedBrush` on keyboard-only focus via `DashboardNavigationFocus.IsKeyboardNavigationActive`, and `DisabledControlBrush` + transparent border + `TextMutedBrush` when disabled). Shared search inputs use `SearchTextBoxStyle`, which inherits the same surface, focus, and disabled states while adding a left muted `Lucide.Search` icon, vertically centered text/placeholder/caret, an inline clear button when non-empty, no auto-focus on open, and `Ctrl+F` focus support. Masked secret inputs (such as the SteamGridDB API key) use shared `RoundedPasswordBoxStyle` (6 DIP corner radius).

### Menus, dropdowns and tooltips

Use shared semantic popup brushes, quiet boundaries, aligned item padding and consistent hover/selection fills. Context menus and dropdowns use an 8 radius, theme-aware separators without bright default lines or excess left indentation, and automatic, visually quiet scrollbars. Dropdown popup width must accommodate the longest label and icon (at least the control width; constrained to available work area). Tooltips use a 6 radius, caption typography and theme-aware elevated surfaces and text, with live theme updates. Do not add tooltips that simply repeat visible labels; truncated titles and icon-only controls are useful exceptions.

### Action footers

Group persistent action buttons outside scrollable content in a distinct inset footer surface (`WindowFooterSurfaceStyle`: `CardBgBrush`, corner radius 8, padding 8, `WindowFooterMargin` `14,10,14,14`) containing a `WindowFooterPanelStyle` (`UniformGrid`, `Margin="0"`). Use `WindowContentAboveFooterMargin` for the content above a visible footer so the gap is 10 DIP. Align the footer with the content cards, use 34-high actions (`WindowFooterButtonStyle`, `PrimaryButtonStyle`, `SubtleDangerButtonStyle`). Keep equal widths for paired actions, and full-width primary actions when alone. No decorative border, extra shadow or empty spacer rows. Footer remains visible when content scrolls. Apply the convention consistently to action-oriented dialogs and tools (`CustomModalDialog`, `ModeSettingsWindow`, `GameDiscoveryDialog`, `GameConfigWindow`, `SettingsWindow`); do not add a footer where none is needed. Dashboard's 3 × 2 navigation grid (`DashboardNavigationButtonStyle`, 36 DIP button height) also uses `WindowFooterSurfaceStyle` with a 10 DIP gap below the Display card, 8 × 12 DIP padding, and 6 DIP explicit horizontal/vertical gaps between buttons. Display the application version only once per relevant window, not as redundant footer text.

### Collapsible controls

A disabled optional tuning section collapses its content (`Visibility.Collapsed`), preserving saved values, leaving only its header and switch. No blank trailing space or redundant nested expander. Enable reveals the content using `Motion.Reveal` and automatic content height. Apply consistently in Tuning and Game Configuration, including Tuning's per-mode Windows Power Mode section (enable switch plus three choices: `Best Power Efficiency`, `Balanced`, `Best Performance`). Hardware capability controls visibility; do not add global Show CPU/GPU Tuning preferences. Numeric inputs retain existing ranges, validation and commit semantics.

Tuning Settings places **CPU Thermal Limit [PROCHOT]** between Intel EPO Override and AC Adapter Power Limit. When enabled, the first detail row shows PROCHOT and Tj-Max on the left and the draft target on the right. The next row holds the slider and compact, localized Reset and Save icons. Save uses the accent only while edits are pending. Switching off a saved override restores the verified factory limit and collapses both detail rows. The thermal limit is saved independently of the mode footer.

## 3. Windows and interaction

Application windows are non-resizable unless explicitly designed otherwise. Use native DWM corners and shadows (`WindowSystemShadow`, `NativeWindowBackdrop`, `ResizeMode="NoResize"`, `WindowShellBorderThickness = 0`). Size content-driven windows with native `SizeToContent="Height"`, and size `CustomModalDialog` with content-driven `SizeToContent="WidthAndHeight"` (`MinWidth="380"`, `MaxWidth="560"`) and internal scrolling. `WindowSystemShadow` clamps window bounds to monitor work area and DPI while keeping title bar and footer outside scrolling. Never switch to manual height just to handle overflow.

| Surface | Dimensions and role |
|---|---|
| Dashboard | Compact tray flyout, content height, 3 × 2 navigation |
| Games | 920 wide, content height fitting three complete 5-column portrait rows (work-area fallback to fewer whole rows), whole-row scrolling |
| Game Discovery | 620 × 560, fixed viewport with scrolling |
| Game Configuration | 600 wide, content height and work-area cap |
| Game Launcher | 576 DIP in Rust, three-column portrait grid, content/work-area constraints |
| Game Tuning | 576 DIP in Rust, content height capped to the work area |
| Tuning | In Rust, 996 DIP (`720` min, `996` max; `448`/`548` pane split on curve-capable devices) |
| Lighting, Overlay, Settings | Independent tools, existing widths and content sizing |

In the Rust Dashboard, **Tuning** spans two navigation cells and opens one window for tuning and fans. A single performance mode selector drives both panes. Keep Windows Power Mode, CPU, GPU and Fan Control on the left. Align the right edges of the Fan Settings gear and Custom button, with 10 DIP between them vertically. Its popup holds the compact Software/Firmware switch and supported fan preferences. Escape or an outside click dismisses it. Keep Tuning Settings inline for Intel EPO Override, CPU Thermal Limit and AC Adapter Power Limit where supported. Reset and Save cover both panes. Apply previews tuning. The thermal limit keeps its own actions.

On curve-capable devices in Rust, cap the left tuning pane at 448 DIP (`bounds.width * 0.45`, clamped to `360–448` DIP; `548` DIP for the right fans pane at `996` DIP) and give the remaining width to the graph. The right pane shows CPU/GPU tabs and the graph with ten equal RPM intervals up to the factory maximum. Use one shared zero at the origin of the RPM and temperature axes. The graph stays visible and read-only in Auto and Max. Custom enables editing. Omit live temperature and RPM badges. On slider-only models use one column and reveal the boost sliders directly below Auto/Max/Custom only in Custom.

In the Rust fan graph, Left and Right select points. Up and Down adjust the selected point by 50 RPM or one percentage point. Hold Shift while dragging to snap to 10°C and 5% steps. Releasing Shift immediately restores free dragging. Double-click to insert a point on the Software curve, optionally holding Shift to snap. Backspace cancels the current drag or clears a selection. Escape dismisses the popup or window.

Fans exposes Software and Firmware curves when verified EC control supports them. Both graphs use a fixed **0–100°C** horizontal axis (no 30°C floor and no dynamic left-axis expansion). The CPU and GPU tabs edit one cooling profile, with dashed factory references and a selected-point readout (`N°C · … RPM`/`%`). Double-click to add a point and right-click or press Delete to remove an editable point. Software has no mandatory zero-RPM anchor: the first point remains freely editable in temperature and RPM/percent and is removable if another valid point remains. Configured Software demand extends visually back to 0°C as a flat lead-in at the first point’s value — visual only, not a separate editable stage or “Initial” marker. Firmware Stage 0 is a vertical-only, non-deletable RPM handle drawn at 0°C on the graph; it does not rewrite Stage 0 rising/falling temperature thresholds. Normal enabled stages are temperature/RPM points. Stage 11 is Advanced Stage Editor only (never a main-graph point); on qualified PHN16S-71 firmware that editor shows Stage 0–11, with independent CPU/GPU ceiling RPM fields editable from zero through factory maximum and structural terminal fields read-only. Keep the graph’s Y-axis factory-based and normal RPM edits bounded by the configured ceiling. Respect other models’ detected layouts. The Advanced Stage Editor opens from below the Firmware graph and edits the same table. On WMI-only systems, Custom offers CPU and GPU boost sliders in percent. Software curve settings apply only to the EC curve editor.

For PHN16-71 BIOS V1.20 / ZGRJ EC 1.05, Fans offers a separate read-only factory reference expander. Its performance mode and CPU/GPU selectors change only the preview.

### Window lifecycle and placement

- Dashboard (`ShowInTaskbar=true` when visible; hidden from taskbar when dismissed to tray) supports external foreground loss (including desktop/non-app clicks), Escape, close and tray toggle hide it, clearing any temporary `Topmost`. Internal tools, popups and dialogs do not count as external focus loss. Use the existing `WindowVisibilitySession` and nestable `AutoHideScope` for native dialogs.
- Independent feature windows use normal Z-order, taskbar (`ShowInTaskbar=true`) and Alt-Tab; no Dashboard owner, group-hide, or forced Dashboard reopening on close. Only one primary feature subwindow may be open alongside the Dashboard at a time: opening a different feature window closes the previous one (respecting unsaved-edit `Closing` cancellation), while opening the already active window brings it to the foreground. Child configuration and confirmation dialogs remain allowed. Dashboard and active feature subwindow visibility are synchronized centrally: hiding or minimizing the Dashboard hides the active subwindow (preserving unsaved edits) and restoring the Dashboard restores it, while closing a subwindow independently never closes the Dashboard and the native metrics overlay remains independent. Opening a tool keeps Dashboard visible and clears its Topmost. Reuse existing instances.
- Group A (Dashboard and feature windows) and Group B (Game Launcher / Game Tuning flyouts) are mutually exclusive via `FlyoutGroupCoordinator`: showing one group dismisses or hides the other.
- Tray menu has exactly two actions (**PreySense** to show and activate the Dashboard, and **Quit** to gracefully shut down). Tray left-click, double-click, keyboard activation, and **PreySense** always show and activate the Dashboard (never toggle it hidden); right-click opens the native menu. Second-instance activation shows Dashboard only. Automatic update checks change indicator state without activating windows.
- Dashboard uses WPF centered placement on first show and centers on the pointer's monitor when reopened from a hidden state. QuickGaming (Game Launcher / Game Tuning) centers on the foreground monitor. Other windows use native WPF `WindowStartupLocation`: `CenterScreen` for independent tools (retaining position on reactivation) and `CenterOwner` for owned dialogs.
- `WindowSystemShadow` enforces monitor work-area and DPI clamping without `WindowPlacement` coordinate tracking. Do not persist window coordinates or add positioning preferences. Overlay HUD positioning is independent.
- Mode toast and native overlay do not activate foreground. Explicit user actions alone request activation. Avoid opacity-down entrance fades that expose a bright native clear color; animate content rather than changing window geometry during hover.

### Dashboard and tools

The legacy WPF Dashboard has separate Tuning and Fans buttons. Rust combines them alongside Lighting, Games, Overlay and Settings. Keep active mode and hardware values prominent. When the GPU Mode section is available, it displays five tiles in this order: `Auto`, `Optimus`, `dGPU`, `iGPU Only`, `dGPU Only`. Each tile uses live capability state for enablement. Keep the existing tooltips for unsupported or temporarily unavailable actions. The clickable Dashboard Battery card is pinned above the navigation grid using the standard section shell, semantic battery icon, a middle dot before the charge percentage, and a telemetry pill grouping the power source and signed power (`0.0 W` precision, or `—` when unavailable) on the top row. A full-width read-only meter uses the shared slider track and fill below. The tooltip carries the longer battery status. Battery Details (`BatteryWindow`) uses the same meter and grouped, right-aligned readings; it preloads initial battery details, EC readings, and read-only `BatteryControl` firmware calibration status off the UI thread before `Show()` so `SizeToContent="Height"` and `WindowStartupLocation="CenterScreen"` size and center the window in one pass with no post-open jump or recentering, uses Title Case for window, section, and row labels, formats live power with `0.0 W` precision, hides unsupported readings and empty sections cleanly, includes a compact Battery Maintenance (`Battery Calibration`) section showing firmware-reported calibration state (enabling `Start Calibration` when firmware `uFunctionList` advertises Battery Calibration and AC power is connected, and switching to `Cancel Calibration` while active without fabricating progress bars), and includes no editable charge-limit controls. Tuning and Fans use the shared active performance mode: selecting a mode switches it through the existing centralized service, and external mode changes update every selector. On failure, restore actual state. Use the appropriate AC/battery profile; avoid duplicate writes or reapplying unrelated subsystems. Keep secondary preferences inline. Tuning Settings shows AC Adapter Power Limit where supported, without ACTP/register terminology or Default suffix. Lighting uses one unified Graphite Lighting window (`940` DIP wide across Keyboard, Turbo Key, Cover Logo, and Light Bar with `SizeToContent="Height"` bounded by the monitor work area) keeping the title bar, a header **Lighting Settings** action (`LightingSettingsWindow` hosting shared `PowerModeColors` and `BacklightTimeout`), primary physical-device tabs, and compact secondary underline workspace tabs (`Lighting`, `Effect Gallery`, `Animations`) fixed outside scrollable content; the keyboard **Lighting** workspace flows vertically from the full-width `RgbKeyboardLayout` preview (with `Padding="10"`, traced Predator key emblem, boxless media/power/Menu/Windows/Space icons, Copilot right-control key, `Alt Gr`, physical 4-zone boundaries, and directly clickable/hover-highlighted zones for 3/4-zone hardware plus a constant-height header for adjacent Paint/Erase/Demo Beat tools), to contextual Mode (`SliderKeyboardModeBrightness`, while Power Mode colors live in `LightingSettingsWindow`), Hardware/Software effect (with per-zone `SliderZoneBrightness` when `Sync All Zones` is off), and `Colors` controls (expanded `164×164` wheel and swatches shown for `Static Color` with `Fill All`/`Clear`, and for **Ripple Across** / **Zone Flash** with **Auto Color (Rainbow)** instead of paint actions, while hiding `Colors`, `Color 1`/`Color 2`, explanatory prose, and animation speed on typing/music effects), automatically persisting settings via `preysense.json`; secondary devices (`Turbo Key`, `Cover Logo`, and `Light Bar`) share `SectionSecondaryDevice` with a compact physical device `SecondaryDevicePreview` header (device icon/title without a redundant mode badge), a consolidated `Lighting Mode` selector (`Mode`, `Sync With Keyboard` where supported, `Static`, native effects, `Off`), 5% brightness sliders, and shared `ColorEditorPanel` / per-LED controls gated to actual device capabilities (preserving independent settings when synced or turned off); **Effect Gallery** presents a curated responsive card grid lazily initialized on first visit with Search, theme-aware category pills paired with **Edit as Animation** on the right, independent favorites, and viewport-bounded thumbnails that pause when hidden; **Animations** lazily initializes on first tab visit and reveals compact starter actions (`New`, `From Starter`, `Import`) when empty and a structured document toolbar -> full-width canvas + Paint/Erase/Undo/Redo/**Play**/**Pause** toolbar -> horizontally mouse-wheel-scrollable and drag-and-drop-reorderable `Frames` strip (`+` / Duplicate / instant neutral-icon Delete / `...` with `Duplicate Frame Shifted One Key`, highlighting the active playing frame outline during playback) -> balanced `Selected Frame` (`Hold`, `Fade`, `Music Sync`, `Typing Effect Overlay`, `Move Earlier`/`Move Later`, `Apply Times to All Frames`) & shared `Brush` (`ColorEditorPanel` + `Capture Keyboard Frame`) editor when populated. Overlay (`MetricsWindow`) uses its existing two tabs, omits redundant master-toggle description prose, styles its live CPU PL1 marker subtly (`TextMutedBrush` at `0.65` opacity), and collapses `LiveCpuReason` / `LiveGpuReason` when unknown active throttle flags are present instead of displaying `No Active Limit` or `Other`; Games has an anchored library settings popover. Settings' first card contains Run on Startup, Language, Theme and Check for Updates frequency (On Startup, Daily, Weekly, Never), and provides equal Check for Updates and Quit PreySense actions without a duplicate version footer. UpdateWindow owns the explicit update lifecycle and renders release notes as native WPF content.

## 4. Games

All stores are first-class sources: Steam, Epic Games, GOG and Xbox; Standalone is separate. Import from All Stores discovers independently. Store identity is independent of artwork provider. Use the shared launch and game-session services, not a separate launcher backend.

### Library and artwork

Games uses a single-row toolbar (`Search Games | Sort | Import | Add Game | Settings`) without a game count. The empty library state uses a soft accent-tinted gamepad icon, primary title `Your library is empty`, secondary store-aware guidance, and primary Add Game with secondary Import actions. Its library settings gear opens a compact, right-aligned popover anchored to the toolbar, without resizing the Games window or changing the number of visible rows. Use the existing popup colors, Glass backdrop, 150 ms fade and 4 DIP slide, respecting reduced motion. Dismiss on Escape, outside click, gear toggle or window deactivation. The masked SteamGridDB API key `PasswordBox` (`RoundedPasswordBoxStyle`, 6 DIP radius) auto-persists on edit/blur/dismiss without Save/Clear buttons, alongside Clear Cache.

### Shared Game UI Rule

Games, Game Launcher, Game Configuration, and Game Tuning use the same `PortraitGameCard` and artwork resolver. Games opens at 920 DIP wide with content height sized for **three complete rows × five columns** of portrait covers, whole-row scrolling, Launcher-matched row geometry (viewport ends in the gap after the last visible row so a fourth cover never peeks), a normal Auto scrollbar, and a work-area fallback that shows fewer complete rows rather than clipping a partial row. Game Launcher opens at 576 DIP in Rust with three columns, fits up to two complete rows before scrolling and stays within the monitor work area. Both virtualize by row with a 2:3 aspect ratio, 12 DIP spacing, and 10 DIP corners: Games uses 165 × 248 DIP cover slots, and the Rust Game Launcher uses 174 × 261 DIP cover slots (3 × 174 + 2 × 12 = 546 DIP content width across the 576 DIP window). Short rows keep their column widths. Launcher centers every incomplete row. Configuration and Tuning use the same component in compact preview mode.

Cards overlay up to two lines of white, 16 DIP SemiBold Segoe UI Variable Display (Segoe UI fallback) at the bottom of the cover, with 12 DIP side and bottom insets. A gradient across the lower 44% provides contrast. Titles beyond two lines use an ellipsis and a full-title tooltip. Left-clicking the cover launches the game; right-clicking the card opens Game Configuration directly. Hover reveals Configure at the top right with a subtle outline, and keyboard or controller focus adds a 2 DIP accent outline. Favorite stays independent at the top left. Preview mode uses the same cover and placeholder without interactive overlays.

Portrait-card contexts show only portrait covers. Prefer 2:3 artwork at 600 × 900 or higher resolution, cropped uniformly where needed. Resolve a valid user-selected cover first, then trusted SteamGridDB, official Steam and verified storefront portraits. Use a SteamGridDB icon, a Steam client icon, an executable icon, or the generic gamepad in that order when no cover is available. Center fallback icons at a small size inside the same placeholder and never upscale them to fill the card. Preserve manually selected files and keep existing covers when refresh finds only smaller artwork, an icon, or no match. After Dashboard startup, warm locally cached covers for the first Games screen and favorites without provider requests. All four views share a bounded cache of frozen, DPI-sized bitmaps. Realized cards load first, refresh keeps artwork visible while it runs, and replacement invalidates only the affected paths.

Games sorts by Last Played by default. Other options are Name (A–Z), Name (Z–A), Store, Favorites and Recently Added. Favorites sorts favorite games first, then by name. Store sorts by store then name. Last Played records successful activation. Game Launcher prioritizes recently played games.

### Game Launcher and Game Tuning

Predator Key + G toggles the same on-demand surface: Game Launcher when idle, Game Tuning during a managed game. Preserve Predator tap and ordinary G input. Escape dismisses; restore valid game focus when appropriate. Exclusive fullscreen may require Alt+Tab. Controller input operates only while the supported surface is active.

Launcher uses 16 outer content margin and 12 grid spacing, three columns, the Games search style, and aligned search/grid edges even with scrolling. Keep balanced bottom spacing. When the library is non-empty, opening Game Launcher via Predator/Nitro + G focuses Search Games with the caret ready for typing (without a bright cyan focus ring), and Down Arrow moves focus directly to the first game card; Ctrl+F also focuses search. No unnecessary launch buttons, slogans or persistent card borders.

Game Tuning uses a compact artwork thumbnail, game name and Enable Game Profile switch. In Rust, reuse the mode editor for Performance Mode, CPU Boost, CPU Power Limits, CPU Frequency, GPU Power Limit and Fan Control where supported. A disabled override shows only its label and switch. The selected mode supplies the effective value without displaying it. Custom fan control uses that mode’s cooling profile. Keep disabled profiles launchable and preserve their saved values.

Temporary edits belong to the active game session. **Save to Game Profile** persists the game’s own overrides and mode selection without modifying the underlying mode. Restore the pre-game state on exit and reject edits from a previous session after a game switch.

### Game Configuration

Modeless, owned by Games, with General / Performance tabs. Footer: equal Remove Game and Save actions, no Launch.

| Tab | Content |
|---|---|
| General | Display Name with inline 34 × 34 DIP Refresh artwork icon button (8 DIP gap); Artwork (88 × 132 DIP 2:3 `PortraitGameCard` preview on the left, with inline status only while refreshing or on failure; no redundant heading or persistent provider label); Game Executable (34 DIP); separate collapsible `Launch & Detection Settings` card (collapsed by default) containing Launch Arguments, Working Directory, Launch Target, Additional Executables, and Run as Administrator. In Rust, `Install Directory` and its `Open Folder` button are omitted from the UI. |
| Performance | Enable Game Profile; performance mode; collapsible CPU Boost, CPU Power Limits (PL1/PL2 sliders with editable wattage and Tau slider), GPU Power Limit, and Fan Control (`Auto`/`Max`/`Custom` when enabled, inheriting mode fan settings when disabled) overrides |

Automatically detect only one primary executable; additional paths are manual and deduplicated. Launch Target displays/follows Game Executable unless an explicit override or store-specific target exists. Do not persist redundant path values. Working Directory is automatically resolved when no explicit override is configured, preserving custom values without conflating Install Directory with Working Directory. Artwork Browse selects a custom image, Refresh retrieves automatic artwork and Reset clears the custom override. Disable Game Profile collapses tuning settings but preserves values and never hides the game or prevents launching.

## 5. Performance overlay

Overlay appearances default to Match Application (following the active application theme) and are independent of application themes: Match Application, Dark, Light, Grey, Predator, Cyberpunk, Terminal, Nord, Mocha, Amber, Ice and Minimal. Dark is true-black. Minimal makes the panel transparent and preserves saved opacity for other appearances. Overlay Settings omits the redundant sample preview and uses a widened theme dropdown (`DropdownMinWidth >= 220` DIP) so Match Application and all six translations render without clipping. The live overlay uses actual measurements.

The live HUD overlay is strictly click-through (`WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`): interactive drag-to-move, mouse-wheel zoom, and middle-click reset are intentionally removed. The Overlay Settings `Appearance` tab owns placement and scale via the 3 × 3 position anchor grid, X/Y offset fields, and `HUD Scale` slider (5% step).

Use separate CPU cyan and GPU violet for graph traces and matching metric values; shared plots distinguish GPU with a dashed line in both orientations. Keep FPS/frametime immediate. Do not use decorative polling or force GPU wakeups to render UI. Preserve native overlay rendering and demand-driven monitoring.

## 6. Motion

Use `Motion` for shared feedback and `WindowTransition` for window content. Apply state immediately; animate only its presentation. Honor `SystemParameters.ClientAreaAnimation`. One-shot, interruptible animations only; no perpetual effects. Use ease-out for entry/hover/selection fade, ease-in-out for segmented movement and ease-in for hide. Optional 0.97 press scale must not compete with color feedback or change hit targets.

| Interaction | Duration |
|---|---:|
| Press | 85 ms |
| Hover/color | 120 ms |
| Toggle/underline fade | 150 ms |
| Dropdown entrance | 150 ms |
| Content reveal | 165 ms |
| Window entrance | 185 ms |
| Window hide | 120 ms |

`Motion.Background` owns a single color transition (brush opacity baked into alpha); commit the authoritative theme brush before clearing the animation clock. Guard against stale completions and restart from the currently displayed color. Do not stack XAML opacity effects on the same animated surface. Keep geometry stable and live telemetry, hardware actions and theme changes responsive.

## 7. Maintenance and review

- **Hardware Diagnostics**: Organize `DiagnosticsWindow` into collapsible `Expander` sections (`System Information` expanded by default; `CPU & Power Limits`, `GPU & Display`, `Fans & Thermal`, `Battery & AC Adapter`, `Lighting & Embedded Controller`, and `Initialization Failures` collapsed by default, with `Initialization Failures` auto-expanded when failures exist). Preserve section expansion state across refreshes. Display CPU limits and captured factory defaults in tables with shared, right-aligned PL1 and PL2 columns and individually selectable values. Use typographic emphasis for hardware readings that differ from the configured value and the themed selected surface for the active factory mode. Keep the collection time and Refresh fixed above the scroll region. Display information covers the built-in laptop panel only and shows its ID, current refresh rate, and supported refresh rates when known. Present one brightness and one backlight timeout, showing the configured value alongside the observed value when they differ. Keep raw register identifiers in the generated report, use one full-width Generate Report footer action, keep `Logging` accessible, and clamp window height to monitor work-area bounds with vertical scrolling.
- **Lighting color editing**: Reuse one color wheel and compact numbered color selectors, with the existing selected-tab underline. Show exactly the number of manual color inputs supported by the effect, from zero to four, without a palette-size toggle. A single color uses the wheel directly; multiple colors use compact selectors. Auto Color is an alternative to manual palette editing. Do not expose ineffective controls on native effects.
- **Effect to animation**: Offer Edit as Animation on compatible Effect Gallery cards, with bounded capture durations. Render independently of the live effect, open a uniquely named editable animation in the existing timeline, and keep live audio/typing and firmware effects out of the conversion path.
- **Lighting Brightness Sliders**: Standardize all lighting brightness sliders (four-zone keyboard, shared Mode lighting, cover logo, and extended devices such as Turbo Key and Dynamic Bar) on **5% increments** (`SmallChange=5`, `LargeChange=5`, `TickFrequency=5`, `IsSnapToTickEnabled=True`). Preserve native 25% Fn key increments and full 0–100% precision internally so saved values and hardware readbacks are not rounded until the user adjusts a slider.
- **Slider Interaction Standards**: All sliders must provide immediate visual feedback during dragging—numerical labels, input fields, previews, graphs, and dependent UI elements must reflect the current draft value immediately rather than waiting for mouse release. Debounce or defer hardware operations, expensive calculations, and configuration persistence until commit, prevent stale async operations from overwriting newer user selections, and maintain consistent behavior across mouse, keyboard, and numerical input.

Use `AGENTS.md` for engineering rules, the Frontend README for ownership conventions, the Localization README for resources, `docs/configuration_json.md` for persistence, and `docs/engineering-references.md` for upstream research. Do not duplicate those documents here. Preserve hardware safety, session restoration, debounced writes and deterministic cleanup.

Scale review to the change. A label or styling edit needs a focused build/visual check; shared controls and behavior changes warrant relevant regression tests. Inspect representative Dark, Light and Glass surfaces, localization, DPI, input states and layout as affected. Do not repeat comprehensive captures or performance benchmarks for unrelated edits. Record observed defects and actual verification limits. Update this document when a deliberate design decision changes; remove superseded rules instead of appending development history.

## Current CPU power, fan graphs, Games library and screenshot conventions

PL1 and PL2 use the same shared slider interaction in mode tuning, Game Configuration and Quick Tuning: 5–250 W, 5 W drag snapping, 1 W keyboard/stepper/manual entry, immediate visual draft and committed hardware updates. Preserve nullable inheritance and genuine factory readings. Do not impose a PL2 ≥ PL1 UI restriction or change GPU slider behavior.

### Fan graphs

- Software and Firmware graphs use a fixed **0–100 °C** horizontal axis. Do not reintroduce a 30 °C floor or dynamic left-axis expansion.
- **Software:** the first point is freely editable (temperature and RPM/percent). Render a visual lead-in from 0 °C to the first point at that point’s configured duty. This is not a separate Firmware-style stage and must not show an “Initial” label or marker.
- **Firmware:** Stage 0 is a hardware lead-in shown as a 0 °C handle that is vertically editable only. Do not rewrite EC rising/falling temperature thresholds merely to reposition that handle. Normal stages 1–10 appear on the graph; **Stage 11 ceilings stay in the Advanced Stage Editor only**.
- Keep normal point-value tooltips. Do not add Stage 11 footer explanations on the main Firmware graph.

### Games library

- Default Games window sizing fits **exactly three complete rows of five** 2:3 portrait covers (content-based height, Launcher-matched row slots). Prefer whole-row scrolling with a normal Auto scrollbar. On smaller work areas, fit fewer complete rows rather than clipping a partial row. Preserve card dimensions, spacing, virtualization and artwork.
- `PortraitGameCard` must not show a card-level hover tooltip. Keep hover animations, favorites, icon-only action-button tooltips, and `AutomationProperties.Name` for screen readers. Do not add replacement hover labels or overlays.

For public screenshots, prefer Graphite with authentic live readings and a genuine green charging battery bar when charging. Use actual artwork in the Games and Game Launcher cards, not blank or gradient-only placeholders. Use current native application captures, sanitized data, and isolated demonstration entries only when needed. Do not change the application to make a screenshot look better.
