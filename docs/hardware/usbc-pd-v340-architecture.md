# USB-C Power Delivery Historical Audit & v3.3.5 Implementation

**Target Platform:** Acer Predator Helios Neo 16S AI (`PHN16S-71`)  
**EC Firmware Audited:** `ZBJ-KQ EC 1.08` (`C:\Windows\Firmware\BIOS_V1.26.fd` @ `0x1E6B50..0x20EB50`, 160 KB `0x28000` bytes: Common `C:` + `B0..B3`; ITE `IT5570` 8051)  
**Live ACPI / Windows Evidence:** `DSDT` `OperationRegion(EUBC, SystemMemory, 0xFE800B00, 0x0100)` (`0x34573`), `UBTC` (`0x3A75`/`0x35012`), PnP `ACPI\USBC000\0` (`UCM-UCSI ACPI Device`, Status `OK`)  
**Scope & Safety:** Read-only firmware/ACPI/codebase audit. No `.cs`/`.xaml` files modified, no unidentified PD registers written, and no unverified controls exposed in v3.3.5.

---

## 1. Historical Audit (Git & Existing Docs)

| Artifact / Commit | Scope | Relevance to USB-C PD Input |
| --- | --- | --- |
| Commit `2ea82c44a3a3e7d38c6851a51e1409a30fb08767` | Initial `ACTP` (`0xFE80056D`) adapter power-limit preset slider (`AdapterPowerLimitService.cs`, `TuningSettingsWindow.xaml`) | Targets **barrel DC** `ACTP` preset (`0x07`=180W, `0x08`=230W, `0x09`/`0x0A` later corrected in `6f30830` and `b2a39fe`). Does **not** manage USB-C PD input. |
| Commit `5e104ecf838b8c001ec4b1391afd1ac37dcf566b` | USB Power-Off Charging via `APGe` WMI function `0x04` (`WmiController.cs`, `MainViewModel.UsbCharging.cs`) | Controls **outbound** Type-A/always-on USB charging cutoff (`0/10/20/30%` battery floor) when the laptop is off. **Completely distinct from USB-C PD input.** |
| [ec-native-igpu-and-power-research.md](ec-native-igpu-and-power-research.md) | `ZBJ-KQ EC 1.08` `VGAF`/`UMAS`, `ACTP` `B1:8178` -> `0x05DE..0x05DF` -> TI `BQ24780S`/`BQ24800`, and `0x0A0C.4` | Established that `0x0A0C.4` is driven by `0x0B16.0` (not `VGAF`/`UMAS`) and that `0x05DE..0x05DF` tracks `B1:8178[ACTP]` live. |
| [ec-xram-0x054e-research.md](ec-xram-0x054e-research.md) | `ESID[0]` (`0x054E.0`) & `BQ24780S`/`BQ24800` config | Confirmed `XRAM[0x0256] == 5` selects TI `BQ24780S`/`BQ24800` (SMBus `0x09` (7-bit; write address byte `0x12`)), and noted `B1:DD06`/`DDA1`/`DF8B` belong to USB-C/PD routines. |
| [acer-adapter-limit-and-quick-settings-investigation.md](acer-adapter-limit-and-quick-settings-investigation.md) | `PHN16S-71` SKU (`230 W`, `19.5 V / 11.8 A`) & battery supplementation | Documented battery drain under sustained 180–220 W CPU+GPU load and `0x05A4` movement with `ACTP`. |

---

## 2. EC Execution Flow

`ZBJ-KQ EC 1.08` implements a dual-port USB-C PD state machine in **Bank 1 (`B1:C080..E1A0`)**, bridged to Windows UCSI via **`EUBC` (`0x0B00..0x0BFF`)**, and coupled to power-source arbitration and charger current programming in **`B1:F22E..F9A4`**:

1. **Initialization (`B0:BADF`):** Clears `XRAM[0x0B16] = 0` (Port 0 PD status) and `XRAM[0x0B27] = 0` (Port 1 PD status).
2. **I2C/SMBus Transport (`B1:C885` -> `B1:C513..C65D`):**
   - `B1:C885` stages I2C/SMBus command metadata in `0x0B00..0x0B07` (TX buffer `0x0E50..`, RX buffer `0x0E00..`) and sets `0x0B00.0 = 1`.
   - `B1:C513..C5F2` drives the ITE `IT5570` SMBus/I2C controller block (`0x1C47..0x1CAA`, `0x1CA1 = 0x5D` when active, `0x1CA0 = 0xFE`, `0x1CAA = 0x03`).
3. **PD Controller Polling & State Machine (`B1:C080..E1A0`):**
   - Uses `0x0B09` (active command/state) and `0x0B0A` (sub-step) to poll 16-bit big-endian PD registers:
     - `B1:D07A`: reads `0x100C` (Port 0) / `0x200C` (Port 1) -> `0x0B16` / `0x0B27` (1 byte, `PD_STATUS`).
     - `B1:D0E7`: reads `0x1008` (Port 0) / `0x2008` (Port 1) -> `0x0B17..0x0B18` / `0x0B28..0x0B29` (2 bytes, `TYPEC_STATUS`).
     - `B1:D2C6` / `B1:D311`: reads `0x1000`/`0x2000` (16 bytes) and `0x1010`/`0x2010` (4 bytes, active PDO/RDO).
     - `B1:D154` / `B1:D19E` / `B1:DE44` / `B1:DF3C`: writes `0x1006`/`0x2006`, reads `0x002C` -> `0x0ED6`, and sends port-control commands (`0x18 14 A1 02 05 ...` for Port 0, `0x28 14 A1 02 05 ...` for Port 1).
4. **Attach / Detach & Role Handling (`B1:DC2C..DDAB` & `B1:E0A2..E19F`):**
   - **Port 0 (`B1:DC48..DCEE`):** Checks `0x0B16.0` (attached).
     - **Attached (`1`):** Sets `0x0ED9 = 0x1E`, sets **`0x0A0C |= 0x10` (`B1:DC55`)**, and checks `(0x0B16 & 0x1C) == 0x08` -> sets `0x0562 |= 0x80`.
     - **Detached (`0` at `B1:DC89`):** Clears `0x0B48`, `0x0B44..0x0B45`, `0x0B40..0x0B41`, `0x0B14..0x0B15`, `0x0B17..0x0B18`, `0x0B39..0x0B3A`, `0x0B0E`, **`0x0A0C &= ~0x10` (`B1:DCC7`)**, `0x0ECE.0`, `0x0562.7`, `0x0565.4`, `0x0B3D.1/.3`, `0x0B2F.2`, calls `B1:F2A9(9)` to re-evaluate active power source, and resets `0x0B09 = 0xFF`.
   - **Port 1 (`B1:DD1B..DDAB`):** Mirror of Port 0 using `0x0B27.0`, `0x0B49`, `0x0B46..0x0B47`, `0x0B42..0x0B43`, `0x0B25..0x0B26`, `0x0B28..0x0B29`, `0x0B2E`, `0x0ECE.1`, `0x0562.5`, `0x0565.5`, `0x0B3D.2/.4`, **`0x0B2F.3` (`B1:DDA1`)**, and calls `B1:F2A9(0x0A)`. Note: Port 1 does **not** touch `0x0A0C.4`.
   - **Note on `B1:DD06` & `B1:DF8B`:** `B1:DD05..DD10` is Port 1 state-machine step `0x01` (`0x0B0A == 1`) transitioning to `0x0B27` attach check; `B1:DF8B` is inside Port 1 I2C command setup (`B1:DF33..DFDB`) jumping to `B1:DFA9` after setting `0x0ED7 = 3` when `0x0130 == 0x33`.
5. **Active Power Source Selection (`B1:F2A9..F5CE`):**
   - Evaluates Barrel DC present (`0x1603.0`), Barrel wattage (`0x012E..0x012F`, 16-bit BE), PD Port 0 wattage (`0x0B48`), PD Port 1 wattage (`0x0B49`), and minimum PD threshold (`0x01CC..0x01CD`: `45 W` if `ACTP` is `65 W`, `90 W` if `ACTP` is `180/230/330 W`).
   - Writes **`0x0B4D`**: `0` = Battery/None, `1` = USB-C PD Port 0, `2` = USB-C PD Port 1, `3` = Barrel DC. Logs decision trace code `0x01..0x2E` in `0x0B4C`.
6. **Charger Input-Current Programming (`B1:F5CE..F8C6`):**
   - On `0x0B4D` change (`B1:F5D1..F600`) or `ACTP` change (`B3:82D1 -> B1:F959`), calls `B1:F867` to compute `0x05DE..0x05DF` (LE) and triggers `LCALL 0x9A01` (`B1:F95C`) to write TI `BQ24780S`/`BQ24800` `InputCurrent()` (`0x09` 7-bit, reg `0x3F`).

---

## 3. Register Map and Bit Ownership

### 3.1 EC XRAM & `EUBC` (`0xFE800B00..0xFE800BFF`)

| XRAM / MMIO | DSDT `EUBC` | Width / Format | Owner (Writers) | Readers / Meaning |
| --- | --- | --- | --- | --- |
| `0x0A0C` bit 4 | — | 1-bit flag | `B1:DC55` (set), `B1:DCC7` (clear), `B0:AB91` (init 0) | Port 0 USB-C PD attach mirror (`0x0B16.0`). Unrelated to `0x054E` (`VGAF`/`UMAS`). |
| `0x0B0E` bit 1 | `P1DI` | 1-bit | `B1:DC89` (clr), PD state machine | Port 0 direction/state exposed to ACPI `EUBC`. |
| `0x0B16` | — | `uint8` bitfield | `B1:D07A` (from `0x100C`), `B0:BAE0`/`B1:C9D9` (clr) | Port 0 `PD_STATUS`: bit `0` = attached/contract; bits `[4:2] == 0x08` (`010b`) -> `0x0562.7`. |
| `0x0B17..0x0B18` | — | 16-bit | `B1:D0E7` (from `0x1008`), `B1:DCA8` (clr) | Port 0 `TYPEC_STATUS`; `0x0B18.0` & `0x0B18.2` checked at `B1:DDE3`/`E10A`. |
| `0x0B27` | — | `uint8` bitfield | `B1:D07A` (from `0x200C`), `B0:BAE4`/`B1:CA21` (clr) | Port 1 `PD_STATUS`: bit `0` = attached/contract; bits `[4:2] == 0x08` -> `0x0562.5`. |
| `0x0B28..0x0B29` | — | 16-bit | `B1:D0E7` (from `0x2008`), `B1:DD6B` (clr) | Port 1 `TYPEC_STATUS`; `0x0B29.0` checked at `B1:DDF2`. |
| `0x0B2E` bit 1 | `P2DI` | 1-bit | `B1:DD8E` (clr), PD state machine | Port 1 direction/state exposed to ACPI `EUBC`. |
| `0x0B40..0x0B41` | — | 16-bit **BE** (`10 mA`/LSB) | `B1:C19C` (set), `B1:C9A4`/`D219`/`DC94` (clr) | Port 0 negotiated PDO/RDO current (`bits [9:0]` of `0x0E00..0x0E01`). |
| `0x0B42..0x0B43` | — | 16-bit **BE** (`10 mA`/LSB) | `B1:C3FC` (set), `B1:C9EA`/`D244`/`DD57` (clr) | Port 1 negotiated PDO/RDO current (`bits [9:0]` of `0x0E00..0x0E01`). |
| `0x0B44..0x0B45` | — | 16-bit **BE** (`50 mV`/LSB) | `B1:C1C2` (set), `B1:C9AA`/`D21F`/`DC8E` (clr) | Port 0 negotiated PDO/RDO voltage (`bits [19:10]` of `0x0E01..0x0E02`). |
| `0x0B46..0x0B47` | — | 16-bit **BE** (`50 mV`/LSB) | `B1:C422` (set), `B1:C9F0`/`D24A`/`DD51` (clr) | Port 1 negotiated PDO/RDO voltage (`bits [19:10]` of `0x0E01..0x0E02`). |
| `0x0B48` | `TCP1` | `uint8` (Watts) | `B1:C1F0` (set), `B1:C9B0`/`D225`/`DC8A` (clr) | Port 0 negotiated power: `(V_50mV * 5 / 100) * I_10mA / 100`. |
| `0x0B49` | `TCP2` | `uint8` (Watts) | `B1:C450` (set), `B1:C9F6`/`D250`/`DD4D` (clr) | Port 1 negotiated power (Watts). |
| `0x0B4A` | `PPPT` | `uint8` | `B1:F5FC`, `B1:F517` | Active power port mirror (`0x0B4D`). |
| `0x0B4D` | — | `uint8` enum | `B1:F975` (`1`), `B1:F99B` (`2`), `B1:F9EB` (`3`), `B1:F977` (`0`) | Active power source: `0`=Battery, `1`=PD Port 0, `2`=PD Port 1, `3`=Barrel DC. |
| `0x0BA0..0x0BCF` | `VER1..MGOF` | 48-byte UCSI | EC PPM / ACPI `UBTC` OPM | Standard UCSI mailbox (`VER`, `RSV`, `CCI[4]`, `CTL[8]`, `MGI[16]`, `MGO[16]`). |

### 3.2 Related `ERAM` (`0xFE800500..0xFE8005FF`) & EC2I Registers

| XRAM / MMIO | Width / Format | Owner | Meaning |
| --- | --- | --- | --- |
| `0x012E..0x012F` | 16-bit **BE** (Watts) | `B1:F8C7..F958` (boot / `0x0A05=0x98`) | Firmware barrel adapter wattage label (e.g. `230 W` = `0x00E6` for `ACTP=0x08`). |
| `0x01CC..0x01CD` | 16-bit **BE** (Watts) | `B1:F91B..F951` (from `ACTP`) | Minimum PD wattage threshold (`45 W` if `ACTP` is `65W`, `90 W` if `180/230/330W`). |
| `0x056D` (`ACTP`) | `uint8` (`0..11`) | `B0:ABBD` (init `0x08`), Host MMIO | Barrel DC adapter preset ID. |
| `0x05DE..0x05DF` | 16-bit **LE** | `B1:F892..F89D` | Staged value written to TI `BQ24780S`/`BQ24800` SMBus `0x09` (7-bit; write address byte `0x12`) reg `0x3F` (`InputCurrent()`). |
| `0x1603` bit 0 | 1-bit | EC hardware/GPIO | Barrel DC adapter physical presence (`AC_IN`). |

---

## 4. PD Controller Identification

- **Charger IC (family inference; exact variant unverified):** **Texas Instruments `BQ24780S` / `BQ24800`** (`XRAM[0x0256] == 5`, descriptor table `B0:8313` Manufacturer ID `0x0040`, SMBus slave `0x09` (7-bit; write address byte `0x12`), registers `0x12`, `0x37`, `0x39`, `0x3B`, `0x3C`, `0x3D`, `0x3F`).
- **USB-C PD Controller (Protocol Verified, Exact Silicon Unlabeled):**
  - Subsequent offline ZBJ-KQ 1.08 descriptor tracing identifies PD traffic on SMBus E at 7-bit address `0x08`. The `0x5D` value written to `0x1CA1` is an ITE controller command, not an I2C wire address.
  - Uses **16-bit register addressing** with per-port `0x10xx` / `0x20xx` banks (`0x0001`, `0x002C`, `0x1006/0x2006`, `0x1008/0x2008` `TYPEC_STATUS`, `0x100C/0x200C` `PD_STATUS`, `0x1010/0x2010` active PDO/RDO, `0x1800/0x2800` UCSI/command), matching **Infineon/Cypress EZ-PD CCG5 / CCG6 HPIv2** architecture.
  - No ASCII part-number string (`CCG*`, `CYPD*`, `TPS*`, `RTS*`) appears in `ZBJ-KQ EC 1.08`; exact silicon ID requires reading `0x0B32` (populated from `0x0001` at `B1:C094`) or inspecting Windows USB/UCSI device hardware IDs.

---

## 5. Negotiated Voltage / Current Telemetry Availability

- **Directly Available in EC `EUBC` (`0xFE800B00`):**
  - `B1:C18A..C1F4` (Port 0) and `B1:C3EA..C454` (Port 1) decode standard USB PD **Fixed Supply PDO/RDO** fields:
    - **Current (`0x0B40..0x0B41` / `0x0B42..0x0B43`)**: 16-bit BE in `10 mA` units (`bits [9:0]`).
    - **Voltage (`0x0B44..0x0B45` / `0x0B46..0x0B47`)**: 16-bit BE in `50 mV` units (`bits [19:10]`).
    - **Wattage (`0x0B48` `TCP1` / `0x0B49` `TCP2`)**: `uint8` Watts (`0..255 W`).
  - **EPR (Extended Power Range) Support:** Not implemented in `ZBJ-KQ EC 1.08`. Only Fixed Supply PDO decoding is present; `TCP1`/`TCP2` are `uint8` Watts (capped at 255 W), and `B1:F8C7` tops out at `ACTP 0x0A = 140 W` (`0x8C`) for SPR/PD-level presets (and `0x09 = 330 W` / `0x0B = 400 W` for barrel DC).
- **Windows Interface:** `ACPI\USBC000\0` (`UCM-UCSI ACPI Device`) is present and `OK`, backed by `EUBC` `0x0BA0..0x0BCF`.

---

## 6. Input-Current Enforcement Path

```
Barrel DC (0x0B4D == 3):
  ACTP (0x056D) -> B1:8178[2*ACTP] (16-bit BE mA) -> 0x079D..0x079E -> B1:F642 -> 0x05DE..0x05DF (LE) -> TI-compatible charger 0x09 (7-bit) reg 0x3F

USB-C PD (0x0B4D == 1 or 2):
  0x0B40..0x0B41 / 0x0B42..0x0B43 (10 mA units) -> 0x079D..0x079E -> B1:F642 -> (>> 1 at B1:F87A) -> 0x05DE..0x05DF (LE) -> TI-compatible charger 0x09 (7-bit) reg 0x3F
```

- When `0x0B4D != 3` (USB-C PD active), `B1:F87A` right-shifts the `B1:F642` output by 1 bit (`÷ 2`) before writing `0x0793..0x0794` and byte-swapped **LE** `0x05DE..0x05DF`.
- `B1:F95C` (`LCALL 0x9A01`) + `0x0242 |= 0x81`, `0x0244 |= 0x55`, `0x0245 |= 0x01` dispatches the SMBus write to `BQ24780S`/`BQ24800` `InputCurrent()` (`0x3F`).
- **Important Caveat:** As documented in [ec-native-igpu-and-power-research.md](ec-native-igpu-and-power-research.md) §5.1, charger sense-resistor scaling (`RSNS_RAC` / `InputCurrent()` LSB) is not yet proven against a wall meter.

---

## 7. Relationship to ACTP and Battery Supplementation

- **Barrel DC vs. USB-C PD `ACTP` Sharing:**
  - `ACTP` (`0x056D`) and `B1:8178` govern **Barrel DC (`0x0B4D == 3`)** input current.
  - `ACTP` indirectly affects USB-C PD by setting the minimum acceptable PD wattage `0x01CC..0x01CD` (`45 W` vs `90 W` at `B1:F91B..F951`).
  - When USB-C PD is selected (`0x0B4D == 1` or `2`), `B1:F800` and `B1:F66D` read `0x0B40..0x0B43` instead of `B1:8178[ACTP]`.
  - **Shared/Coupled Risk:** `B3:DE5E` / `B3:DED2` (PECI staging `0x08C2`/`0x08C4`/`0x08C6`/`0x05A4`) switches on `ACTP` (`0x056D`) directly, whereas CPU `PL1`/`PL2` (`B0:99C7..9E76`) and the power bargraph (`B1:F65D`) switch on `0x0B4D`.
- **Battery Supplementation:**
  - Under USB-C PD (typically `≤ 100 W` / `≤ 140 W`), total system demand under gaming load exceeds PD input, so TI `BQ24780S`/`BQ24800` hybrid-power mode supplements from the battery (`MCUR` `0x057E..0x057F` negative = discharging).
  - If `|MCUR|` exceeds `7840`/`8957 mA` for 50 samples, `B1:9CD5..9DF7` sets `XRAM[0x013C] |= 0x20` and steps down CPU `PL1`/`PL2` via `B1:9CA8` (`B1:8030` tables).

---

## 8. Verified vs. Hypothesized Behavior

| Claim | Status | Evidence |
| --- | --- | --- |
| `APGe` WMI `0x04` is USB Power-Off Charging (outbound), not USB-C PD input | **Verified** | `WmiController.cs` (`0xA1F04`/`0xA0F04`..`0x1E0F04`), `MainViewModel.UsbCharging.cs` |
| `0x0A0C.4` is driven by `0x0B16.0` (Port 0 PD attach/detach) | **Verified** | `ZBJ-KQ EC 1.08` `B1:DC48..DCC7` |
| `0x0B40..0x0B49` hold Port 0/1 PDO current (`10 mA`), voltage (`50 mV`), and wattage (`W`) | **Verified** | `B1:C18A..C1F4`, `B1:C3EA..C454`, `DSDT` `EUBC` (`TCP1`/`TCP2`) |
| `0x0B4D` selects active power source (`0`=Batt, `1`=PD0, `2`=PD1, `3`=Barrel) | **Verified** | `B1:F2AE..F5CE`, `B1:F65D..F884` |
| `0x0B4D != 3` halves `B1:F642` output (`>> 1`) before writing `0x05DE..0x05DF` | **Verified** | `B1:F87A..F89D` |
| Windows `UCM-UCSI ACPI Device` (`ACPI\USBC000\0`) is active and backed by `EUBC` `0x0BA0..0x0BCF` | **Verified** | Live `Get-PnpDevice`, `DSDT` `EUBC` (`0x34573`) |
| Exact PD controller silicon is Cypress/Infineon CCG5/CCG6 | **Hypothesized** | 16-bit HPIv2-style register map (`0x1008`/`0x100C`/`0x1010`), `0x0B32`; later descriptor trace identifies SMBus E target `0x08` (7-bit), not `0x2E`. Exact silicon still needs independent identification |
| Electrical watts drawn over USB-C PD match `TCP1`/`TCP2` or `0x05DE` | **Hypothesized** | Requires live USB-C PD charger + inline USB-C power meter validation |
| Live USB-C-only session: `0x0B4D=2`, Port1 `20 V / 5 A / 100 W`, `TCP2=100`, `0x05DE=1728` | **Live verified** | `2026-12-01-usbc-pd-live-capture-usb-c-pd1-20261202-052050Z.txt` vs barrel capture; see §11 |
| `ACTP` remains barrel preset while USB-C is active inlet | **Live verified** | `ACTP=0x08` during 100 W PD1 session |
| Host MSR `0x65C` does not follow USB-C EC platform staging | **Live verified** | Staging `90/90/80 W`; host PLATFORM `310/310 W` |

---

## 9. v3.3.5 Production Implementation (Core)

Shipped as **read-only** PreySense.Core telemetry (not deferred to v3.4.0):

1. **`EcPowerInletTelemetry` / `EcDiagnosticsReader.TryReadPowerInletTelemetry`**
   - Gated to verified Predator ERAM (`ERM4` signature); unsupported layouts return unavailable.
   - Active inlet from `0x0B4D` with mirror `0x0B4A` (mismatch → Unknown, no stale contract).
   - Fixed Supply contract: active port, V (`50 mV` LSB), I (`10 mA` LSB), TCP watts, validity vs attach + V×I consistency.
2. **AC/battery policy compatibility**
   - `EcPowerInletTelemetrySelection.ToAcBatteryKind` maps Battery→Battery, Barrel/USB-C→Ac.
   - Existing `PowerSourceKind` mode policy unchanged; inlet is additive detail.
3. **Barrel ACTP gating**
   - `AdapterPowerLimitService.GetBarrelPresetApplicability` / `ApplyPreset` allow Predator ACTP on battery, USB-C or barrel; charger staging verification remains barrel-conditional. Non-Predator ProjectHook still refuses USB-C-driven writes.
   - Configured barrel preference in `preysense.json` survives an inlet transition. The inlet and slider refresh paths observe that transition without reapplying ACTP.
4. **Hardware Diagnostics**
   - Distinguishes active inlet, USB-C contract, barrel ACTP preset, EC-requested CPU PL, host MSR `0x65C`, GPU limits, and battery supplementation.
5. **Antigravity UI contract:** `artifacts/antigravity-usbc-power-contract.md`.

### Explicit non-goals (unchanged)

- Do **not** write PD controller registers, `EUBC` UCSI mailbox (`0x0BA0..0x0BCF`), or `0x0B4D`.
- Do **not** auto-write adapter / CPU / GPU limits from negotiated `TCP` watts.
- Do **not** claim EPR (>140 W) support or treat negotiated watts as instantaneous draw / MSR as enforcement proof.

---

## 10. Hardware Validation Requirements

Live promotion checklist (Port1 done; remaining items stay open research):
1. **Live `EUBC` Read-Only Probe (`PHN16S-71`):**
   - Read `0xFE800B4D`, `0xFE800B48`, `0xFE800B49`, `0xFE800B16`, `0xFE800B27`, `0xFE800B32`, `0xFE800B40..0x0B47`, `0xFE80056D`, `0xFE8005DE..0x05DF`, and `0xFE80057E..0x057F` across:
     - Barrel DC only (`230 W`) — **done** (`0x0B4D=3`, TCP `0/0`, `0x05DE=5632`)
     - USB-C PD Port 0 only (e.g., `65 W` / `100 W` / `140 W` charger) — **pending**
     - USB-C PD Port 1 only — **done** (`0x0B4D=2`, `20 V/5 A/100 W`, `TCP2=100`, `0x05DE=1728`)
     - Simultaneous Barrel DC + USB-C PD (verify `0x0B4D` arbitration and `0x05DE` halving when PD is active) — **pending**
     - USB-C PD sink/phone or unpowered hub attached (verify `0x0B16.0` / `0x0B16[4:2]` / `0x0B48 == 0` distinction) — **pending**
2. **Inline USB-C Power Meter & Sense-Resistor Check:**
   - Compare negotiated `TCP1`/`TCP2` (`V × I`) and `0x05DE` against actual inline USB-C meter volts/amps/watts under idle and load. (**Still open** — `TCP` matched `V×I` at 100 W, but wall/input electrical proof deferred.)
3. **No-Write & ACPI Coexistence Check:**
   - Confirm read-only `IOCTL_PHYS_READ` on `0xFE800B00..0xFE800BFF` causes zero UCSI (`ACPI\USBC000\0`) glitches or `0x62`/`0x66` contention. (**Pass for this session:** UCSI stayed `OK`.)

---

## 11. Live USB-C-Only Validation (2026-12-01 / capture UTC 2026-12-02)

Read-only capture while USB-C was the active inlet (barrel not winning arbitration). Full table: `artifacts/ec-research/2026-12-01-usbc-vs-barrel-comparison.md`.

### Confirmed this session

| Item | Value |
| --- | --- |
| Active source | `0x0B4D=2` (**USB-C PD Port 1**), mirror `0x0B4A=2`, trace `0x0B4C=0x17` |
| Attach | Port1 `0x0B27=0x89` attached; Port0 clear; `0x0A0C.4` clear |
| Contract | Port1 **20.00 V / 5.00 A / 100 W**; `TCP2=100`; `V×I` delta **0 W** |
| Charger staging | `0x05DE=1728` (vs barrel `5632`) |
| `ACTP` | Remained `0x08` / 230 W **label** (not the PD contract) |
| EC CPU PL1/PL2 requested | **40 / 50 W** (source-aware vs typical barrel 90 / 160 W) |
| EC platform PECI staging | **90 / 90 / 80 W** (`08C2/C4/C6`); hybrid `0x05A4` **80 W** |
| Host MSR `0x65C` | **310 / 310 W** (unchanged; still not EC-driven) |
| Battery | Idle `0 mA` at ~79% / 15.4 V; Win32 AC available |
| UCSI | `ACPI\USBC000\0` Status **OK** |

### v3.3.5 production status

**Implemented in Core (capability-gated):** active source (`0x0B4D`/`0x0B4A`), active port, negotiated Fixed-Supply V/I/W with consistency checks, Hardware Diagnostics distinctions, and inlet-independent Predator ACTP with barrel-conditional staging verification. Frontend wiring: Antigravity via `artifacts/antigravity-usbc-power-contract.md`.

**Still forbidden:** PD/UCSI writes, auto-writing adapter/CPU/GPU limits from `TCP` watts, presenting `ACTP` as USB-C power control, or claiming host PSYS / wall watts.
