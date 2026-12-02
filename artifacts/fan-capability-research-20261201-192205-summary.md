# PHN16S-71 Fan Capability Research — 2026-12-01

External cooling: IETS GT600 @ 1000 RPM. Thermal abort threshold CTMP/GTMP 88°C.

## Absolute native RPM (stages 0–10 overridden; Stage 11 immutable)

| Target CPU/GPU | Actual | Notes |
| --- | --- | --- |
| 800/753 | 1972/1904 | Non-zero sub-~1.5k undershoots / EC floor behavior |
| 1200/1129 | 1536/1375 | Approaching |
| 1600/1506 | 1590/1495 | Accurate |
| 2000/1882 | 1976/1860 | Accurate |
| 2400/2259 | 2351/2234 | Accurate |
| 3000/2824 | 2771/2636 | Good |
| 4000/3765 | 3170/3120 | Did not fully reach in settle window |
| 6800/6400 | 3529/3500 | Idle thermal/power headroom limited |

## Minimum continuous stable RPM

- CPU ≈ **1981 RPM**
- GPU ≈ **1331 RPM**

## Zero-RPM

- Stop: CPU/GPU ≈ **2.2 s**
- Restart: ≈ **6.4 s**
- Startup observed ≈ **465 / 471 RPM**
- Both fans restarted successfully

## Direct EC Boost vs WMI

- Direct ERAM write avg ≈ **0.03 ms**
- WMI SetFanControl avg ≈ **32.6 ms**

## Hybrid below-factory (zero/low baseline + Direct EC 0%)

- Factory mid-curve S3 = 2350/2350
- Hybrid base 1981/1550 → actual **1987/1533** (below factory)
- Independent absolute want 2781/1850 @ 17%/6% → actual **2789/1884**

## Implementation follow-through

- Native: no Temperature Smoothing UI; factory-aligned filter flags
- Software Custom curves on hybrid-capable hardware: absolute `0..Max` via `BuildAbsoluteHybridBaseline` + Direct EC Boost
- v3.3.0 remains unpublished pending final verification
