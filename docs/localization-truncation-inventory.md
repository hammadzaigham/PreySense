# Localization truncation inventory (pre-redesign)

Captured before the comprehensive UI redesign. **Do not redesign layouts here** — use this as the control inventory input.

**Method:** `Strings.resx` + culture files (especially fr-FR, es-ES, tr-TR, hi-IN) vs XAML on MainWindow, Settings, Games, Mode, Keyboard, Overlay.

**Tile width note:** MainWindow ≈ 500px with content inset 14px; performance tiles are a 5-column `UniformGrid` → ~88–94px label width; GPU tiles often 4-column → ~115px.

## Highest-risk controls

| Control / location | English | Longest translation | Language | Available width | Wrap / ellipsis | Recommended minimum |
| --- | --- | --- | --- | --- | --- | --- |
| Mode tile Quiet · MainWindow | Quiet | Silencieux | fr-FR | ~88–94px | Ellipsis | 2-line wrap or fewer columns; ≥10 Latin chars @ 11.5pt |
| Mode tile Balanced · MainWindow | Balanced | Equilibrado | es-ES | ~88–94px | Ellipsis | Same as Quiet |
| Mode tile Auto (GPU) · MainWindow | Auto | Otomatik | tr-TR | ~88–115px | Ellipsis | Min ~72px label or icon + tooltip |
| Mode tile Performance · MainWindow | Performance | Rendimiento | es-ES | ~88–94px | Wrap | Allow 2 lines; avoid fixed 60px height if 3 lines needed |
| Footer Overlay · MainWindow | Overlay | Superposition | fr-FR | ~155px (−icon) | None | Icon above text or shorten |
| Footer Fans · MainWindow | Fans | Ventilateurs | fr-FR | ~155px | None | Same |
| Footer Quit · MainWindow | Quit | बाहर निकलें | hi-IN | ~155px | None | Extra padding for Indic; consider icon + tooltip |
| Display status chip · MainWindow | (runtime) | (mode strings) | varies | MaxWidth 300 | Ellipsis | Tooltip with full string or 2-line wrap |
| On Battery dropdown · Settings | On Battery | Sur batterie | fr-FR | Combo 160px | Label Wrap | Combo ≥180–200px for translated profiles |
| Language selector · Settings | Language options | Basitleştirilmiş Çince | tr-TR | Dropdown 150px | None | Min dropdown ≥200px |
| USB Power-Off Charging · Settings | USB Power-Off Charging | Carga USB con el equipo apagado | es-ES | Flex vs slider | Wrap | Stack label above slider ≤480px |
| Lighting Settings action · Settings | Lighting Settings | Ajustes del modo de iluminación | es-ES | Flex | Wrap | Keep full string readable vs chevron |
| Fan Settings action · Settings | Fan Settings | Paramètres des ventilateurs | fr-FR | Flex | Wrap | Same; FR often ~2× EN |
| SteamGridDB row · Settings | SteamGridDB API Key | SteamGridDB API Anahtarı | tr-TR | Field 165px | Wrap | Stack label above field on narrow widths |
| Games sort combo · GamesWindow | Steam / Custom | Steam / Personalizado | es-ES | 136px | None | ≥180px or tooltip |
| Game card subtitle · GamesWindow | (mode/subtitle) | translated modes | varies | MaxWidth 135 | Ellipsis | Raise max width with card column |
| Context menu Launch as Admin · Games | Launch as Administrator | व्यवस्थापक के रूप में लॉन्च करें | hi-IN | Auto | None | Min menu ~280px for HI |
| Overlay H/V position · OverlaySettings | Horizontal/Vertical Position | Position horizontale/verticale | fr-FR | ~50% of 520px | Wrap | Stack vertically under 520px |
| Overlay metric switches · OverlaySettings | Show CPU/GPU Metrics | Afficher les mesures CPU | fr-FR | Flex vs switch | Wrap | Full-row height; avoid 2-up |
| Mode footer Reset/Apply/Save · ModeSettings | Reset / Apply / Save | Réinitialiser / Appliquer / Enregistrer | fr-FR | 3-col grid | None | Grow height with wrap or icon+label |
| PL1/PL2 value rows · ModeSettings | Sustained Long Power [PL1] | Puissance continue [PL1] | fr-FR | Value 72px | Wrap | Title block then value row |
| CPU Boost dropdown · ModeSettings | CPU Boost | Impulso de CPU | es-ES | MinWidth 220 | Wrap | Match dropdown to translated ACPI labels |
| Lighting mode combo · KeyboardWindow | Lighting Mode | Mode d’éclairage | fr-FR | Combo 210px | Label none | Label wrap; items ≥210px |
| Device lighting tabs · KeyboardWindow | device DisplayName | FR lighting copy | fr-FR | Equal columns | Wrap | Cap tabs/row or horizontal scroll |
| Keyboard/Logo switcher · KeyboardWindow | Logo | Logotipo | es-ES | ~50% width | None | Half-width must fit 8–12 chars + icon |

## Localization IA constraints (permanent redesign rules)

1. **Design to the longest supported translation, not English.** Treat fr-FR / es-ES as length drivers (~1.4–2.1×); hi-IN for glyph width and menus.
2. **Prefer star/flex label columns + min-width controls** over fixed 110–160px combos.
3. **Do not rely on CharacterEllipsis for primary affordances** (mode tiles, footer nav, sort). Prefer wrap, icon+short label, or tooltip.
4. **Fixed window widths + NoResize amplify clipping** — raise minimum width, allow vertical growth, or stack label above control.
5. **Side-by-side paired settings** (overlay H/V position, dual combos) should collapse to a single column below a breakpoint.
6. **Do not add more languages until this redesign lands.** The RESX architecture already supports expansion afterward.

## Out of scope for layout (intentional)

- Overlay on-screen abbreviations (`Usg`, `Tmp`, `Clk`, `FPS`, `CPU`, `GPU`, `RPM`, units)
- Brand name `PreySense` in titles and tray
- Internal `DiagnosticMessage` / `AppLogger` English diagnostics
