# Overlay Design References & Presets

The 12 built-in presets in `preysense-overlay/src/presets.rs` are inspired by real-world public overlay design files (reference files downloaded for research only into ignored `.artifacts/dev/overlay-refs/`; zero third-party fonts, atlases, or `.ovl` binaries are redistributed in this repository).

Every preset compiles strictly down to existing `OverlayPreferences` fields (no `SchemaVersion 5` breaking changes, lossless `SchemaVersion 4` rollback export).

## Reference Sources

| Source | Downloaded Design Files | Observed Design Traits |
| --- | --- | --- |
| **Huffdee RTSS Overlays** (`realHfde/Huffdee-RTSS-Overlays-and-Rainmeter-Skins`, MIT) | `overlays/laptop/{island,minibar,notch,card}/dark/2560x1600/*.ovl` | Laptop-focused CPU/GPU Temp, Usage, Power + FPS; `#0A84FF` / `#BF5AF2` / `#30D158` on dark pill/notch/minibar/card silhouettes |
| **Slick Overlay for RTSS** (`HeyOkay/Slick-Overlay-for-RTSS`, MIT) | `overlays/SlickOverlay_{Single_Line,Compact_2x2,Vertical_Panel,Wide_3_Rows}.ovl` | Frosted-glass aesthetic, GPU/CPU Usage/Clock/Power/Temp + RAM, `250 ms` feel |
| **AdvancedGaming RTSS Overlays** (`advanced03/AdvancedGaming-RTSS-Overlays`) | `Advanced.ovl`, `AdvancedModern.ovl`, `Overwatch.ovl`, `Xbox.ovl` | Classic `0x80000000` (50%) stacked benchmark panel and `#1C3868`/`#9AC8FD` minimal top-left strip |
| **MangoHud** (`flightlessmango/MangoHud`) | `data/MangoHud.conf`, `data/presets.conf` | Horizontal bar (`background_alpha=0.55`, `round_corners=0`), vertical side panel with graphs, FPS-only preset |
| **CapFrameX / Intel PresentMon** | Public HUD conventions | Transparent OLED minimal with crisp outlines; vertical analytical card with utilization/power sparklines and PerfCap/throttle reason |

## Built-In Presets (3×4 Gallery)

| Preset | Source | Orientation | Anchor | Theme | Bg % | Radius | Shading | Graphs |
| --- | --- | --- | --- | --- | ---: | ---: | :---: | --- |
| PreySense Default | PreySense | Horizontal | Top-Left | MatchApplication | 100 | 6 px | Off | — |
| RTSS Classic | `AdvancedModern.ovl` | Vertical | Top-Left | Amber | 50 | 0 px | Off | — |
| MangoHud Bar | `MangoHud.conf` | Horizontal | Top-Left | Dark | 55 | 0 px | Off | — |
| MangoHud Panel | `MangoHud.conf` | Vertical | Top-Left | Grey | 65 | 4 px | Off | Usage, Power |
| OLED Minimal | CapFrameX | Horizontal | Top-Left | Minimal | *(saved)* | 0 px | Off | — |
| PresentMon Card | Intel PresentMon | Vertical | Top-Left | Ice | 82 | 8 px | On | Usage, Power |
| Dynamic Island | `laptop_island.ovl` | Horizontal | Top-Center | Dark | 82 | 16 px | On | — |
| Minibar | `laptop_minibar.ovl` | Horizontal | Top-Left | Dark | 68 | 10 px | Off | — |
| Notch | `laptop_notch.ovl` | Horizontal | Top-Center | Dark | 90 | 12 px | On | — |
| Slick Line | `SlickOverlay_Single_Line.ovl` | Horizontal | Top-Center | Nord | 58 | 8 px | On | — |
| Slick Compact | `SlickOverlay_Compact_2x2.ovl` | Vertical | Top-Right | Nord | 72 | 6 px | On | — |
| Overwatch Strip | `Overwatch.ovl` | Horizontal | Top-Left | Ice | 75 | 2 px | Off | — |
