# ZBJ-KQ EC 1.08 (`PHN16S-71`) — `XRAM 0x054E` (`EC[0x4E]`) / `ESID[0]` Firmware Investigation

**Target Hardware & Firmware:** Acer Predator Helios Neo 16S AI (`PHN16S-71`)  
**EC Firmware:** `ZBJ-KQ EC 1.08` extracted from `C:\Windows\Firmware\BIOS_V1.26.fd` at file offset `0x1E6B50` (128 KB / `0x20000` bytes; ITE `IT5570` 8051 core)  
**Live ACPI Table:** `DSDT.aml` (`ACRSYS ACRPRDCT`, `512,018` bytes) from `HKLM\HARDWARE\ACPI\DSDT`  
**Related:** [ec-native-igpu-and-power-research.md](ec-native-igpu-and-power-research.md) (`VGAF`/`UMAS`, Acer WMI/ACPI MUX, and additional EC capabilities)

---

## 1. Executive Summary

- **`XRAM 0x054E` (`EC[0x4E]`) bit layout** (confirmed from `DSDT.aml` `Field(ERAM)` at `0x341DE` and EC disassembly):
  - **Bits `0..3` (`ESID`)**: EC SKU / Variant ID nibble. Bit 0 (`ESID[0]`) selects between **Variant 0** (`ESID[0] == 0`: `6800/6400 RPM` max fan, higher Turbo/Performance CPU PL1/PL2) and **Variant 1** (`ESID[0] == 1`: `4850/4900 RPM` max fan, altered CPU PL1/PL2, battery-discharge step-down, charger PROCHOT, and power-meter scaling).
  - **Bit 4 (`VGAF`)**: dGPU active/ready flag.
  - **Bit 5 (`EDTS`, `0x20`)**: EC DTS ready flag.
  - **Bit 6 (`UMAS`)**: UMA/iGPU-only flag.
  - **Bit 7**: Unused.
- **Why `ESID[0]` is always `0` on `PHN16S-71`:** `B0:ABCB` (`0x0ABCB`) unconditionally clears `ESID[3:0]` to `0` during EC initialization. Exhaustive static analysis of all 128 KB of `ZBJ-KQ EC 1.08`, `DSDT.aml`, and `BIOS_V1.26.fd` confirms **no runtime setter** (no GPIO/board strap, ADC, SMBus/I2C/EEPROM, PECI/GPU PCI/VBIOS strap, or ACPI/WMI/SMM write) ever sets `ESID[0] = 1`.
- **Why `ESID[0]` must never be toggled at runtime:** Across 13 read sites, `ESID[0]` simultaneously gates **CPU PL1/PL2**, **battery-discharge power step-down**, **battery over-discharge recovery current**, **charger IC PROCHOT/overcurrent thresholds**, **power-meter scaling**, and **all 5 fan curve tables**. It is a compile-time/unpopulated SKU flag.
- **ACPI EC `0x4E` (`0x62`/`0x66`) vs. EC2I (`0x2E`/`0x2F`) vs. `ERAM` MMIO (`0xFE80054E`):** EC firmware's ACPI `0x80` (`Read_EC`) handler (`C:0EC7 -> C:64CA -> B0:950A -> B0:9709`) maps `EC[0x4E]` directly to `XRAM[0x054E]`. However, `PreySenseDriver.sys` only exposes raw I/O port IOCTLs without acquiring Windows `ACPI.sys`'s EC Global Lock, so polling `0x62`/`0x66` directly would race with `ACPI.sys`. `PreySenseDriverBackend.TryReadIteEcXramByte` via Super I/O `0x2E`/`0x2F` (`EC2I` `D2ADR`/`D2DAT`) avoids `0x62`/`0x66` and serializes PreySense's own internal EC2I accesses under `_lock` (though `_lock` does not synchronize against external system software touching `0x2E`/`0x2F`). A single-byte read-only MMIO read of `ERAM` (`0xFE80054E`) via `IOCTL_PHYS_READ` (`0x80006498`) is also safe and stateless on `PHN16S-71`.

---

## 2. Firmware Banking & Memory Map

`ZBJ-KQ EC 1.08` is a 128 KB (`0x20000`) bank-switched 8051 image:

| Region | File Offset (relative to `0x1E6B50`) | 8051 Address Space | Size |
| --- | --- | --- | --- |
| **Common (`C:`)** | `0x00000..0x07FFF` | `0x0000..0x7FFF` | 32 KB |
| **Bank 0 (`B0:`)** | `0x08000..0x0FFFF` | `0x8000..0xFFFF` | 32 KB |
| **Bank 1 (`B1:`)** | `0x10000..0x17FFF` | `0x8000..0xFFFF` | 32 KB |
| **Bank 2 (`B2:`)** | `0x18000..0x1FFFF` | `0x8000..0xFFFF` | 32 KB |

In `DSDT.aml` (`0x340BE`), `OperationRegion(ERAM, SystemMemory, 0xFE800500, 0x0100)` maps host MMIO `0xFE800500..0xFE8005FF` directly to EC `XRAM 0x0500..0x05FF` (`EC[0x00..0xFF]`). Key `Field(ERAM)` symbols referenced by `ESID[0]` sites:

| `EC` Offset | `XRAM` Address | `DSDT` Name | Meaning |
| --- | --- | --- | --- |
| `0x14..0x15` | `0x0514..0x0515` | `PL1H`, `PL1L` | CPU Package Power Limit 1 (big-endian, `1/8 W` = `0.125 W` LSB) |
| `0x16..0x17` | `0x0516..0x0517` | `PL2H`, `PL2L` | CPU Package Power Limit 2 (big-endian, `1/8 W` = `0.125 W` LSB) |
| `0x2A..0x2D` | `0x052A..0x052D` | `DP1H..DP2L` | Default/Dynamic CPU PL1 & PL2 |
| `0x40` | `0x0540` | `APBF` (bit 1), etc. | AC/Power status (bit 0 = AC present) |
| `0x4E` | `0x054E` | `ESID` (`0..3`), `VGAF` (`4`), `EDTS` (`5`), `UMAS` (`6`) | SKU ID & platform flags |
| `0x54` | `0x0554` | `FANM` | Fan mode selector |
| `0x70` | `0x0570` | `BTMD` | Battery/adapter state |
| `0x74..0x75` | `0x0574..0x0575` | `B1ST` | Battery 1 status |
| `0x77` | `0x0577` | `BA1C` | Battery 1 remaining capacity (`%`) |
| `0x7E..0x7F` | `0x057E..0x057F` | `MCUR` | Battery 1 signed current (`mA`, negative = discharging) |

---

## 3. Complete Inventory of All 13 `XRAM 0x054E` Bit 0 (`ESID[0]`) Read Sites

A full-image scan for `05 4E` across all 128 KB yields **17** occurrences:
- **13** `ESID[0]` read sites (9 direct `MOV DPTR, #0x054E` bit-0 checks + 3 `LCALL 0x9CFD` call sites + 1 shared helper `B0:9CFD`).
- **2** writes: `B0:ABCB` (clears `ESID[3:0]`), `B0:BE9F` (clears `EDTS` bit 5).
- **4** non-bit-0 reads: `B0:F4AF` (reads `UMAS` bit 6 & `VGAF` bit 4), `B1:91F1` (reads/sets `EDTS` bit 5), `B1:9200` (reads/sets `VGAF` bit 4), `B1:921E` (reads `UMAS` bit 6 & `VGAF` bit 4).
- **1** false-positive byte sequence: `B1:82BA` (`05 4E` = `INC 0x4E` internal RAM).

### Summary Table

| # | Bank:Addr (File Offset) | Subsystem | `ESID[0] == 0` (Variant 0) | `ESID[0] == 1` (Variant 1) |
| --- | --- | --- | --- | --- |
| 1 | `B0:9A6D` (`0x09A6D`) | CPU PL1/PL2 (Mode 1, `0x0561.4 == 0`) | `PL1 = 55.0 W`, `PL2 = 55.0 W` | `PL1 = 70.0 W`, `PL2 = 90.0 W` |
| 2 | `B0:9A97` (`0x09A97`) | CPU PL1/PL2 (Mode 1, `0x0561.4 == 1`) | `PL1 = 90.0 W`, `PL2 = 160.0 W` | `PL1 = 85.0 W`, `PL2 = 140.0 W` |
| 3 | `B0:9AE6` (`0x09AE6`) | CPU PL1/PL2 (Mode 2, `BTMD` in `{1,2}`) | `35–40 W` PL1 / `42–50 W` PL2 | `25–40 W` PL1 / `31–50 W` PL2 (adds `B1ST.1` step-down) |
| 4 | `B0:9BB5` (`0x09BB5`) | CPU PL1/PL2 (Mode 2 fallback) | `25–40 W` PL1 / `37–50 W` PL2 | `25–40 W` PL1 / `31–50 W` PL2 |
| 5 | `B0:9C70` (`0x09C70`) | CPU PL1/PL2 (Mode 4) | `PL1 = 25.0 W`, `PL2 = 37.0 W` | `PL1 = 25.0 W`, `PL2 = 25.0 W` |
| 6 | `B0:9CFD` (`0x09CFD`) | Shared `0x054E` read helper | Returns `A = XRAM[0x054E]`, `DPTR = 0x0514` | Same (used by Sites 1, 2, 5) |
| 7 | `B0:C1A3` (`0x0C1A3`) | Charger IC (`0x0256==5`, TI `BQ24780S`/`BQ24800`) reg `0x3C` (`ProchotOption0`) | High byte `\|= 0x48 \| 0x02` (`ILIM2_VTH = 01001b` = **150% `IDPM`**) | High byte `\|= 0x18 \| 0x02` (`ILIM2_VTH = 00011b` = **120% `IDPM`**) |
| 8 | `B0:C347` (`0x0C347`) | Charger IC (`0x0256==5`, TI `BQ24780S`/`BQ24800`) reg `0x37` (`ChargeOption3`) | Low byte `\|= 0x10` (bit 4 `INOM` = **1**, enabled) | Low byte bit 4 unchanged (not forced to `1`) |
| 9 | `B1:9023` (`0x11023`) | Fan Curve Table (`B1:8190`) | Tables `0..4` (Max `6800 / 6400 RPM`) | Tables `5..9` (Max `4850 / 4900 RPM`) |
| 10 | `B1:9CA8` (`0x11CA8`) | Hybrid-Power PL1/PL2 Step-Down (AC) | Table `6` (`20/24W..15/18W`) or `7` (`35/42W..15/18W`) | Table `9` (`18/18W, 16/16W, 15/15W`) |
| 11 | `B1:9CC0` (`0x11CC0`) | Hybrid-Power PL1/PL2 Step-Down (DC) | Table `4` (`20/24W..15/18W`) or `5` (`35/42W..15/18W`) | Table `8` (`18/18W, 16/16W, 15/15W`) |
| 12 | `B1:9D77` (`0x11D77`) | Battery Discharge `|MCUR|` Hysteresis | `7300 mA` (`0x1C84`) | `7200 mA` (`0x1C20`) if `BTMD<6`, else `8226 mA` (`0x2022`) |
| 13 | `B1:F6B8` (`0x176B8`) | Power/Load Bargraph Denominator | `70` (`0x46`) | `96` (`0x60`) |

---

### Detailed Site-by-Site Analysis

#### Sites 1–6: CPU Power Limits (`PL1`, `PL2`, `Tau`) — `B0:9A62..9D04`

`XRAM 0x0514..0x0515` (`PL1`) and `0x0516..0x0517` (`PL2`) are 16-bit big-endian values in **1/8 W (`0.125 W`)** units, forwarded to CPU PECI `PACKAGE_POWER_LIMIT` at `B2:E939..E964`. Note that **Tau is fixed** (`0x21` for PL1, `0x00` for PL2 at `B2:E946`/`B2:E960`) and is **never** modified by `ESID[0]`.

- **Site 6 (`B0:9CFD` / `0x09CFD`):** Shared helper:
  ```asm
  B0:9CFD  90 05 4E   MOV DPTR, #0x054E
  B0:9D00  E0         MOVX A, @DPTR
  B0:9D01  90 05 14   MOV DPTR, #0x0514
  B0:9D04  22         RET
  ```
- **Site 1 (`B0:9A6D` / `0x09A6D`):** Active when `R5 == 1` (`0x0B4D == 1`) and `XRAM[0x0561]` bit 4 == `0`:
  - `ESID[0] == 0` (`B0:9A73`): `PL1 = 0x01B8` (**55.0 W**), `PL2 = 0x01B8` (**55.0 W**).
  - `ESID[0] == 1` (`B0:9A83`): `PL1 = 0x0230` (**70.0 W**), `PL2 = 0x02D0` (**90.0 W**).
- **Site 2 (`B0:9A97` / `0x09A97`):** Active when `R5 == 1` (`0x0B4D == 1`) and `XRAM[0x0561]` bit 4 == `1`:
  - `ESID[0] == 0` (`B0:9A9D`): `PL1 = 0x02D0` (**90.0 W**), `PL2 = 0x0500` (**160.0 W**).
  - `ESID[0] == 1` (`B0:9AB0`): `PL1 = 0x02A8` (**85.0 W**), `PL2 = 0x0460` (**140.0 W**).
- **Site 3 (`B0:9AE6` / `0x09AE6`):** Active when `R5 == 2`, `XRAM[0x0570]` (`BTMD`) is `1` or `2`, and `XRAM[0x013C]` bit 2 == `0`. Branches on `XRAM[0x0574]` (`B1ST`) bit 1 and `XRAM[0x0577]` (`BA1C` %):
  - `ESID[0] == 0`:
    - `BA1C >= 31%`: `PL1 = 0x0140` (**40.0 W**), `PL2 = 0x0190` (**50.0 W**)
    - `16% <= BA1C <= 30%`: `PL1 = 0x0130` (**38.0 W**), `PL2 = 0x0170` (**46.0 W**)
    - `BA1C <= 15%`: `PL1 = 0x0118` (**35.0 W**), `PL2 = 0x0150` (**42.0 W**)
  - `ESID[0] == 1`:
    - `B1ST.1 == 0`: `BA1C >= 31%` -> **40.0 W / 50.0 W**; `BA1C <= 30%` -> `0x0118 / 0x0160` (**35.0 W / 44.0 W**)
    - `B1ST.1 == 1`: `BA1C >= 31%` -> **40.0 W / 50.0 W**; `BA1C <= 30%` -> `0x00C8 / 0x00F8` (**25.0 W / 31.0 W**)
- **Site 4 (`B0:9BB5` / `0x09BB5`):** Active when `R5 == 2` and `XRAM[0x0570]` is outside `{1, 2}` (or `0x013C.2 == 1` fallback):
  - `ESID[0] == 0`:
    - `B1ST.1 == 0`: `BA1C >= 31%` -> **40.0 W / 50.0 W**; `BA1C <= 30%` -> `0x0118 / 0x0128` (**35.0 W / 37.0 W**)
    - `B1ST.1 == 1`: `BA1C >= 31%` -> **40.0 W / 50.0 W**; `BA1C <= 30%` -> `0x00C8 / 0x0128` (**25.0 W / 37.0 W**)
  - `ESID[0] == 1`:
    - `B1ST.1 == 0`: `BA1C >= 31%` -> **40.0 W / 50.0 W**; `BA1C <= 30%` -> `0x0118 / 0x0160` (**35.0 W / 44.0 W**)
    - `B1ST.1 == 1`: `BA1C >= 31%` -> **40.0 W / 50.0 W**; `BA1C <= 30%` -> `0x00C8 / 0x00F8` (**25.0 W / 31.0 W**)
- **Site 5 (`B0:9C70` / `0x09C70`):** Active when `R5 == 4`:
  - `ESID[0] == 0` (`B0:9C76`): `PL1 = 0x00C8` (**25.0 W**), `PL2 = 0x0128` (**37.0 W**).
  - `ESID[0] == 1` (`B0:9C85`): `PL1 = 0x00C8` (**25.0 W**), `PL2 = 0x00C8` (**25.0 W**).

---

#### Sites 7–8: AC Adapter / Charger IC (`0x0256 == 5`) SMBus Registers — `B0:C1A3`, `B0:C347`

`XRAM[0x0256] == 5` selects entry 5 in the charger descriptor table at `B0:8313` (`05 16 10 03 11 20 02 40 ...`; Manufacturer ID `0x0040` = Texas Instruments). The dispatcher (`B0:C0AF..C37F`) configures SMBus registers `0x12` (`ChargeOption0`), `0x37` (`ChargeOption3`), `0x39` (`DischargeCurrent` / `ChargeOption4`), `0x3B` (`ChargeOption1`), `0x3C` (`ProchotOption0`), and `0x3D` (`ProchotOption1`), consistent with the **TI `BQ24780S` / `BQ24800`** 1–4 cell buck charger family (exact installed variant unverified; later descriptor audit identifies 7-bit address `0x09`) (note: on `BQ24780S`/`BQ24800`, `0x37` is `ChargeOption3`, whereas `ChargeOption2` is `0x38`). Both `ESID[0]` sites execute when `AC` is present (`0x0540.0 == 1` for Site 7) and operating mode `XRAM[0x0B4D] != 3`:

- **Site 7 (`B0:C1A3` / `0x0C1A3`):** Configures SMBus register `0x3C` (`ProchotOption0`, staged in `XRAM[0x078E..0x078F]` and committed to `XRAM[0x059E..0x059F]`):
  - `ESID[0] == 0` (`B0:C1AD`): `high = (high & 0x07) | 0x48 | 0x02` -> bits `15:11` (`ILIM2_VTH[4:0]`) = `01001b` (**150% of `IDPM`**, the `BQ24780S` POR default, where `IDPM` is programmed in `REG0x3F`), and bit `9` (`0x02`, `ICRIT_DEG[0]`) = `1`.
  - `ESID[0] == 1` (`B0:C1B4`): `high = (high & 0x07) | 0x18 | 0x02` -> bits `15:11` (`ILIM2_VTH[4:0]`) = `00011b` (**120% of `IDPM`**), lowering the peak adapter overcurrent threshold before `ILIM2`/`ICRIT` `PROCHOT` throttling engages.
- **Site 8 (`B0:C347` / `0x0C347`):** Configures SMBus register `0x37` (`ChargeOption3`, staged in `XRAM[0x078E..0x078F]` and committed to `XRAM[0x0116..0x0117]`):
  - `ESID[0] == 0` (`B0:C351`): `low |= 0x10` (sets bit 4 = `1`). On `BQ24780S`, `ChargeOption3` bit 4 is **`INOM`** (`0` = disabled at POR, `1` = enabled to qualify input-nominal current `PROCHOT`/DPM behavior).
  - `ESID[0] == 1` (`B0:C35A`): leaves `low` bit 4 unchanged (does not force `INOM = 1`).

---

#### Site 9: Fan Curve Table Selector — `B1:9023` (`0x11023`)

`B1:9001` uses `XRAM[0x0554]` (`FANM`) to select the base table index `R6`. On PHN16S-71 EC 1.08 the [live mode sweep](hardware_wmi_and_services.md#power-mode) confirmed slots 0 through 4 for Turbo, Performance, Balanced, Quiet and Eco respectively. The WMI identifiers for those modes are `0x05`, `0x04`, `0x01`, `0x00` and `0x06`. The loaded slot agreed with `FANM` in each settled sample. `XRAM[0x0AF0]` stayed at `0x05` throughout.

At **`B1:9023`**:
- `ESID[0] == 0`: `R7 = R6` (selects **Tables `0..4`**).
- `ESID[0] == 1`: `R7 = R6 + 5` (selects **Tables `5..9`**).

`B1:9032` copies the selected 12-stage × 11-byte (`0x84` bytes) table from `B1:8190` (`0x10190`) into `XRAM 0x0800..0x0883`.

**Stage 11 (Max RPM) Comparison:**
- **`ESID[0] == 0` (Tables `0..4`, Variant 0):** CPU Max = **`6800 RPM`**, GPU Max = **`6400 RPM`**
- **`ESID[0] == 1` (Tables `5..9`, Variant 1):** CPU Max = **`4850 RPM`**, GPU Max = **`4900 RPM`**

**Mode 0 (Table 0 vs. Table 5) & Mode 1 (Table 1 vs. Table 6) Stage Summary (`b2/b3` = CPU up/down °C, `b4/b5` = GPU up/down °C):**

| Stage | Table 0 (`ESID[0]=0`, Mode 0) CPU / GPU RPM (CPU Up/Dn, GPU Up/Dn °C) | Table 5 (`ESID[0]=1`, Mode 0) CPU / GPU RPM (CPU Up/Dn, GPU Up/Dn °C) |
| --- | --- | --- |
| 0 | `0 / 0` (`55/0, 52/0`) | `0 / 0` (`55/0, 52/0`) |
| 1 | `2150 / 2150` (`60/40, 55/40`) | `1920 / 1890` (`60/40, 55/40`) |
| 2 | `2350 / 2350` (`65/56, 58/53`) | `2120 / 2140` (`65/56, 58/53`) |
| 3 | `2550 / 2550` (`70/61, 61/56`) | `2270 / 2290` (`70/61, 61/56`) |
| 4 | `3180 / 3170` (`74/66, 64/59`) | `2760 / 2800` (`74/66, 64/59`) |
| 5 | `3950 / 3900` (`78/71, 67/62`) | `3500 / 3600` (`78/71, 67/62`) |
| 6 | `4950 / 4950` (`95/75, 86/65`) | `4500 / 4580` (`95/75, 86/65`) |
| 7 | `5500 / 5500` (`127/85, 127/78`) | `4850 / 4900` (`127/85, 127/82`) |
| 8–10 | `5500 / 5500` | `4850 / 4900` |
| 11 | **`6800 / 6400`** | **`4850 / 4900`** |

Modes 1–4 (`Tables 1–4` vs. `Tables 6–9`) follow the same pattern: Variant 1 (`ESID[0]=1`) scales all active fan stages down (e.g., Mode 1 cap `4500/4580` vs. `4350/4350`; Mode 2 cap `3160/3180` vs. `3600/3600`; Mode 3/4 cap `2550/2520` vs. `2850/2850`; Stage 11 **`4850/4900`** vs. **`6800/6400`**).

---

#### Sites 10–11: Hybrid-Power / Battery-Discharge CPU PL1/PL2 Step-Down — `B1:9CA8`, `B1:9CC0`

Called from `B1:9B78` (`LCALL 0x9C7E`), which selects an index `0..9` into `Table B1:8030` (8 triples of `(PL1_W, PL2_W, StepTimer)` per index; `PL1_W`/`PL2_W` are multiplied by `8` at `B1:A171`/`B1:A18F` to write `XRAM[0x0514..0x0517]` in `0.125 W` units):

- **Site 10 (`B1:9CA8` / `0x11CA8`, AC present `0x0540.0 == 1`):**
  - `ESID[0] == 0`: `R7 = 6` if `BTMD < 6` (`20/24W -> 18/22W -> 15/18W`), else `R7 = 7` (`35/42W -> 25/30W -> 15/18W`).
  - `ESID[0] == 1`: `R7 = 9` (`18/18W -> 16/16W -> 15/15W`).
- **Site 11 (`B1:9CC0` / `0x11CC0`, AC absent `0x0540.0 == 0`):**
  - `ESID[0] == 0`: `R7 = 4` if `BTMD < 6` (`20/24W -> 18/22W -> 15/18W`), else `R7 = 5` (`35/42W -> 25/30W -> 15/18W`).
  - `ESID[0] == 1`: `R7 = 8` (`18/18W -> 16/16W -> 15/15W`).

---

#### Site 12: Battery Discharge Current (`|MCUR|`) Hysteresis Recovery — `B1:9D77` (`0x11D77`)

`B1:9CD5..9DF7` monitors battery discharge current `|MCUR|` (`XRAM[0x057E..0x057F]`, negated when sign bit 7 is set). When `|MCUR|` exceeds `7840 mA` (`0x1EA0`) or `8957 mA` (`0x22FD`) for 50 samples, it sets `XRAM[0x013C] |= 0x20` (hybrid over-discharge throttle). At **`B1:9D77`**, it selects the hysteresis recovery threshold (50 consecutive samples below threshold clears `0x013C.5`):
- `ESID[0] == 0` (`B1:9D7E`): **`7300 mA`** (`0x1C84`).
- `ESID[0] == 1`:
  - `BTMD < 6` (`B1:9D89`): **`7200 mA`** (`0x1C20`).
  - `BTMD >= 6` (`B1:9D8F`): **`8226 mA`** (`0x2022`).

---

#### Site 13: Power / Load Bargraph Denominator — `B1:F6B8` (`0x176B8`)

In `B1:F660..F74E`, when `0x0B4D` is `1` (`0x0B40..0x0B41`), `2` (`0x0B42..0x0B43`), or fallback (`!= 3`), **`B1:F6B8`** loads the denominator used to normalize `XRAM[0x0799]` into a 7-bit bitmask in `XRAM[0x079D..0x079E]`:
- `ESID[0] == 0` (`B1:F6BF`): **`70`** (`0x46`).
- `ESID[0] == 1` (`B1:F6C4`): **`96`** (`0x60`).

---

## 4. ESID Initialization & Exhaustive Setter Search

1. **EC Initialization (`B0:ABCB` / `0x0ABCB`):**
   ```asm
   B0:ABCB  90 05 4E   MOV DPTR, #0x054E
   B0:ABCE  E0         MOVX A, @DPTR
   B0:ABCF  54 FE      ANL A, #0xFE    ; clear ESID[0]
   B0:ABD1  F0         MOVX @DPTR, A
   B0:ABD2  E0         MOVX A, @DPTR
   B0:ABD3  54 FD      ANL A, #0xFD    ; clear ESID[1]
   B0:ABD5  F0         MOVX @DPTR, A
   B0:ABD6  E0         MOVX A, @DPTR
   B0:ABD7  54 FB      ANL A, #0xFB    ; clear ESID[2]
   B0:ABD9  F0         MOVX @DPTR, A
   B0:ABDA  E0         MOVX A, @DPTR
   B0:ABDB  54 F7      ANL A, #0xF7    ; clear ESID[3]
   B0:ABDD  F0         MOVX @DPTR, A
   ```
   This is unconditional C-compiled bitfield clearing (`ESID = 0`). There are **no** preceding GPIO, ADC, SMBus, EEPROM, or PECI/VBIOS reads.
2. **Indirect Writes (`MOVX @R0/@R1, A`, `P2`, `DPH`, `0x0500` loops):**
   - `MOV P2, #imm` (`75 A0`) and `MOV P2, A` (`F5 A0`) have **0** occurrences in the 128 KB image.
   - `MOV DPH, #0x05` (`75 83 05`) occurs **once** at `B0:9714`, which is the `DPTR = 0x0500 | R7` helper called **only** by `B0:950A` (read) and `B0:9510` (write), which in turn are called **only** by `C:0EC7` (ACPI EC `0x80` Read) and `C:0EE7` (ACPI EC `0x81` Write).
   - No `0x0500` pointer-clear loop (`B0:A355`, `B0:B649`) touches `0x054E`.
3. **BIOS / DSDT / GPU SKU Check & Reconciling 4800/4900 RPM Community Reports:**
   - `BIOS_V1.26.fd` has **0** occurrences of `0xFE80054E` (`4E 05 80 FE`) and **0** occurrences of `ESID` outside `DSDT.aml` `Field(ERAM)` (`0x341DE`).
   - `DSDT.aml` has **0** ASL methods that read or write `ESID`.
   - `ZBJ-KQ EC 1.08` contains **0** GPU PCI IDs or SKU strings (`5060`, `5070`, `10DE`, `NVIDIA`, `GN22`).
   - **Why another `PHN16S-71` (RTX 5060) measured `4800 / 4900 RPM`:** Those speeds match Variant 1 (`4850 / 4900 RPM` in `B1:8190` Tables `5..9`). Because `ZBJ-KQ EC 1.08` unconditionally clears `ESID[3:0] = 0` at `B0:ABCB..ABDD` with zero runtime setters in EC, DSDT, or `BIOS_V1.26.fd`, a unit running `4800 / 4900 RPM` cannot be toggling `ESID[0]` at runtime in `ZBJ-KQ EC 1.08`. Instead, it must be running a **separate compile-time EC build / board-ID binary** (e.g., an RTX 5060 SKU EC image compiled with `ESID[0] = 1` or Variant 1 fan tables) or a **different EC revision** that either sets `ESID[0] = 1` or reads a hardware strap not present in `ZBJ-KQ EC 1.08`.

---

## 5. GPU Power Limits (`0x08C2`, `0x05A4`) & Thermal Throttling Thresholds

- **No Bank 3 (`B3:`) in `ZBJ-KQ EC 1.08`:** `ZBJ-KQ EC 1.08` is 128 KB (`0x00000..0x1FFFF`: Common + `B0:` + `B1:` + `B2:`). Offsets in `B3:` (`0x25D06` / `0x25DA1` / `0x25F8B`) do not exist in this image (`B1:DD06` / `B1:DDA1` / `B1:DF8B` at `0x15D06..0x15F8B` are unrelated USB/Type-C/system state routines).
- **`XRAM 0x08C2` & `0x05A4` (Confirmed vs. Unestablished):**
  - **Confirmed (`0x08C2`):** Read once at **`B2:E8BD` (`0x1E8BD`)** when `XRAM[0x0A11].0 == 1` (PECI ready), packed via `B2:EDEA`/`B2:EE0E` with `Tau = 0x21` (matching `PL1` at `B2:E939`). No `ESID[0]` site writes `0x08C2`, and its EC-side writer/exact PECI domain is **unestablished** from `0x08C2` alone.
  - **Confirmed (`0x05A4`):** Updated via **`B1:9C2B` (`0x11C2B`)** (`LCALL 0xA169; MOV DPTR, #0x05A4; LCALL 0xA273`) inside the same `B1:9B78` hybrid-power / battery-discharge step-down path as Sites 10–11 (`B1:9CA8`/`B1:9CC0`), and read at **`B2:E91D` (`0x1E91D`)** (masked `& 0x1F` into PECI packet byte `XRAM[0x0221]`). Live hardware testing previously observed `0xFE8005A4` (`16-bit`) change from `0x0918` to `0x0A78` when `ACTP` (`0xFE80056D`) was lowered, confirming it participates in adapter/hybrid-power PECI limiting; its exact physical units and CPU-vs-GPU scope remain **unestablished**.
  - **GPU TGP / Dynamic Boost:** `ZBJ-KQ EC 1.08` contains no `ESID[0]`-gated GPU `TGP` table; GPU power limits are governed by NVIDIA Dynamic Boost / VBIOS / `NVVK`/`DGDM` ACPI rather than `0x054E`.
- **Thermal Throttling & Hybrid-Power Tables (Confirmed):**
  - **Hybrid-Power Step-Down (`B1:9CA8`, `B1:9CC0` -> `B1:8030`):** 10-row × 8-triple `(PL1_W, PL2_W, StepTimer)` table; `ESID[0] == 0` uses Rows `4..7` (`20/24W..15/18W` or `35/42W..15/18W`), `ESID[0] == 1` uses Rows `8..9` (`18/18W -> 16/16W -> 15/15W`).
  - **Battery Over-Discharge Hysteresis (`B1:9D77`):** Triggers `0x013C.5` above `7840 mA` / `8957 mA` (50 samples) and recovers below `7300 mA` (`ESID[0]=0`) or `7200 mA` / `8226 mA` (`ESID[0]=1`).
  - **Power/Load Bargraph (`B1:F6B8`):** Normalizes `XRAM[0x0799]` by `70` (`ESID[0]=0`) or `96` (`ESID[0]=1`).
  - **Critical CPU/GPU Thermal Trip (`B0:879B..8820`):** Compares `CTMP` (`XRAM[0x0558]`) and `GTMP` (`XRAM[0x0559]`) against thresholds selected by `B0:896D` (`FANM < 2` vs. `FANM >= 2`). For `FANM < 2` (Modes 0/1: Turbo/Performance), trip = **`115 °C`** (`0x73`) and recovery = **`113 °C`** (`0x71`); for `FANM >= 2` (Modes 2+: Balanced/Quiet/Eco), trip = **`103 °C`** (`0x67`) and recovery = **`101 °C`** (`0x65`). Three consecutive trips (`XRAM[0x08CE] >= 3`) assert `XRAM[0x1607].0` and `XRAM[0x01A1].4`. (Not gated by `ESID[0]`.)

---

## 6. ACPI `VERM` (`0x62`/`0x66`) vs. `ERAM` `SystemMemory` (`0xFE800500`) vs. EC2I (`0x2E`/`0x2F`)

- **DSDT `VERM` vs. `ERAM` (`HKLM\HARDWARE\ACPI\DSDT\ACRSYS\ACRPRDCT\00000002`):**
  - `0x33B7A`: `OperationRegion(VERM, EmbeddedControl, 0x00, 0xFF)` (255 bytes over ACPI EC `0x62`/`0x66`). EC's `0x80` (`Read_EC`) handler (`C:0EC7 -> C:64CA -> B0:950A -> B0:9709`) maps `EC[0x4E]` to `XRAM[0x054E]`.
  - `0x340BE`: `OperationRegion(ERAM, SystemMemory, 0xFE800500, 0x0100)` (256 bytes at host physical MMIO `0xFE800500..0xFE8005FF`, directly mapped to EC `XRAM 0x0500..0x05FF`; `Field(ERAM)` uses `ByteAcc, NoLock, Preserve`). Adjacent `SystemMemory` regions in `DSDT.aml` include `EMBX`/`EMBY` (`0xFE800A00`, `0x0100`), `ERM4` (`0xFE800400`, `0x0100`), `ERM6` (`0xFE800600`, `0x0100`), `EROM` (`0xFE800900`, `0x0100`), `EUBC` (`0xFE800B00`, `0x0100`), and `ERM2` (`0xFE800F00`, `0x0100`).
- **Why `PreySense.Core/Hardware/` must NOT use `0x62`/`0x66`:** `PreySenseDriver.sys` only exposes raw `IOCTL_PORT_READ` (`0x80006430`) and `IOCTL_PORT_WRITE` (`0x80006434`) without acquiring Windows `ACPI.sys`'s EC Global Lock. Reading `0x62`/`0x66` directly would race with `ACPI.sys` battery/thermal/lid transactions.
- **EC2I (`0x2E`/`0x2F`) Synchronization Caveat:** `PreySenseDriverBackend.TryReadIteEcXramByte` (`0x2E`/`0x2F` `EC2I` `D2ADR`/`D2DAT` registers `0x11`/`0x10`/`0x12`) avoids `0x62`/`0x66`. Its `_lock` serializes **PreySense's own internal threads**, **not** external system software (BIOS/SMM, ACPI, or third-party monitors) that might concurrently touch `0x2E`/`0x2F`.
- **Read-Only `ERAM` MMIO (`PreySenseDriver.sys` `IOCTL_PHYS_READ` `0x80006498`):** `PreySenseDriverBackend.ReadPhysicalByte(0xFE80054E)` can safely read `0x054E` read-only without touching `0x62`/`0x66` or `0x2E`/`0x2F` (single-byte MMIO reads are stateless and byte-atomic, and PreySense already uses `IOCTL_PHYS_READ` for `ERM4` `0xFE800400` and `ERAM` `ACTP` `0xFE80056D`). Caveats: (1) multi-byte `ERAM` fields (`PL1H/L`, `MCUR`, `0x05A4..0x05A5`) updated bytewise by the 8051 EC can experience torn reads without retry-until-equal; (2) host MMIO reads do not acquire ACPI `MUT1` (`0x33B74`) and must remain strictly read-only; (3) `0xFE800500` is platform/BIOS-specific (e.g., `PHN16-71` uses `0xFE708400`/`0xFE708500`), whereas EC2I addresses `XRAM 0x054E` directly.
