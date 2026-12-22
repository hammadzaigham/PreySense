# Detected lighting devices

Keyboard layout source remains in `PreySense.Core/Resources/Rgb/OemUsbKeyboardLayouts.json`.
The app embeds its gzip-compressed companion to reduce download size. After editing
the JSON, run `./tools/Compress-LightingLayouts.ps1`; the resource integrity test
checks that the compressed copy decompresses to exactly the editable source.

The Lighting window discovers controllers automatically when opened and when Windows reports HID connection or removal. There is no Refresh or Apply button. Edits are coalesced for 80 ms, sent on a background worker, and saved only after the transport accepts them. Different devices retain separate pending updates. Loading an editor or discovering a device never applies default colors.

## Editing

Supported per-key keyboards show a keyboard diagram built from their recovered OEM key names and wire indices. Click selects one key, Ctrl-click toggles keys, Shift-click selects a range in displayed keyboard order, and dragging selects a rectangle. Shift-drag or Ctrl-drag adds to the existing selection. Shift-arrow keys extend a selection. The centered color wheel changes all selected keys. Selection is indicated by outlines, with no selected-key label.

The diagram is a readable PC keyboard arrangement, not a chassis photograph or an assertion of exact physical geometry. Vendor-specific keys stay visible separately. Only named keys whose slots are actually transmitted by the recovered protocol are editable; unknown or untransmitted slots are not invented.

Single-color, individual key/LED colors, brightness, hardware effects, speed, and random colors appear according to the transport's supported modes. Four-zone-only controls are hidden on detected per-key keyboards. Existing four-zone presets/software animations and cover synchronization remain available on their original transport. Independently editing a cover logo disables keyboard-to-cover synchronization so it cannot overwrite the new color.

## Transports

| Transport | Confirmed capability boundary |
| --- | --- |
| Acer KYD100 HID / ENEK | A1 advertises targets; descriptor-sized A2/A3 queries confirm count and effect mask. Only validated A4 layouts and targets are writable. Supports advertised keyboard, general/front/left/right/rear bars, cover/base/general logo, and mode/turbo-key targets. |
| Acer USB | Recovered product/layout `04F2:0117`, usage page FF02, validated report lengths; per-key colors and ordinary hardware effects. |
| Darfon USB | Recovered product/layout `0D62:BA51`, usage page FF01, validated report lengths; per-key colors and ordinary hardware effects. |
| Sunrex USB | Explicit product/layout tables embedded in `OemUsbKeyboardLayouts.json`; validated FF02 reports, named keys, per-key colors, and ordinary hardware effects. Slots outside the OEM transmitted region are excluded. |
| Acer EC / WMI | SMBIOS type 172 declares RGB keyboard and zone count. Optional bars require a compatible write protocol and successful `GetGamingLED` discovery. PH315-55 and PHN16-72 use the legacy lightbar state contract and their bar writes are gated. [Firmware evidence](equivalence-evidence.md#legacy-wmi-lightbar-state-ph315-55-and-phn16-72) |
| Acer Lighting Service | Uses `AcerLightingService_NamedPipe` only when the service is already running. Device information, modes and exact LED count are queried before writes. Unknown physical keys retain LED numbers. The app does not change service startup settings. |

Static EC bar colors are addressed per side. The OEM hardware-animation command affects the entire EC bar subsystem, so independent per-bar animations are not advertised. Native HID modes are limited by each target's effect mask. Native USB brightness percentages map to the OEM 0–50 range; speed bounds and packet checksums follow the recovered controller family. Per-key USB frame streaming across Acer, Darfon, and Sunrex uses synchronous HID writes at a 60 FPS target with zero artificial per-frame sleep delays (paced by transfer completion plus the engine's post-transfer recovery gap, while preserving the one-time 2 ms initialization pause and 15 ms firmware-mode command spacing).

ENEK and descriptor-driven HID transactions share one gate so capability target selection cannot interleave with existing lighting writes. No periodic hardware retries were added. A failed generic update reports an error and does not save a successful profile.

## Settings and startup

Explicit device edits are stored under `Lighting.Devices` in the existing `preysense.json`, keyed by detected stable device ID. Each entry stores its mode, brightness/speed, base color, and optional individual color map. Unused individual colors are omitted from the snapshot. Device discovery does not populate default profiles. Saved entries are restored only when their device is detected; failures are written to the existing `debug.log`.

## Evidence and limits

Static analysis covered the installed `AcerLightingService.exe`, `AcerECKeyboardController.dll`, `AcerECLightbarController.dll`, `AcerUSBController.dll`, `DarfonUSBController.dll`, and `SunrexUSBKeyboard.dll`. Ghidra decompilation, Capstone disassembly, extracted mappings, hashes, and reproducible scripts are retained locally under `outputs/acer-lighting/`. Decompiled text is not the original source, and unidentified code is not claimed recovered.

The PH16-73 physical follow-up reports no visible response to OFF, WAVE or NEON on `05AF:667B` with Windows Dynamic Lighting disabled. The archived Sunrex OEM effect caller at `0x18000AFC0` passes the selected mode and arguments to `0x1800018B0`. Its OFF path emits the same nine-byte FF02 feature report as PreySense. WAVE uses effect `0x03` and direction plus one; NEON uses `0x08`. Both use the same begin/reset/effect/color sequence. The OEM metadata defaults WAVE direction to 7, while PreySense resolves a direction through the editor's available choices. That difference does not explain OFF or NEON and was not verified as the WAVE failure. A paired OEM/PreySense capture of a working effect followed by the three failing selections can verify the selected collection, report bytes, sequence and arguments on this PID. Lid logo and side bars remain gated pending a separately identified target. [Issue #94 physical reports](https://github.com/hammadzaigham/PreySense/issues/94#issuecomment-7430247046)

Read-only live discovery on the PHN16S-71 confirmed a four-zone keyboard, a one-LED cover logo, and a one-LED mode key; no bar was advertised. These probes sent no lighting-color updates. Per-key USB behavior and other chassis surfaces are verified against recovered code and packet/layout tests, not physically bench-tested on every model. OEM operating-mode/MAG paths and older EC-only logo presence rules that were not fully verified are intentionally not exposed as direct controls. No OEM binaries are bundled with PreySense.


### PH16-73 lighting routes

Issue #94 physically confirmed keyboard RGB and clean HID initialization. ENEK5130 collection 04 (FF5A) advertises target `0x65`, the mode key. It advertises neither the lid-logo target nor a side-bar target. Collections 01–03 use FF59 with six-report groups `01–06`, `07–0C`, and `0D–12`. Sunrex `05AF:667B` collection 03 uses the standard HID Lighting and Illumination page 0059 with reports `81–86`. The fields match the LampArray attributes, per-lamp query, multi/range update and control report structure. FF59 mirrors that descriptor structure on a vendor page. These descriptors identify the transport and report families. Physical positions and the OEM mapping of the three vendor banks are still unknown, so PreySense does not send updates to those banks. The read-only descriptor tool now requests only the matching array attributes report to record lamp count, dimensions and array kind. Resolving the physical bank mapping requires an OEM per-zone capture or a device-provided layout that identifies the lid and sides. [Issue #94 capture](https://github.com/hammadzaigham/PreySense/issues/94#issuecomment-7397397464) · [USB-IF HID Lighting and Illumination Page](https://www.usb.org/sites/default/files/hutrr84_-_lighting_and_illumination_page.pdf)

### PH16-73 Sunrex PID 667B Transport Comparison

The physical descriptor identifies keyboard interface MI_03, vendor usage FF02:0001, report ID 00, eight feature payload bytes and 64 output payload bytes. The HIDAPI/Windows leading zero denotes an unnumbered report. The standard LampArray collection is separate from FF02. The ENEK5130 FF5A controller advertises only Mode Key 0x65 on this unit. Its separate FF59 LampArray-style banks still lack a verified physical mapping to the lid or sides.

The archived Sunrex OEM DLL selects 667B explicitly in its per-key layout logic. Its ordinary effect sender uses the common feature-report routine. The archive does not prove that the reporter's installed PredatorSense uses that same DLL revision or selects the same interface.

| Path | Archived OEM / PreySense comparison |
| --- | --- |
| Ordinary working controls, such as STATIC and BREATHING | IDs 01 and 02. Nine-byte host feature report with ID 00. Begin B1, reset 08 02, effect 08 02, then color 14. Payload includes inverted speed 10 minus raw speed, raw brightness 0–50, and effect-specific RGB/random-color parameters. The final color report follows the mode report. |
| WAVE | ID 03 in both implementations. The sender adds one to the direction. OEM metadata defaults to 7 (wire 8), whereas PreySense's UI exposes directions 0–5 and resolves an unavailable default to the first direction. The wire-value mismatch is a concrete lead, with no physical confirmation that wire 8 is required or that the other choices fail. |
| NEON | ID 08, direction zero, mode-defined colors and the same animated feature sequence. The archive does not explain the missing response. |
| OFF | ID 00 in the mode catalog, routed to a dedicated feature command rather than the animated sequence or brightness slider. OEM and PreySense encode the same host buffer: 00 08 01 00 00 00 00 00 F6. PreySense's shared transport may send the one-time 41 01 output initialization before this first effect command. |
| Direct / individual keys | Separate output-stream path. The feature begin command frames the 65-byte Windows output reports; a feature commit supplies brightness. This path cannot establish what the animated firmware effects accepted. |

### PredatorSense 5.2.109 PH16-73 Package

Acer's PH16-73 package contains SunrexUSBKeyboard.dll 1.0.4.9 (SHA-256 `dba799848e723546b5457697cfa6b231ba7f6e70c718d2905f315fe1cdccef80`), different from the archived DLL (`ec49dac7…`). Its RGBDevice.ini explicitly selects SunrexUSBKeyboard and FF02 for 05AF:667B. This matches the physical MI_03 descriptor. The OEM configuration identifies the usage page. [Acer PH16-73 downloads](https://www.acer.com/us-en/support/product-support/Predator_PH16-73/downloads)

- The packaged Electron UI names direction values 6 `ANTICLOCK`, 7 `RIGHTUP`, and 8 `LEFTUP`. The archived AcerLightingService converts positive USB direction arguments to a zero-based mode field. The Sunrex sender adds one for ordinary WAVE (0x03). Consequently the archived **mode field** 6 corresponds to wire 7 (right-up), and field 7 to wire 8 (left-up), under that sender mapping. The archived WAVE metadata default is field 7. The archived service's explicit direction-validation path rejects values above field 5 for a mode with all three direction capability bits, so the internal constructor default cannot be treated as proof that the UI normally sends wire 8. The reason Acer selected that constructor default and the visual behavior on PID 667B remain unverified.
- PredatorSense classifies PH16-73 as a 2025 per-key model. It hides the ordinary WAVE direction UI on this model, and its `ExceptionEffectCase` serializes keyboard WAVE as **ROWWAVE** before handing the script to the service. Both Sunrex catalogs assign ROWWAVE 0x31, with flags 0x11 and no direction capability. The sender passes 0x31 through with a zero direction byte. Ordinary WAVE 0x03 still defaults to field 7 in the new catalog and the newer service still range-checks explicit directional requests. Confirm the actual effect and direction bytes in a PID 667B capture before changing the PreySense route.
- Ghidra confirms the newer Sunrex sender at `0x1800017C0` still handles OFF with the dedicated 9-byte feature command and no animation preamble. The constructor sends the 65-byte output initialization and waits 2 ms. The ordinary effect path still sends begin/reset/effect/color with 15 ms waits, inverts speed, and passes brightness and color parameters through. The new caller at `0x18000C2D0` repeats the effect after 15 ms for 766A–766E only. The 667B branches in the layout code do not enter that repeat path. There is no evidence supporting an extra OFF write, a brightness-zero substitute, or a new NEON payload for 667B. A transport success alone does not prove that the keyboard accepted or displayed an effect.
- The packaged UI has separate named HID cover/base logo routes and a cover-direction translation. The newer service also has KYD100 HID enumeration with usage-page/usage filtering. The package's `EC\\ACPI2` entry loads AcerECLightbarController 1.0.3.14, whose decompiled requests use AcerGamingFunction WMI, including `GetGamingLED` and `SetGamingLED`. These application names and WMI routes do not associate any one of the three physical ENEK5130 FF59 banks with the lid or side bars. The FF5A mode-key advertisement is separate. FF59 targets remain gated pending an OEM per-zone operation tied to an interface/report bank or a device-provided physical lamp layout.

### WAVE Translation Design

Keep the persisted effect value and displayed name **WAVE**. Resolve that logical effect for the qualified Sunrex `05AF:667B` keyboard (PH16-73 / Emira_ARX FF02:0001, report ID 00, feature/output lengths 9/65), then use the same resolved mode for both the editor's capability metadata (`GetEditorModes`) and the transport serializer (`BuildModeTransfer` / `TryApplyMode`). Qualification reuses the existing USB identity and descriptor checks (`OemUsbLightingDevice.Discover`). For Sunrex `05AF:667B` only, discovery also requires vendor Usage `0x0001` (FF02:0001); Acer/Darfon and other Sunrex products keep Usage Page plus report-length checks until their Usage values are verified. A bare product ID, model name, or shared OEM UI predicate alone is insufficient for other devices.

Runtime translation for `05AF:667B` maps logical WAVE `0x03` to ROWWAVE `0x31` with flags `0x11`. Editor WAVE uses those flags so directions and color options stay hidden. Legacy saved ROWWAVE `0x31` selections normalize back to logical WAVE for restoration after the raw ROWWAVE editor entry is hidden. Saved WAVE direction preferences are retained for ordinary WAVE devices, but are omitted from the ROWWAVE wire request. The Sunrex feature sequence remains begin, reset, effect and color, with 15 ms spacing. ROWWAVE uses wire direction and color-control bytes of zero, an all-zero RGB payload, raw speed 1–9 encoded as 10 minus speed (default 5), and raw brightness 0–50 using the existing percentage conversion (OEM default 30). Unit tests cover the four-report bytes/checksums and preserve ordinary WAVE for other Sunrex PIDs. Physical ROWWAVE acceptance was confirmed by the reporter on v3.3.7.0, including visible WAVE, a PreySense capture and a paired OEM capture. See the dated follow-up below.

| Model group | OEM evidence | Qualification |
| --- | --- | --- |
| PH16-73 | 5.2.109 explicitly classifies it as 2025 per-key. Physical report identifies Sunrex `05AF:667B`; the descriptor identifies FF02. Sunrex 1.0.4.9 implements ROWWAVE. | Static end-to-end evidence and physical device identification. Physical ROWWAVE acceptance and behavior remain unverified. |
| PH18-73, PT14-52T | The same 5.2.109 `Is2025PrekeyDevice` predicate feeds `ExceptionEffectCase` for these two SMBIOS names. | OEM UI routing established. Matching physical keyboard transport and effect acceptance remain unverified. |
| PH18-I71, PH18-I72 | The predicate also includes these 2026 per-key models via `Is2026PrekeyDevice`. | OEM UI routing established. Matching physical keyboard transport and effect acceptance remain unverified. |
| Older and unrelated models | Outside the OEM predicate or outside the qualified keyboard identity. | Keep existing effect IDs and direction behavior. |

The minimum activation evidence is an official PredatorSense WAVE selection on PH16-73 that visibly works and a device-filtered capture confirming ROWWAVE `0x31` reaches the expected interface. A subsequent gated PreySense validation can confirm equivalent behavior and that the editor hides directions.

### Focused USBPcap Procedure if OEM Behavior Differs

1. Identify the USBPcap root hub containing internal USB device 05AF:667B. Keep Windows Dynamic Lighting disabled as in the original report. Use the device already installed in the laptop. There is no need to disconnect the built-in keyboard. Capture the device address and keep the existing descriptors alongside the trace. [Wireshark USB capture setup](https://wiki.wireshark.org/CaptureSetup/USB)
2. Close PreySense completely. In a short trace with only official PredatorSense controlling keyboard lighting, choose the same working effect before each failing effect: BREATHING → OFF, BREATHING → WAVE, BREATHING → NEON. Wait briefly between selections and record selection timestamps, visible outcomes, brightness, speed and WAVE direction. Record PredatorSense version.
3. Close PredatorSense's UI and stop its lighting control if it continues issuing writes. Repeat the same sequence in PreySense with comparable settings, in a separate capture. Include app startup only if needed to compare the first output initialization.
4. Filter Wireshark to the keyboard's USB device address on that bus. Retain its control SET_REPORT requests and completions, any output endpoint writes, and the applicable interface number. For control transfers retain setup wValue and wIndex, length, payload, order and completion status. Export only those device packets, review the result for unrelated input, and share the filtered capture and outcome notes. Do not type credentials during capture or share an unfiltered root-hub trace.

This procedure is prepared for follow-up. The first Issue #94 reply asks only whether official PredatorSense reproduces the three effects and whether the two candidate fixes work.

### PH16-73 OEM captures (2026-12-07 reporter local time)

[Issue #94 OEM capture summary](https://github.com/hammadzaigham/PreySense/issues/94#issuecomment-7469946489) confirms ROWWAVE 0x31 on both OEM and PreySense. The official UI has no native OFF or NEON selection. OFF uses a direct frame (0x12, eight output packets) committed with effect 0x33 at brightness zero; Activo uses effect 0x02 with wire speed 01 and random-color flag E0. The proposed 667B-only compatibility path uses the existing direct writer for OFF and replaces the logical NEON entry with Color Cycle while retaining its saved ID. Other devices are unchanged. The raw capture ZIP and the new behavior have not been independently validated on hardware. ENEK5130 is I2C-HID; collect targeted OEM API traces before mapping FF59 chassis banks. See [trace instructions](../../tools/LightingDiagnostics/PH16-73-Lighting-Trace.md).
