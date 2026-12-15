# ZBJ-KQ EC 1.08 (`PHN16S-71`) — Native EC iGPU-Only (`VGAF`/`UMAS`) & Additional EC Capabilities

**Target Hardware & Firmware:** Acer Predator Helios Neo 16S AI (`PHN16S-71`)  
**EC Firmware:** `ZBJ-KQ EC 1.08` (`C:\Windows\Firmware\BIOS_V1.26.fd` @ `0x1E6B50..0x20EB50`, 160 KB `0x28000` bytes: Common `C:` + `B0..B3`; ITE `IT5570` 8051)  
**Live ACPI Tables (`HKLM\HARDWARE\ACPI`):** `DSDT` (`00000002`, 512,018 B), `SSDG` (`00001000`, 20,131 B), `SSDJ` (`00001000`, 37,087 B, `WMID`/`APGe`), `SSDK` (`00000002`, 34,703 B, `RP09` PXP), `SSDO` (`00001000`, 26,025 B, `PXSX`/`NVOP`/`NVJT`)  
**Related:** [ec-xram-0x054e-research.md](ec-xram-0x054e-research.md), [gpu_switching_and_dds.md](gpu_switching_and_dds.md), [hardware_wmi_and_services.md](hardware_wmi_and_services.md)

---

## 1. Native EC iGPU-Only (`XRAM 0x054E` Bit 4 `VGAF` & Bit 6 `UMAS`)

### 1.1 Confirmed Bit Ownership & Lifecycle

In `DSDT` `Field(ERAM)` (`0x341DE..0x341ED`, mapped at host physical `0xFE800500..0xFE8005FF` = EC `XRAM 0x0500..0x05FF`), `EC[0x4E]` (`XRAM 0x054E`) contains:
- **Bit 4 (`0x10`, `VGAF`)**: dGPU active/awake flag.
- **Bit 6 (`0x40`, `UMAS`)**: UMA/iGPU-only SKU flag.

Exhaustive disassembly of all 128 KB of `ZBJ-KQ EC 1.08` and all live ACPI tables (`DSDT` + `SSD1..SSDU`) establishes:

1. **`UMAS` (`0x054E` bit 6) has zero writers anywhere in EC or ACPI:**
   - Declared in `DSDT` `Field(ERAM)` (`0x341ED`) and `External` in `SSDG` (`0x8DB`), with **0** ASL reads or writes across `DSDT` and `SSD1..SSDU`.
   - Never written in `ZBJ-KQ EC 1.08` (all 16 real `MOV DPTR, #0x054E` sites were audited; only `B0:ABCB` clears `ESID[3:0]`, `B0:BE9F` clears `EDTS` bit 5, and `B1:9200` sets `VGAF` bit 4).
   - `UMAS` is an unpopulated/compile-time UMA-SKU flag and **must not be assumed writable or toggled at runtime**.
2. **`VGAF` (`0x054E` bit 4) is set once in EC and dynamically toggled by ACPI dGPU power transitions:**
   - **EC writer (`B1:9200..9210` / `0x11200`):** Inside `B1:91D5` (called via trampoline `C:6992` from `B0:B286`), once `XRAM[0x010D]` counts down to `0`, EC sets `EDTS` (`0x054E |= 0x20`) and sets `VGAF` (`0x054E |= 0x10`) if `0`. **No EC instruction ever clears `VGAF`.**
   - **ACPI writers (`SSDK` & `SSDO`):**
     - `SSDK` (`\_SB.PC00.RP09` PowerResource): `_ON_` (`0x3DCE`) sets `\_SB.PC00.LPCB.EC0.VGAF = One` (and asserts `EC0.Q29D = 1`, `E3CS = 0xD1`, `E3DT = 0x05`); `_OFF` (`0x4094`) sets `\_SB.PC00.LPCB.EC0.VGAF = Zero`.
     - `SSDO` (`\_SB.PC00.RP09.PXSX`): `GC6I` (`0x0F3F`, enter GC6/D3cold) sets `EC0.VGAF = Zero`; `GC6O` (`0x0FCE`, exit GC6) waits for `PXSX.NVID == 0x10DE` and sets `EC0.VGAF = One`.
3. **EC readers of `VGAF` and `UMAS` (`B0:F4AF` and `B1:921E`):**
   - **`B1:921E` (`0x1121E`):** Checks `XRAM[0x0500].0` (skips if 1), then checks `UMAS` (`0x054E.6`) and `VGAF` (`0x054E.4`). If `UMAS == 1` **or** `VGAF == 0`, it clears `GTMP` (`XRAM[0x0559] = 0`) before calling `0x958E` (`CTMP` read) and fan control (`0x95FB`/`0x964E`).
   - **`B0:F4AF` (`0x0F4AF`, called from `B0:B292`):** Checks `UMAS == 1`, `VGAF == 0`, or `XRAM[0x0540].7 == 0`. If any holds, `B0:F4CF` zeroes `GTMP` (`0x0559`), `0x08E4`, and `0x0247`, skipping the GPU thermal-trip check (`0x01E9` / event `0x1A`).
   - **Effect:** `VGAF == 0` tells the EC that the dGPU is powered off / in RTD3/GC6 so the EC suppresses `GTMP` and avoids waking the dGPU.
4. **`XRAM[0x0A0C]` is NOT a mirror of `0x054E`:**
   - Cleared to `0` at `B0:AB91`, bit 3 cleared at `B0:BEA6` (sleep/power-down cleanup), bit 4 set/cleared at `B1:DC55`/`B1:DCC7` based on `0x0B16.0` (USB-C/PD). Zero reads/writes link it to `VGAF` or `UMAS`.

### 1.2 Acer WMI/ACPI MUX Support & GPU State Matrix

- **No native UMA-only WMI/ACPI mode on `PHN16S-71`:**
  - `SSDJ` `WMBH` (`0x7D55`, `AcerGamingFunction`) routes `SetGamingMiscSetting` / `GetGamingMiscSetting` (`0x02`) through `WSMI` (`0x39F8`) -> `WSSP = 0xD0` (`SMI 0xD0`) -> Insyde NVRAM display-mode byte (`1` = Optimus, `2` = NVIDIA GPU only / dGPU Only, `3` = Automatic / DDS).
  - `SSDO` `MXDS` (`0x62E0`) toggles display MUX GPIO `DMMP`; `MXDM` (`0x6355`) queries `\_SB.NVDP` or invokes `IOB2 = 0x7C` for DDS. Neither exposes a firmware UMA-only / dGPU-disable mode.
- **State Distinction:**

| State | `GetGamingMiscSetting(0x02)` | `XRAM[0x054E]` (`VGAF`/`UMAS`) | `GTMP` (`0x0559`) | Distinguishing Behavior |
| :--- | :---: | :---: | :---: | :--- |
| **Optimus** (dGPU awake) | `0x0100` (byte 1 = `1`) | `VGAF=1, UMAS=0` (`0x30`) | Live GPU °C | iGPU drives panel; dGPU active |
| **Optimus / Auto** (dGPU RTD3/GC6) | `0x0100` / `0x0300` | `VGAF=0, UMAS=0` (`0x20`) | `0x00` | ACPI `_OFF`/`GC6I` cleared `VGAF` |
| **Advanced Optimus** (dGPU active) | `0x0300` (byte 1 = `3`) | `VGAF=1, UMAS=0` (`0x30`) | Live GPU °C | DDS switched panel to dGPU |
| **BIOS dGPU Only** | `0x0200` (byte 1 = `2`) | `VGAF=1, UMAS=0` (`0x30`) | Live GPU °C | iGPU absent after POST; MUX on dGPU |
| **Windows-disabled NVIDIA** | `0x0100` / `0x0300` | `VGAF=0` if `_OFF` ran, else `1` | `0x00` if `VGAF=0` | `Win32_VideoController` `ConfigManagerErrorCode == 22` (disabled); not a firmware UMA mode |

- **Live Read-Only Verification (`PHN16S-71`, idle on AC, `Automatic` / DDS):**
  - `GetGamingMiscSetting(0x02) = 0x00000300` (`Automatic`), `0x0B = 0x00000100` (Mode 1).
  - `XRAM[0x054E] = 0x20` (`ESID=0`, `VGAF=0`, `EDTS=1`, `UMAS=0`), `GTMP (0x0559) = 0x00`, `XRAM[0x0A0C] = 0x08` (via read-only `IOCTL_PHYS_READ` `0x80006498`).

---

## 2. Additional Verified EC Capabilities (Diagnostics Candidates)

| Capability | EC XRAM / ERAM Offset | Format / Units | Confirmed Firmware Evidence | Live Read-Only (`PHN16S-71`) | Unestablished / Caveats |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **EC-requested CPU `PL1` / `PL2`** | `0x0514..0x0515` (`PL1H/L`), `0x0516..0x0517` (`PL2H/L`) | 16-bit **BE**, `0.125 W` LSB (`1/8 W`) | Written by `B0:9A62..9D04` & `B1:9B78`; forwarded to PECI at `B2:E939..E964` (`Tau = 0x21` PL1, `0x00` PL2). | `PL1 = 0x02D0` (`90.0 W`), `PL2 = 0x0500` (`160.0 W`) | Enforced CPU limit may differ if OS/DPTF/MSR `0x610` overrides PECI; multi-byte `ERAM` reads can tear without retry-until-equal. |
| **Hybrid-power / PECI limit (`0x05A4`)** | `0x05A4..0x05A5` | 16-bit (packed `& 0x1F` at `B2:E926`); also written by `B3` ACTP path | Updated in `B1:9C2A` hybrid step-down and `B3` ACTP switch; sent to PECI at `B2:E91C..E930`. | Live: `0x0918` at `ACTP=0x08`, `0x0A78` at `ACTP=0x07` (restored) | Moves with ACTP; host MSR `0x65C` did not follow. Exact PECI domain vs PSYS still open — see §5. |
| **Battery over-discharge throttle** | `XRAM 0x013C` bit 5 (`0x20`) | 1-bit flag | Set at `B1:9CD5..9DF7` when `\|MCUR\|` > `7840`/`8957 mA` (50 samples); cleared below `7300 mA` (`ESID[0]=0`). | Not in `ERAM` (`0x0500..0x05FF`) | Requires `EC2I` (`0x2E`/`0x2F`) to read `0x013C` (outside `ERAM` MMIO). |
| **AC adapter ID & wattage (`ACTP`)** | `0x056D` (`ACTP`), `0x012E..0x012F` (wattage) | `ACTP`: enum `0..12`; `0x012E..0x012F`: 16-bit **BE** Watts | `B1:F8C7..F958` maps `ACTP`: `0->65W`, `1->90W`, `2->135W`, `3->65W`, `4->45W`, `5->280W`, `6->100W`, `7->180W`, `8->230W`, `9->330W`, `0xA->140W`, `0xB->400W` (default `65W`). `B3:82D1->B1:F959->B1:F69A` reads `B1:8178[2*ACTP]` (16-bit **BE** mA, 64 mA/LSB) and writes byte-swapped **LE** via `XRAM[0x05DE..0x05DF]` to SMBus slave `0x09` (7-bit; write address byte `0x12`) reg `0x3F` (TI `BQ24780S`/`BQ24800` `InputCurrent()`). | Live `PHN16S-71`: writing `ACTP` (`0x08`/`0x07`/`0x09`/`0x0A`) immediately updates `0x0361`, while `0x012E..0x012F` remains `230 W` until boot (`B0:ABC3`) or EC `0x0A05=0x98` (`B1:A961`). | `0x012E..0x012F` requires `EC2I`; `ACTP` (`0xFE80056D`) is readable/writable via `ERAM` MMIO. Note `B1:8178` gives `8064 mA` (`157.25 W @ 19.5 V`) for both `0x09` and `0x0A`, and `5760 mA` (`112.32 W`) for `0x0B`; `B1:F69A..F6B5` has no bounds check for `ACTP >= 0x0C` (`0x00FF`). |
| **dGPU power / active state** | `0x054E` bit 4 (`VGAF`), `0x0559` (`GTMP`) | `VGAF`: 1-bit; `GTMP`: `uint8` °C | `SSDK` `_ON`/`_OFF` & `SSDO` `GC6I`/`GC6O` toggle `VGAF`; EC zeroes `GTMP` when `VGAF == 0`. | `VGAF = 0`, `GTMP = 0x00` (dGPU asleep) | `VGAF` tracks ACPI D0/GC6/D3cold transitions, not instantaneous GPU board power draw. |
| **Active fan stage & target RPM** | `0x0555` (stage), `0x0800..0x0883` (table), `0x055C..0x055D` (`CPUF`), `0x056A..0x056B` (`GPUF`) | `0x0555`: `0..11`; `CPUF`/`GPUF` & table RPMs: 16-bit **BE** | `B1:93A4..93B1` clamps `0x0555` (`0..11`); `B1:95AB` (`CPU`) & `B3:93AE` (`GPU`) index `0x0800 + stage*11`. `FanTempCtrl` (`B1:91D5..9381`) runs at **1 Hz** (`C:30F0..318A -> B0:B286 -> LCALL 0x6992`): `transition_counter` (`+1`) counts 1 s ticks for both rise (`0x08B3`) and fall (`0x08B4`, `0xFF` = immediate), checks rise (`cpu >= cpu_rise_c \|\| gpu >= gpu_rise_c`) before fall (`cpu <= cpu_fall_c && gpu <= gpu_fall_c`), and `filter_flag` (`+10` == `1`) selects 5-sample moving average (`0x0380..0x038B`) vs raw `CTMP`/`GTMP`. **`0x08E1..0x08E2` is NOT target RPM** — it is the CPU fan-stuck watchdog (`B1:9431..9464`). | Live `PHN16S-71`: MMIO RPM `0.95 ms` vs WMI `12.17 ms`. Controlled write to `XRAM[0x0800 + 4*11 + 6..7]` (`2550->2950 RPM`) ramped CPU fan `2530->2871 RPM` in 4 s and restored `exactMatch=True`. | Active table `0x0800..0x0883` is outside `ERAM` (`0x0500..0x05FF`), requiring `EC2I`; ROM reload (`B1:9032`) overwrites on mode/power transitions. `B1:91D5` / `B1:9466` do no bounds check if `XRAM[0x0555] >= 12` externally. |
| **Additional EC temperature sensors** | `ETP1..ETP6`: `0x0551`, `0x0552`, `0x055A`, `0x055B`, `0x055E`, `0x055F`; `MTMP`: `0x057A..0x057B` | `ETP*`: `uint8` °C; `MTMP`: 16-bit **LE** `0.1 K` | `ETP6` (`0x055F`) exposed via `SSDJ` `GGSI(1,3)`; `ETP4` (`0x055B`) computed from PECI `0x0754` + `TJMX` (`0x05EC`) at `B2:E9B1`; `ETP1`/`ETP2` monitored at `B0:889E`/`88D9`; `MTMP` polled from SBS battery at `C:1349`. | `CTMP=54°C`, `ETP1=48°C`, `ETP2=50°C`, `ETP3=0°C`, `ETP4=49°C`, `ETP5=48°C`, `ETP6=44°C`, `MTMP=31.1°C` | Exact physical board placement of `ETP1`/`ETP2`/`ETP5`/`ETP6` (e.g. VRM/SSD/skin/ambient) is not labeled in EC/DSDT; `ETP3` (`0x055A`) mirrors `GTMP` (`B1:91CC`) when active. |
| **Battery / charger current & voltage** | `MCUR` (`0x057E`), `MBRM` (`0x0580`), `MBVG` (`0x0582`), `B1CC` (`0x05E0`), `B1CV` (`0x05E2`), `B1C1..B1C4` (`0x0522..0x0529`) | 16-bit **LE** (`MCUR` signed `mA`, `MBRM` `mAh`, `MBVG`/`B1C*`/`B1CV` `mV`, `B1CC` `mA`) | Polled in `C:12F9..1370` & `C:1BB0..1BC5`; charger IC `0x0256==5` (TI `BQ24780S`/`BQ24800`) configured at `B0:C0AF..C37F`. | `MCUR=0 mA`, `MBRM=3827 mAh`, `MBVG=15392 mV`, `B1CC=5313 mA`, `B1CV=17800 mV`, cells `[3847, 3848, 3848, 3849] mV` | `B1TM` (`0x0520..0x0521` = `24705`) units are unestablished (not `0.1 K` on this pack). Multi-byte `ERAM` reads require retry-until-equal. |
| **Keyboard backlight EC state** | `0x0548` (`KBBL`/active), `0x032F` (step `0..4`), `0x0F44` (PWM `%`), `0x05F2` (timeout s), `0x0A0A` (countdown s), `0x0561` (wake flags) | `uint8` / bitflags | `B2:E000..E1F5` maps `0x032F` via `0x6FA5` (`0,25,50,75,100`) to `0x0F44`; `B0:AC17` & `B0:B67A` (S4/S5 or `0x0540.1==0`) reset `0x032F = 4` (100%); `0x05F2` defaults to `30s` at `B0:AC1D`. | Live `PHN16S-71`: `EnekRgbClient.SetZoneColors` leaves `AcerEcHidBacklight.TryGet` unchanged (`100%`). `AcerEcHidBacklight.TrySet(37, 60)` updates `XRAM[0x0F44]=37` and `TryGet=37`, while `XRAM[0x032F]` only updates on exact `{0,25,50,75,100}` steps (`0..4`). | `0xA0`/`0x000A` (`USB\VID_1025&PID_174B`) is implemented in separate USB HID bridge firmware, not inside `ZBJ-KQ EC 1.08`. |

---

The later ZBJ-KQ 1.08 descriptor audit identifies the Smart Battery at 7-bit `0x0B` and a TI-compatible charger at 7-bit `0x09`; the BQ24780S/BQ24800 family is inferred from commands, not a verified installed part number.

## 3. Verified ACTP Charger Table (`B1:8178`) & `FanTempCtrl` (`B1:91D5`)

Disassembly of `ZBJ-KQ EC 1.08` (`C:\Windows\Firmware\BIOS_V1.26.fd`, offset `0x1E6B50`, size `0x28000`) established:

### `B1:8178` (`0x1F6CC8`) Charger Input-Current Table
`B1:F69A` indexes `B1:8178[2 * ACTP]` (16-bit **BE** mA) and writes byte-swapped **LE** via `XRAM[0x05DE..0x05DF]` to SMBus slave `0x09` (7-bit; write address byte `0x12`) register `0x3F` (TI `BQ24780S`/`BQ24800` `InputCurrent()`, 64 mA/LSB):

| `ACTP` | `B1:F8C7` Wattage | `B1:8178` Raw (BE) | Input Current (`mA`) | Approx. Power @ 19.5 V |
| :--- | :--- | :--- | :--- | :--- |
| `0x00` | 65 W | `0x0580` | 1408 mA | 27.46 W |
| `0x01` | 90 W | `0x0800` | 2048 mA | 39.94 W |
| `0x02` | 135 W | `0x0C00` | 3072 mA | 59.90 W |
| `0x03` | 65 W | `0x0380` | 896 mA | 17.47 W |
| `0x04` | 45 W | `0x0400` | 1024 mA | 19.97 W |
| `0x05` | 280 W | `0x1AC0` | 6848 mA | 133.54 W |
| `0x06` | 100 W | `0x0280` | 640 mA | 12.48 W |
| `0x07` | 180 W | `0x1180` | 4480 mA | 87.36 W |
| `0x08` | 230 W | `0x1600` | 5632 mA | 109.82 W |
| `0x09` | 330 W | `0x1F80` | 8064 mA | 157.25 W |
| `0x0A` | 140 W | `0x1F80` | 8064 mA | 157.25 W |
| `0x0B` | 400 W | `0x1680` | 5760 mA | 112.32 W |

`0x0C` is out-of-bounds (`0x00FF`); `B1:F69A..F6B5` performs no bounds check.

### `B1:91D5..9381` (`FanTempCtrl`) State Machine
- **Tick rate**: **1 Hz** (`C:30F0..318A -> B0:B286 -> LCALL 0x6992`). `transition_counter` (`+1`) governs **both** rising (`0x08B3`) and falling (`0x08B4`) in 1-second ticks (`0xFF` = immediate).
- **Rise-before-fall precedence**: Rising (`cpu >= cpu_rise_c || gpu >= gpu_rise_c`) is evaluated before falling (`cpu <= cpu_fall_c && gpu <= gpu_fall_c`). Setting `cpu_fall_c == cpu_rise_c` (0°C hysteresis) is therefore safe (rise wins at `== rise_c`, fall triggers at `<= rise_c - 1`).
- **Moving-average filter (`+10`)**: `filter_flag == 1` enables the 5-sample moving average (`B1:914E`, buffer `0x0380..0x038B`); any value `!= 1` clears `0x0380..0x038F` and evaluates raw `CTMP`/`GTMP`.
- **Bounds caveat**: `B1:91D5` and `B1:9466` do not bounds-check `XRAM[0x0555]` if modified externally to `>= 12`.

---

## 4. Direct EC Boost (`0x0549` / `0x054A` / `0x0564`) & Hybrid Fan Control Architecture

Disassembly of `ZBJ-KQ EC 1.08` (`B1:9466..9555` CPU, `B3:9285..9372` GPU) and controlled live validation on `Predator PHN16S-71`:

- **Registers (`ERAM` MMIO `0xFE800500..0xFE8005FF`)**:
  - `0x0549` (CPU boost `0..100%`), `0x054A` (GPU boost `0..100%`), `0x0564` bit 4 (`0x10`, CPU manual boost enable) and bit 5 (`0x20`, GPU manual boost enable).
  - **Exact 8051 target RPM arithmetic**: `target_rpm = table_rpm + ((uint32)(max_rpm - table_rpm) * boost_pct) / 100`, where `table_rpm` is read from the **live XRAM table** `0x0800..0x0883` (`+6..7` CPU using stage `0x0555`, `+8..9` GPU using stage `0x054F`), and `max_rpm` is **Stage 11** (`0x087F..0x0880` CPU, `0x0881..0x0882` GPU). Result is stored 16-bit BE in `0x0753..0x0754`.
  - **Safety caveats**: `B1:9466` / `B3:9285` do **not** clamp `0x0549`/`0x054A` to `0..100` (only WMI clamps), and `0x0564` shares background flags (`bits 0,1,2,6,7`). Enter Custom mode atomically via WMI `SetFanControl(2, 0, 0)` once, then write clamped `0..100` bytes directly to `0xFE800549`/`0xFE80054A` without continuous WMI overhead.
- **Live `PHN16S-71` verification**:
  - `TryCompile` + `TryApplyNativeTable` (`CTMP=94°C`, `trip=85°C`): `stage 6->2`, `CPU 3564->3920 RPM`, `GPU 3575->3941 RPM`, exact 132-byte factory restoration verified.
  - Hybrid modified safe baseline (`+200 RPM` on Stages `0..3`) + direct ERAM boost (`0xFE800549=25%`, `0xFE80054A=10%`): readback `25%/10%`, asymmetric `CPU=3208 RPM` vs `GPU=2594 RPM`, exact 132-byte factory restoration verified.

| Backend Architecture | Independent CPU/GPU | Linear & Stepped | Custom Hysteresis / Delay | Autonomous Baseline | WMI Overhead |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Factory-Reference Software (WMI)** | Yes | Yes | Yes | Factory ROM | Continuous WMI |
| **Native EC Stepped Table** | Limited (coupled stages) | Stepped only | Firmware 1 Hz / `0x0800` | Custom EC table | None after apply |
| **Hybrid EC Baseline + Direct ERAM Boost** | Yes | Yes | Yes | Safe EC baseline (`0x0800`) | Once on mode enter; 0 during loop |

### Capability status (`PHN16S-71` EC `1.08`) — 2026-12-01

| Capability | Status | Notes |
| :--- | :--- | :--- |
| Direct EC RPM telemetry | **Physically verified** | ERAM MMIO path; ~0.95 ms vs WMI ~12 ms |
| Direct EC Boost (`0x0549`/`0x054A`) | **Physically verified** | Production path with WMI fallback + call counters |
| Native table write + restore | **Physically verified** | Coherent 132-byte readback + Stage 11 immutable |
| Unified absolute Firmware editor | **Implemented** | User-facing **Firmware** mode; Advanced Stage Editor; factory-aligned temperature filtering (no UI toggle) |
| Below-factory / zero-RPM lead-in | **Physically verified** | Zero-RPM stop ~2.2 s; restart ~6.4 s; startup ~465 RPM. Continuous tracking accurate from ~1.3–2.0k RPM upward; sub-~1.5k non-zero targets may undershoot. Selectable range remains `0..Max` (no PreySense factory floor) |
| Minimum stable RPM / fan restart | **Physically verified** | Live binary search (full-table override): CPU ≈ 1980 RPM, GPU ≈ 1330 RPM continuous; zero-RPM supported as a discrete stop. Documented for guidance, not as UI clamps |
| Hybrid absolute Software baseline | **Physically verified** | Zero baseline stages 0..10 + Direct EC Boost for full user absolute RPM (below-factory + zero). Stage 11 max immutable. Direct EC ~0.03 ms vs WMI ~33 ms (~1100×). Caps in `FanHardwareCapabilities` |
| PSYS / platform PECI staging (`0x08C2`/`0x08C4`/`0x08C6`/`0x05A4`) | **Partially verified** | Writers + RAPL-style packers mapped; MSR `0x65C` did not follow ACTP; diagnostics read EC staging + host `0x65C`; short-path `0x0763` = PECI client; long-path `0x0757` = routing byte (`0x01`→MSR `0x65C`, not OpenBMC 58/59) |
| ACTP charger input-current register (`0x05DE`) | **Register path verified** | Live value matches `B1:8178`; electrical watts / sense scaling unproven |
| Keyboard brightness / timeout sync | **Implemented** | Fn/resume paths improved; software-timeout necessity still under review |
| Global Mode lighting sync | **Implemented** | Shared Mode palette/brightness for participating devices |
| Cross-model EC profiles | **Research open** | Do not assume XRAM semantics from chip ID alone |
| Direct EC thermal telemetry (`CTMP`/`GTMP`/RPM) | **Physically verified** | Ready to replace hot `GetGamingSysInfo` WMI polls on verified ERAM |

---

## 5. ACTP Effective Enforcement, Platform PECI Staging & WMI Alternatives (2026-12-01)

Offline disassembly of the full **160 KB** `ZBJ-KQ EC 1.08` image (`BIOS_V1.26.fd` `@ 0x1E6B50`, banks `C:` + `B0..B3`) plus controlled live read/write of the **verified** `ACTP` production path on `PHN16S-71` (driver loaded; restored to `ACTP=0x08`).

### 5.1 What ACTP actually enforces

| Observer | `ACTP=0x08` (230 W preset) | `ACTP=0x07` (180 W preset) | Restored `0x08` |
| :--- | :---: | :---: | :---: |
| `ERAM ACTP` (`0xFE80056D`) | `0x08` | `0x07` | `0x08` |
| `XRAM 0x0361` (mirror) | `0x08` | `0x07` | `0x08` |
| `XRAM 0x05DE..0x05DF` LE raw | **5632** | **4480** | **5632** |
| `B1:8178` table expectation | 5632 | 4480 | 5632 |
| Naive `raw × 19.5 V / 1000` | 109.8 W* | 87.4 W* | 109.8 W* |
| `XRAM 0x012E` wattage label | 230 W | 230 W (unchanged) | 230 W |
| EC CPU `PL1`/`PL2` | 90 / 160 W | 90 / 160 W (unchanged) | 90 / 160 W |
| Host MSR `0x610` PKG | ~85 / 140 W | unchanged in follow-up | — |
| Host MSR `0x65C` PLATFORM | **310 / 310 W** | **310 / 310 W (unchanged)** | **310 / 310 W** |

\*Naive voltage×current conversion of the EC register value. **Do not treat this as proven wall input power.** Charger sense-resistor scaling / LSB meaning for the SMBus `InputCurrent()` write still needs physical verification (wall meter or confirmed TI register scaling). The important verified fact is that live `0x05DE` tracks `B1:8178[ACTP]` exactly when the preset changes.

**Conclusion:** Runtime ACTP updates the charger **`InputCurrent()`** staging path (`B1:8178` → `XRAM[0x05DE..0x05DF]` LE → SMBus slave `0x09` (7-bit; write address byte `0x12`) reg `0x3F`). Register readback matched the firmware table for `0x07`/`0x08`. Nominal watt labels (`B1:F8C7`, UI presets) and `0x012E` describe policy/boot labels, not measured electrical enforcement. Wall-meter validation and sense-resistor scaling remain open (especially experimental `0x09` / 330 W).

### 5.2 Platform PECI staging (`0x08C2` / `0x08C4` / `0x08C6` / `0x05A4`) — not host PSYS control yet

Offline re-disassembly of `artifacts/ec-research/ZBJ-KQ_EC_1.08.bin` (160 KB) + prior live ACTP probe (2026-12-01).

#### Writers (observed)

| Register | Width / endian | Units (hypothesis → supported) | Primary writers |
| :--- | :--- | :--- | :--- |
| `XRAM 0x08C2` | 16-bit **BE** | **0.125 W** RAPL-style | `B3` ACTP policy (`B3:E00F` stores `0x0960` for the 230 W path; `B3:E0BF` stores `0x0A78` for the 180 W path) |
| `XRAM 0x08C4` | 16-bit **BE** | **0.125 W** | Same ACTP policy family |
| `XRAM 0x08C6` | 16-bit **BE** | **0.125 W** | Same; often pairs with `0x05A4` |
| `ERAM 0x05A4` | 16-bit **BE** | **0.125 W** staging | ACTP policy + `B1:9C2A` hybrid step-down |
| `XRAM 0x08C8` / `0x08C9` | bytes | Extended PECI payload for `0x08C6` packer | Written near end of ACTP apply (`B3:DFFF`) |

`B3:E00F` (230 W / `ACTP=0x08` style) stores: `08C2=08C4=0x0960` (300 W), `08C6=05A4=0x0918` (291 W). `B3:E0BF` writes `0x0A78` (335 W) used on the live `ACTP=0x07` path.

#### PECI packers (observed)

Gated by `XRAM[0x0A11].0`. Bank-switch trampoline `C:6428` + dispatch table `C:6CB0..` targets:

| Packer | Source | Buffer packing (`0x0220..`) | Tau / extras |
| :--- | :--- | :--- | :--- |
| `B2:E8B5` | `0x08C2` | `EDEA` → low byte @ `0x0220`; `EE0E` → high\|`0x80` @ `0x0221` (RAPL enable bit) | Tau `0x21` @ `0x0222`, `0x00` @ `0x0223` (**same Tau encoding as CPU PL1**) |
| `B2:E8D0` | `0x08C4` | Same RAPL-style enable packing | Tau `0x01` |
| `B2:E8EB` | `0x08C6` | Same power packing, then `0x08C8`/`0x08C9` → `0x0222`/`0x0223` (masked) | Extended window, not a single Tau immediate |
| `B2:E915` | `0x05A4` | `EDEA` then high byte `& 0x1F` @ `0x0221`; zeros follow | **Different** from `0x08C2` — not proven identical to RAPL PL dword |
| `B2:E939` / `E94D` | CPU `0x0514` / `0x0516` | Same RAPL-style as `0x08C2` | PL1 Tau `0x21`; PL2 Tau `0x00` |

WrPkgConfig transport uses command **`0xA5`** (mailbox build around `B2:E760` / `0x3405..0x340B`). Value packers do not write the mailbox index. Staging `XRAM[0x075B]` is filled with PECI client addresses `0xA0`/`0xA1`/`0xA2`/`0xB0`/`0xB1`/`0xB2`; the short path copies that into `0x0763`. When `XRAM[0x0754] == 0xA5`, the long path copies `0x0757` → `0x0763`. **`0x0757` is a descriptor routing/service byte** (MOVC table `0x8300`, stride 15, field `+0x14`): route `0x01` selects an IAMSR-style path embedding MSR **`0x65C`**; `0x9E` redirects via `XRAM[0x08B2]`; dominant table values are `0x16`/`0x12` (exact PCS meaning open). OpenBMC PSYS indices **57–60 are absent** from that primary field and stay hypothesis only. See `artifacts/ec-research/2026-12-01-psys-peci-mapping.md` and `PeciMailboxLayout`.

#### Host / MSR relationship (observed vs hypothesis)

| Observation | Status |
| :--- | :--- |
| Live `ACTP=0x08`: `08C2/C4=300 W`, `08C6/05A4=291 W` | **Observed** |
| Live `ACTP=0x07`: staging moves to `0x0A78` (335 W) | **Observed** |
| Host MSR `0x65C` PLATFORM stayed **310 / 310 W** across `0x08↔0x07` | **Observed** — EC staging ≠ demonstrated host enforcement |
| CPU `PL1`/`PL2` ERAM unchanged across that ACTP toggle | **Observed** |
| Staging values are intended PSYS / platform RAPL limits | **Hypothesis** (encoding matches RAPL; PCS index unproven) |
| NVIDIA Dynamic Boost / nvpcf interacts with these EC registers | **Unknown** — no firmware xref yet |

#### Production guidance

- Hardware Diagnostics may **read** staging (`0x08C2`/`0x08C4`/`0x08C6`/`0x05A4`) for correlation with ACTP.
- **Do not write** these registers or expose UI controls.
- Do **not** replace PreySense CPU PL1/PL2 MSR/MMIO tuning with these EC fields.
- Claiming “PSYS control” still requires: decoded PCS index, demonstrated MSR `0x65C` (or equivalent) change, and load behavior proof.
- `0x0518` / `0x051A` remain **not** PL3/PL4 (index/counter fields).

### 5.3 Direct EC alternatives to hot WMI paths

| Operation | Current path | Direct EC alternative | Production guidance |
| :--- | :--- | :--- | :--- |
| Fan RPM telemetry | `GetGamingSysInfo` WMI (~12 ms) | ERAM `CPUF`/`GPUF` `0x055C`/`0x056A` (~1 ms) | **Production:** Direct EC first; WMI only for missing channels |
| Software fan boost loop | `SetGamingFanSpeed` WMI (~33 ms) | ERAM `0x0549`/`0x054A` (~0.03 ms) | **Already production** with counters + fallback |
| CPU/GPU temperatures | `GetGamingSysInfo` WMI | ERAM `CTMP`/`GTMP` `0x0558`/`0x0559` | **Production:** CTMP + VGAF-gated GTMP; no WMI temps on verified ERAM |
| Extra thermals | unused | `ETP1/2/4/5/6`, `MTMP` | Diagnostics / optional overlay only; board labels unverified — **not** a WMI reduction target yet |
| Fan stage | Indirect | ERAM `0x0555` | Diagnostics / Firmware editor already |
| ACTP preset | ERAM `0x056D` | + readback `0x05DE` | Diagnostics cite staging units (wall amps unproven) |
| Performance mode / CoolBoost / MUX | Acer WMI / SMI / ACPI | None equivalent | Keep WMI; do not invent EC substitutes |
| AC/battery source | `GetSystemPowerStatus` | ACPI `_Q20`/`Notify(ACAD/BAT*)` already feed Windows | Prefer existing power broadcast / status APIs over EC polling |

### 5.4 Firmware events vs polling

Live DSDT exposes many `_Qxx` handlers; `_Q20` notifies battery/AC. PreySense already uses `GetSystemPowerStatus` for source profiles. Replacing telemetry polling with EC SCI subscription is **not** attractive (would require racing `0x62`/`0x66` or fragile ACPI hooks). Better gains: **demand-driven Direct EC reads** for temps/RPM on verified hardware, and keep Windows power notifications for AC/battery transitions.

### 5.5 Integration recommendations

| Track | Action | UI settings? |
| :--- | :--- | :---: |
| **v3.3.5 (refinement)** | Optional diagnostics: show live `0x05DE` mA next to ACTP preset; prefer ERAM temps/RPM in telemetry when capability-gated | No new power knobs |
| **v3.3.5 (hardware)** | Prefer Direct EC CTMP/RPM via `EcThermalTelemetrySelection`; WMI `GetGamingSysInfo` only for missing fan channels; GTMP overlays when NVIDIA absent + VGAF | Landed in Core + `ProductionHardwareService` |
| **v3.4.0 (hardware)** | Cross-model ERAM profiles; further WMI reductions beyond thermal RPM | No |
| **v3.4.0 research** | Map PECI command index for `0x08C2` family; wall-meter ACTP `0x07`/`0x08`/`0x09`; firmware-family probes via Hardware Probe | Only after enforcement proof |
| **Never without proof** | Direct writes to `0x08C2`/`0x08C4`/`0x08C6`/`0x05A4`, BIOS/EC flashes, thermal-protection bypasses | — |
