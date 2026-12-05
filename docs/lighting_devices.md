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
| Acer EC / WMI | SMBIOS type 172 declares RGB keyboard and zone count; method signatures must match. Optional bars require firmware declarations and successful `GetGamingLED` counts. There is no PHN16S-71/BIOS-1.28 restriction. |
| Acer Lighting Service | Uses `AcerLightingService_NamedPipe` only when the service is already running. Device information, modes and exact LED count are queried before writes. Unknown physical keys retain LED numbers. The app does not change service startup settings. |

Static EC bar colors are addressed per side. The OEM hardware-animation command affects the entire EC bar subsystem, so independent per-bar animations are not advertised. Native HID modes are limited by each target's effect mask. Native USB brightness percentages map to the OEM 0–50 range; speed bounds and packet checksums follow the recovered controller family.

ENEK and descriptor-driven HID transactions share one gate so capability target selection cannot interleave with existing lighting writes. No periodic hardware retries were added. A failed generic update reports an error and does not save a successful profile.

## Settings and startup

Explicit device edits are stored under `Lighting.Devices` in the existing `preysense.json`, keyed by detected stable device ID. Each entry stores its mode, brightness/speed, base color, and optional individual color map. Unused individual colors are omitted from the snapshot. Device discovery does not populate default profiles. Saved entries are restored only when their device is detected; failures are written to the existing `debug.log`.

## Evidence and limits

Static analysis covered the installed `AcerLightingService.exe`, `AcerECKeyboardController.dll`, `AcerECLightbarController.dll`, `AcerUSBController.dll`, `DarfonUSBController.dll`, and `SunrexUSBKeyboard.dll`. Ghidra decompilation, Capstone disassembly, extracted mappings, hashes, and reproducible scripts are retained locally under `outputs/acer-lighting/`. Decompiled text is not the original source, and unidentified code is not claimed recovered.

The PH16-73 physical follow-up reports no visible response to OFF, WAVE or NEON on `05AF:667B` with Windows Dynamic Lighting disabled. The archived Sunrex OEM effect caller at `0x18000AFC0` passes the selected mode and arguments to `0x1800018B0`. Its OFF path emits the same nine-byte FF02 feature report as PreySense. WAVE uses effect `0x03` and direction plus one; NEON uses `0x08`. Both use the same begin/reset/effect/color sequence. The OEM metadata defaults WAVE direction to 7, while PreySense resolves a direction through the editor's available choices. That difference does not explain OFF or NEON and was not verified as the WAVE failure. A paired OEM/PreySense capture of a working effect followed by the three failing selections can verify the selected collection, report bytes, sequence and arguments on this PID. Lid logo and side bars remain gated pending a separately identified target. [Issue #94 physical reports](https://github.com/hammadzaigham/PreySense/issues/94#issuecomment-7430247046)

Read-only live discovery on the PHN16S-71 confirmed a four-zone keyboard, a one-LED cover logo, and a one-LED mode key; no bar was advertised. These probes sent no lighting-color updates. Per-key USB behavior and other chassis surfaces are verified against recovered code and packet/layout tests, not physically bench-tested on every model. OEM operating-mode/MAG paths and older EC-only logo presence rules that were not fully verified are intentionally not exposed as direct controls. No OEM binaries are bundled with PreySense.


### PH16-73 lighting routes

Issue #94 physically confirmed keyboard RGB and clean HID initialization. ENEK5130 collection 04 (FF5A) advertises target `0x65`, the mode key. It advertises neither the lid-logo target nor a side-bar target. Collections 01–03 use FF59 with six-report groups `01–06`, `07–0C`, and `0D–12`. Sunrex `05AF:667B` collection 03 uses the standard HID Lighting and Illumination page 0059 with reports `81–86`. The fields match the LampArray attributes, per-lamp query, multi/range update and control report structure. FF59 mirrors that descriptor structure on a vendor page. These descriptors identify the transport and report families. Physical positions and the OEM mapping of the three vendor banks are still unknown, so PreySense does not send updates to those banks. The read-only descriptor tool now requests only the matching array attributes report to record lamp count, dimensions and array kind. Resolving the physical bank mapping requires an OEM per-zone capture or a device-provided layout that identifies the lid and sides. [Issue #94 capture](https://github.com/hammadzaigham/PreySense/issues/94#issuecomment-7397397464) · [USB-IF HID Lighting and Illumination Page](https://www.usb.org/sites/default/files/hutrr84_-_lighting_and_illumination_page.pdf)
