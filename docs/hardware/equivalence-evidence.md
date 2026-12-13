# Firmware Equivalence Evidence

This document records the static binary and physical hardware evidence used to group Acer Predator and Nitro models by equivalent EC handlers. All static counts below were measured with `tools/hardware-research/analyze_ec_batch.py` against deduplicated EC images.

## Group 1: Quanta ITE IT5570 `12x11` + Direct EFN1/EFN2 (`PHN16S-71` ↔ `PHN16-73`)

- **Models:** `Predator PHN16S-71` (`ZBJ-KQ` EC 1.08, `sha256=8152e02dd2bb046ae363431f56ca82481cb6b78aa1646579d2dedcfee809ef11`) and `Predator PHN16-73` (`Macan_ARX` / `ZBJ-ACD` EC 1.08, live hardware).
- **Shared Handler Semantics:**
  - Same `0xFE800500` ERAM / `0xFE800400` ERM4 base.
  - Same `12x11` coupled native fan table at XRAM `0x0800..0x0883` with immutable Stage 11 terminal ceiling, `0x054E` cooling-group selector (`ZBJ-KQ` bit 0; `Macan_ARX` bits 0..2), `0x016F` loaded-slot index, and `0x0554` `FANM`.
  - Same Direct EC Boost path: `0x0549` (`EFN1`), `0x054A` (`EFN2`), `0x0564` mask `0x30` (Custom ownership), `0x0563` bit 4 (Max override), and BIOS SMM/ACPI cached/mirror registers `0xFE800AF0..0xFE800AF2` (`0x05` Auto, `0x0F` Custom, `0x0A` Max while `0x0564` stays `0x71`, and `0x0AF1`/`0x0AF2` cached CPU/GPU percentages; physically verified on both `PHN16S-71` and `PHN16-73`, while EC 8051 `ZBJ-KQ` has 0 `MOV DPTR, #0x0AF0` instructions because BIOS SMM owns `0xFE800AF0..0xFE800AF2`).
  - Same telemetry & charging fields: `CTMP` (`0x0558`), `GTMP` (`0x0559`), `CPUF` (`0x055C`), `GPUF` (`0x056A`), `ACTP` (`0x056D`), and USB power-off charging (`0x0564` bit 7 / `0x05D2`).
- **Qualification Impact:** `PHN16-73` (`Macan_ARX` EC 1.08) is **newly production-qualifiable** for `DirectEcBoostSupported`, `HybridAbsoluteSoftwareSupported`, `FirmwareTableSupported`, and `ACTP` (230/330 W). Note that `0x0563` bit 2 (`ODST`) is unreliable for LCD overdrive on `PHN16-73` (use UEFI variable) and `EcGpuTempTelemetryQualified` requires explicit `GTMP`/`VGAF` verification.

## Group 2: Quanta ITE IT5570 Direct-EFN / EUBC / ACTP Parity (`PHN16S-71` ↔ `PH16-73`)

- **Models:** `Predator PHN16S-71` (`ZBJ-KQ` EC 1.08) and `Predator PH16-73` (`Emira_ARX / ZPC` EC 1.05, `sha256=f87fdb1f2fe8593817b71fa0d6fbae25ffc716df9711e9dc99b479f737d0c1eb`).
- **Static 8051 `MOV DPTR` Evidence (`analyze_ec_batch.py`):**
  - `0x016F` (`loaded_slot`): `1` hit vs `1` hit
  - `0x0549` (`efn1_cpu_pct`): `3` hits vs `3` hits
  - `0x054A` (`efn2_gpu_pct`): `3` hits vs `3` hits
  - `0x0554` (`fanm`): `10` hits vs `10` hits
  - `0x0563` (`max_ovr_odst`): `40` hits vs `40` hits
  - `0x0564` (`custom_flags_usbc`): `28` hits vs `28` hits
  - `0x056D` (`actp`): `9` hits vs `9` hits
  - `0x0AF0` (`90 0A F0` byte sequence): `3` hits vs `3` hits (both are `90 90 0A F0` = `MOV DPTR, #0x900A; MOVX @DPTR, A` in 8051 EC; `0xFE800AF0..0xFE800AF2` are BIOS SMM/ACPI registers, physically verified on `PHN16S-71` and pending live verification on `PH16-73`)
  - `0x0B4D` (`eubc_inlet`): `68` hits vs `76` hits
- **Key Difference:** `ZPC` uses an `11x11` independent CPU/GPU fan table (`0x10148`, XRAM `0x0800..0x0878`, Stage 10 terminal ceiling `6000/6100` RPM) rather than `ZBJ-KQ`'s `12x11` coupled table.
- **Qualification Impact:** The Emira_ARX BIOS V1.53 / ZPC 1.05 reports physically verify Turbo/AC Firmware Custom, independent CPU response, fan stop and restart, Software Custom and Auto restoration. The same report series verifies barrel ACTP 330 → 230 → 330 W and charger staging 8064 → 5632 → 8064. These captures establish the register transition and staging. The cached Direct Boost path is now firmware-qualified for this BIOS through the handler comparison below. Non-Turbo native fan slots and electrical enforcement remain outside the verified scope. [Issue #94 physical reports](https://github.com/hammadzaigham/PreySense/issues/94#issuecomment-7430247046)

## Group 3: Quanta Nitro `0xFE70856D` ACTP Family

- **Models (8):** `ANV15-41`, `ANV15-51`, `ANV15-52` (live-tested) and `ANV15-42`, `ANV15-A31`, `ANV16S-41`, `ANV16S-61`, `ANV16-72` (statically confirmed).
- **Evidence:** Shared Quanta Nitro `ACTP` MMIO address `0xFE70856D` (XDATA `0x056D`, `0x02` = 135 W, `0x07` = 180 W). Fan tables and Direct EC Boost remain unverified due to protected SFX wrappers (`ZYQ_ZYP_V1_53.exe`) or missing offline capsules.

## Group 4: Compal 8051 EC Family (`PHN16-72` ↔ `ANV16-41`)

- **Models:** `Predator PHN16-72` (`EQE_RTX` / `JH63T` / `JH83T`, EC `1.15`, `sha256=b2c8068152176da9a2947435802116debf03419749b31e6b2a35dca6bdf33c9d`) and `Nitro ANV16-41` (`JH6FH`, `sha256=717924ff9ef7998ad9a91ef2cca75657c5de73591a59109e42a14b4a14992958`).
- **Static + Live Evidence (#117):** Identical 163,840 B `$_IFLASH_EC_IMG_` layout, identical 32-byte 8051 reset/init stub (`020f2790102de04408f0e490102af0901029f012010f90ec03f090102be0645a`), `EnE-NMND----` / `FAN_HEAD<board>` tags, and matching Compal XRAM DPTRs (`0xF63C`: 178 vs 168 hits; `0x1028`: 45 vs 45; `0x102D`: 42 vs 42; `0x102B`: 36 vs 36). Live PHN16-72 BIOS V1.20 / EC 1.15 `DSDT`/`SSDT_16` confirms Super I/O `0x2E/0x2F` & `0x4E/0x4F` return `0x0000`, `PECM`/`ECMM`/`ECCD` (`0xFE0B0800`, len `0x1000`) maps linearly to EC XRAM `0xF400..0xFFFF`, `FTBL` (`0xF45C` / `0xFE0B085C`) has 0 DPTR references (`GetGamingFanTable(0x1)` returns `0x0`), CoolBoost (`0x7`/`0x207`) returns `0xE1` unsupported, and all fan curves live in immutable ROM (`MOVC A, @A+DPTR` at `0x5E94`, `0x5EF8`, `0x5F5C`, `0x5FC0`, `0x6024`, `0x603C`, `0x6054..0x606B`).
- **Qualification Impact:** Both are **incompatible** with Quanta `0xFE800500` / `0x0800` / `0x0549` fan handlers; `PHN16-72` stays gated to WMI `Auto`/`Max` (native EC Firmware/Software Custom RPM curves remain unsupported).

## Group 5: Compal ProjectHook `0xFC7E0804` (`ANV16-41` ↔ `ANV16-61` ↔ `ANV16-42`)

- **Models:** `Nitro ANV16-41` (live-verified), `Nitro ANV16-61` (statically confirmed), and `Nitro ANV16-42` (candidate; early read timeout reported).
- **Evidence:** Shared Compal ProjectHook EC offset `0x04` (`0xFC7E0804`, `0x06` = 135 W, `0x0A` = 230 W).

## Non-equivalent / Guarded Platform: Predator PHN16S-I51 (`FPACE_PTB` EC 1.02)

- **Model:** `Predator PHN16S-I51` (`FPACE_PTB`, Core Ultra 7 356H, `8086:B002 rev 0F`, BIOS `V1.04`, EC `1.02`, issue `#104`).
- **Shared Read-Only & RAPL Behavior:**
  - Shares Predator `ERM4` (`0xFE800400`, 5 factory CPU/GPU records: `Quiet 40/80 W`, `Balanced 50/80 W`, `Performance 60/80 W`, `Turbo 70/80 W`, `Eco 55/80 W`; GPU `70/70/85/100/115 W`), `ERAM` (`0xFE800500`) thermal/battery/VGAF/UMAS readback, and `EUBC` (`0xFE800B00`) power-inlet telemetry.
  - `PHN16S-I51-Quiet-vs-Turbo.zip` (`PreySense v3.3.7.0` + `Probe v1.3.3`) verifies `8086:B002` MCHBAR discovery and package RAPL `+0x59A0/+0x59A4` readback live: `40/80 W` (`0.03 s` Tau) in Quiet (`0x00`) and `70/80 W` (`0.03 s` Tau) in Turbo (`0x05`), matching `DSDT _Q30 -> CPWR` while `MSR 0x610` stays `70/80 W` (`28 s` Tau).
- **Intentionally Non-Equivalent / Gated Mechanisms:**
  - **EC & Native Fan Control:** Super I/O probes `0x2E/0x2F = 0x1367` and `0x4E/0x4F = 0xFFFF` (not an ITE IT5570/8987 chip; DSDT uses `ECIO` `0x60..0x6F` + `HID\1025174B`), `WMI GetGamingFanTable(0x1)` returns `status=1`, and no EC payload could be extracted from `BIOS_V1.04.fd`. Native EC fan tables and Direct EC Boost remain gated (`WMI Auto/Max/Custom` only).
  - **Uncalibrated ERAM Power Bytes & ACTP:** `ERAM +0x14..+0x17` (`PL1H/L`, `PL2H/L`) has `0` AML references in `DSDT`/`SSDT`s and stayed invariant (`30-02-80-02`) across Quiet, Balanced, and Turbo; `ERAM +0xA4` (`0x7807`) is undeclared in `DSDT`. Both remain guarded as `OutOfRange`, and `ACTP` (`0xFE80056D = 0x08`) remains read-only.

## Factory tuning calibration availability

The startup tuning editor uses complete mode and static CPU defaults, including schema-4 captures from v3.3.5.x. Those releases could leave the legacy `General.HardwareTuningEnabled` flag false while allowing tuning, so startup derives availability from calibration across all families. Per-mode apply settings and the existing write qualification still govern changes.

Stored factory records on a Predator-signature-qualified ERM4 path are read and verified without consulting live WMI mode support. This is the same path for compatible Quanta Predator records on ZBJ-KQ, Macan, ZPC and ZGRJ when the existing resolver and reads qualify the layout. Other boards, including Compal and ENE, keep the existing live capture fallback with AC, all supported modes, verified mode switching and restoration required. Neither path introduces new write eligibility. Fixture tests cover the legacy saved capture and stored ERM4 capture while WMI mode selection is unavailable. Live reproduction on the issue reporter's system remains pending.

## Issue #95 temperature-only GPU telemetry

- PHN16-73 Macan_ARX V1.28 / EC 1.08 uses direct GTMP at physical address `0xFE800559` for temperature-only samples when Predator ERAM resolves at `0xFE800500`. The [reporter-tested fork](https://github.com/kaiizu/PreySense/commit/1ae5f27f3475b033459d728a05b4740c255d65bb) isolated the recurring NVIDIA query; a second PHN16-73 owner confirmed tray recovery with that fork. The [NVML follow-up](https://github.com/kaiizu/PreySense/commit/99ed2487c3261c00ebdc790563e931d602e534e6) releases an existing session when the EC takes over. An absent GTMP uses the existing conservative CPU thermal fallback without inferring GPU sleep from VGAF. Native telemetry still serves usage, power and other explicitly requested NVIDIA metrics.
- PHN16S-71 ZBJ-KQ EC 1.08 retains its qualified VGAF/GTMP path and now skips the redundant power-state query by the fan consumer when that EC sample is available. PH16-73 ZPC and PHN16-71 ZGRJ retain the native GPU provider pending operation-specific GTMP evidence. The visible-dashboard WPF display-swap limitation and physical validation of this build remain separate.

## Legacy WMI lightbar state (PH315-55 and PHN16-72)

- The PH315-55 BIOS V1.12 / EC 1.08 ACPI capture (`SSDT_18`, SHA-256 `3ca3a6470836922d595a640bd1e57fefe06e2c21f082cb01027d48d30c2e9a60`) and PHN16-72 BIOS V1.20 / EC 1.15 capture (`SSDT_16`, SHA-256 `8df2aba29f4ca2a731977f329a0e63312b2ca2950d32a23c498559cc3bca6caa`) share the `WMBH` legacy lightbar state contract. WMI metadata maps `SetGamingLED` to method ID 2 and `GetGamingLED` to 4. [PH315-55 evidence](https://github.com/hammadzaigham/PreySense/issues/146) · [PHN16-72 captures](https://github.com/hammadzaigham/PreySense/issues/117) · [PHN16-72 rejection](https://github.com/hammadzaigham/PreySense/issues/147)
- Selector `0x10` writes `LBST` from input byte 6 when it equals `F0/F1/F4/F5`. PH315-55 requires the bytes at offsets 7–8 to be `FF`, and PHN16-72 requires offsets 7–13 to be `FF`. The read path returns `LBST | 0xF0` in the corresponding slot. The current per-side decoder can report apparent LED counts from this response, so those counts alone cannot establish physical sides or addressable LEDs. The existing per-side write sends a mask such as `0x05` or `0x55`, rejected by these handlers.
- Both models share one write qualification gate. A matching OEM trace or hardware validation must establish state-bit-to-LED mapping, mode and color selectors, applied readback, and restoration before exposing legacy lightbar controls. Independent keyboard and logo transports retain their existing qualification. The PHN16-72 fan analysis in Group 4 is unaffected by the lighting equivalence.
- PH315-55's supplied driver hash matches the known bundle. The follow-up log contains SCM event 7000 carrying Win32 error 31 and the app log repeats the same failure. Neither supplies a Code Integrity event or the underlying driver load status. Driver-backed tuning remains unavailable on the reported system until that failure is diagnosed.

## Global CPU thermal limit

- Read masks come from Intel's model-specific MSR layouts and Linux `intel_tcc`. Known six-bit and seven-bit families retain their distinct masks. An unlisted CPU that uses the default read mask remains read-only. Writes also require `MSR_PLATFORM_INFO[30]` and an unlocked target register. The same gating applies across Acer firmware families. [Linux offset implementation](https://github.com/torvalds/linux/blob/master/drivers/thermal/intel/intel_tcc.c) · [Linux programmability check](https://github.com/torvalds/linux/blob/master/drivers/thermal/intel/int340x_thermal/processor_thermal_device.c)
- On PHN16S-71 BIOS V1.28 / EC 1.08 with Core Ultra 9 275HX (Intel family 6, model `0xC6`), TjMax read 105 °C and the factory offset read 8 °C. A 75 °C target produced offset 30, confirmed internal thermal throttling under load, and exact restoration of `MSR 0x1A2` to `0x0000000008690000`. The live samples exercised the existing Software Custom immediate-demand algorithm. Physical fan readback confirmed Auto ownership and identical EC table bytes during the test. PH18-73 uses the same CPU in the reported configuration, and its own firmware programmability and lock state decide availability at runtime. [Issue #151](https://github.com/hammadzaigham/PreySense/issues/151)
- The TCC control owns only the package temperature target. It leaves EC fan-table contents and writes to the existing fan control path. Auto, Firmware Custom, and Software Custom retain their own temperature and RPM behavior.
- A live production-controller check on the PHN16S-71 read 105 °C Tj-Max and a 97 °C factory activation, saved and verified a 96 °C global target using an isolated configuration, and restored the full factory register. Verified readback immediately changed the Software Custom bypass threshold to 91 °C. A WPF test separately exercises the inline Save/Reset controls and staged slider edits.

## PH18-73 Vantage native fans, Direct EC Boost and adapter power

- The reported PH18-73 BIOS V1.54 and EC 1.09 identify as `Vantage_ARX / ZPD` with ITE `0x5570`. Acer’s V1.54 capsule contains the full 256 KiB EC at offset `0x1E7E30`, SHA-256 `05606e13e7da8f1b23ce3fedbc6c59910a962304cb4edb3338b67c54644e9bbc`. The diagnostic extract is a byte-identical prefix. The two variant groups each have five 121-byte ROM tables starting at EC offset `0x10148`. The live Turbo capture is exactly ROM slot 0 followed by 11 zero bytes. [Issue #152](https://github.com/hammadzaigham/PreySense/issues/152) · [Acer BIOS downloads](https://www.acer.com/us-en/support/product-support/PH18-73/downloads)
- The ZPD and Emira ZPC loader slice `0x10F4B–0x11057` is byte-identical. CPU and GPU stage handlers use `0x0555` and `0x054F`, with the same independent 11×11 record semantics and RPM fields. The Vantage DSDT maps Turbo through Eco to indices 0–4 in `_Q30` and `HIDA`. For each mode the controller verifies the expected `FANM` at `0x0554`, variant bit 0 at `0x054E`, OEM Auto ownership, and the complete live image. Both ZPD ceilings are 5000 RPM. Firmware and native-table Software Custom use OEM Auto on AC. The transaction protects the terminal record and tail bytes while applying ordered writes, applied readback and rollback. An exact factory reload can release ownership after a mode transition.
- Vantage V1.54 and Emira V1.53 have byte-identical ODM SMM firmware, SHA-256 `950c9b2c3ef4cbcde3977fbd891ab38792615869e7372abc1afaba169ac150d2`. The WMI speed (`0x2C78–0x2D38`), behavior (`0x3A40–0x3CEF`), and command-wait (`0x4A3C–0x4A73`) handlers also byte-match Macan V1.28. EC handlers for Custom entry `0x78/0xC8`, applied percentages `0x7D/0xCD`, Auto release `0x81`, and Max ownership establish parity with the physically verified cached EFN backend. Direct Boost verifies the Predator ERAM base, ITE identity, cached mirror and applied EFN readback at runtime. The 11×11 tables keep their own native Software path. Compass’s different EC handlers remain incompatible with this mechanism.
- ZPD defaults ACTP `0x056D` to `0x0B`. The change watcher at `0x202B8` shadows the code at `0x0361`, then updates charger and platform policy. On barrel (`0x0B4D=3`), the table at `0x10130` stages 4480, 5632, 8064, 8064 and 5760 for codes `0x07` through `0x0B`. The 400 W stock capture confirmed `0x0B/5760`. The platform barrel branch `0x25F31` independently selects the 470/470/400/400 values for the 400 W factory policy and the 335 W platform values for other codes. The boot label at `0x012E` belongs to mode-load policy and is separate from immediate charger readback. The firmware applies different arithmetic to nonbarrel sources, including USB-C, which are outside the qualified write path.
- The ZPD charger descriptor at `0x84D5` sends the staged word at `0x05DE/DF` to TI-compatible SMBus `InputCurrent()` register `0x3F`. Code `0x09` carries a 330 W nominal firmware label and sends a greater input-current request (`0x1F80`) than the factory 400 W code (`0x1680`). The board’s input-current sense calibration and actual draw are unverified. The qualified barrel presets are 180 W (`0x07`), 230 W (`0x08`), and the factory 400 W (`0x0B`). The write requires verified barrel source and a matching baseline tuple, confirms both the new code and staging through bounded readback, and attempts rollback while the source and request still match. The 330 W preset remains unavailable. PredatorSense does not expose ACTP controls. [TI charger datasheet](https://www.ti.com/lit/ds/symlink/bq24780s.pdf#page=34)
- The PH18-73 evidence includes physical factory-table, EC, inlet and adapter baseline reads. Fan writes, Direct Boost and adapter preset transitions on PH18-73 are firmware-qualified with runtime guards. The laptop is unavailable for local physical testing.

## Windows display, power and battery interfaces

- Internal-panel targeting, refresh-rate confirmation and Windows power-mode policy use Windows APIs and apply across compatible Quanta, Compal and ENE systems. External-only and ambiguous topologies are intentionally excluded from refresh-rate control.
- Battery Details uses the same Windows battery and demand-driven sampling across families. Pack temperature, current and cell voltages reuse the existing read-only ERAM battery block only where the Predator resolver qualifies it. Unsupported layouts continue to use the Windows battery data alone. No firmware tables or write permissions are extended.
- Live Metrics uses the existing CPU and GPU providers. GPU power and limiting reasons are obtained only on the active NVIDIA telemetry path, and idle GPU telemetry remains passive.

## Advanced Optimus during performance-mode changes

- The guard uses Windows internal-panel routing and NVIDIA DDS capability across firmware families. BIOS dGPU Only, a disabled NVIDIA adapter, and confirmed DDS-unsupported systems retain their own mode handling. PHN16S-I51 reported the failure with GPU tuning disabled, in both automatic Quiet restoration and manual Quiet selection. Its hardware report was generated after manual DDS recovery. [Issue #154](https://github.com/hammadzaigham/PreySense/issues/154)
- PHN16S-71 ZBJ-KQ and PHN16-73 Macan retain their qualified EC GPU temperature during display handoff. ZPC, ZPD, ZGRJ, FPACE_PTB and other systems without a qualified temperature sample use the existing Software Custom sensor-failure grace and firmware Auto recovery until telemetry returns. Firmware Custom and OEM Auto use their existing backends. The Windows guard adds no EC writer qualification.
- On PHN16S-71, an operation-scoped DDS status read took 2.59 seconds and moved the adapter from Windows D3 to D0. Dashboard activation therefore requires an already-awake adapter and a confirmed integrated-panel route. If a driver changes policy without a display event while the adapter sleeps, the Dashboard retains its last confirmed selection until an eligible refresh.

