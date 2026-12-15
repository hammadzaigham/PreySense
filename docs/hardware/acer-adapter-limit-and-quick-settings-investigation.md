# Acer adapter limits and Windows Quick Settings

Investigation date: November 30, 2026

## Findings

- The linked Nitro unlock targets an approximately 135 W firmware limit on certain Nitro models. The applicable method depends on the board and firmware.
- On the tested Predator Helios Neo 16S AI, PreySenseDriver.sys read, changed, and restored the adapter preset through memory-mapped I/O. A separate EC field changed and returned to baseline with it.
- The extracted Predator EC firmware maps `0x08` to a nominal 230 W preset and includes a nominal 330 W preset at `0x0A`. Acer's exact-SKU specifications list 230 W as the maximum power supply wattage. The 330 W setting was never applied, and sustained input power was never measured.
- PredatorSense's Windows 11 Quick Settings icon appears to use an undocumented launcher mechanism. PreySense already provides supported taskbar access through its notification-area icon.

## Nitro 135 W limit

The Nitro report describes battery discharge during sustained CPU and GPU load while plugged in. On the affected systems, the EC limits adapter input and the battery supplies some of the remaining demand. A higher-rated adapter alone does not necessarily change the firmware preset. The upstream tools apply a runtime EC change through PawnIO and provide a scheduled task to reapply it. [Reddit report](https://www.reddit.com/r/AcerNitro/s/f4tRZ2jP4U) · [Upstream firmware analysis and compatibility matrix](https://github.com/Faxcon/acer-nitro-power-limit-unlock)

| Model | Upstream evidence |
| --- | --- |
| `ANV16-41` | Author reports successful testing with the Compal ProjectHook method. |
| `ANV15-41`, `ANV15-51`, `ANV15-52` | Author reports successful testing with the Quanta ACTP method. |
| `ANV16-42`, `ANV16-61`, `ANV15-42`, `ANV15-A31`, `ANV16S-41`, `ANV16S-61`, `ANV16-72` | Candidate firmware matches in the upstream matrix. Hardware validation is pending. An `ANV16-42` commenter also reported inconclusive reads and a timeout during an early test. |
| `ANV16-A31` | Upstream reports a factory 180 W setting. |
| `ANV16S-71` | Upstream reports dynamic selection by adapter ID with a 135 W fallback. This is a Nitro model. |
| `ANV16-71` | Upstream describes a different fixed threshold. Neither linked script applies. |

The Compal method targets EC offset `0x04`. The Quanta method targets the `ACTP` field at EC offset `0x6D`. A PreySense feature would need a verified model and BIOS mapping. Existing CPU and GPU power limits control component demand, while an adapter preset changes the EC's input-power policy. PreySense tracks AC status and battery percentage, but its shared telemetry conversion currently fills battery discharge rate with zero. [PreySense telemetry mapping](../../PreySense.Core/Services/TelemetryCoordinator.cs)

## Tested Predator and Acer documentation

| Item | Observed value |
| --- | --- |
| Acer model reported by Windows | Predator `PHN16S-71` |
| Exact retail SKU | Predator Helios Neo 16S AI `PHN16S-71-98RF` |
| Acer part number | `NH.U0KAA.001` |
| Acer regulatory model family | `N25Q15` |
| Board | `FTYPE_ARX` |
| Installed BIOS | `V1.28` |
| Installed EC version | `1.8` |
| Connected adapter during tests | User-reported 330 W replacement |
| Acer maximum power supply wattage for this SKU | 230 W |

The full BIOS serial stayed local. Acer's serial lookup timed out. The product prefix derived from the serial matched the part number and SKU on Acer's public product page. The PHN16S-71 parts guide lists a 19.5 V, 11.8 A stock adapter, approximately 230 W. A 330 W draw at 19.5 V would be approximately 16.9 A, or 43% more current. The laptop's independent DC input rating was not verified from the underside label or a board specification. [Exact Acer SKU](https://www.acer.com/us-en/predator/laptops/helios/helios-neo-16s-ai/pdp/NH.U0KAA.001) · [Acer parts guide](https://global-download.acer.com/GDFiles/Document/Lifecycle%20Ext.%20Guide/Lifecycle%20Ext.%20Guide_Acer_1.0_A_A.pdf?BC=ACER&LC=en&OS=ALL&SC=AAP_6&Step3=PREDATOR+PHN16S-71&acerid=638822930509579347#page=75)

Acer's EU and UK conformity declarations identify the PHN16S-71 family as regulatory model `N25Q15`. They list the applicable electrical safety standards and give no notebook-side DC voltage or current rating. The notebook's input label remains the next source for that rating. [Acer EU and UK declaration](https://global-download.acer.com/GDFiles/Document/CE%20DoC/CE%20DoC_Acer_1.0_A_A.pdf?BC=ACER&LC=en&OS=ALL&SC=PA_6&Step1=&Step2=&Step3=PREDATOR+PHN16S-71&acerid=638822930882352726)

The user reports battery drain with the CPU around 80 W and the GPU around 100–140 W. That is 180–220 W for those two components before other laptop loads and conversion losses. The report is consistent with the battery supplementing adapter power. No wall meter or calibrated DC input measurement was used. [Acer explanation of battery supplementation on other Predator models](https://community.acer.com/en/kb/articles/9601-predator-gx-791-and-gx-792-battery-may-drain-when-connected-to-ac-adapter-during-heavy-use)

## Firmware and driver evidence

The live ACPI DSDT exposed an 8-bit `ACTP` field in the EC's `ERAM` SystemMemory region at base `0xFE800500`, offset `0x6D`, giving address `0xFE80056D`. The Nitro Quanta example documents `0xFE70856D`. A scan of 32 DSDT and SSDT registry blobs found the `ACTP` name in the DSDT.

Acer's signed BIOS 1.28 package was unpacked offline. No updater was executed. Its `ZBJK.fd` payload contains a 256 KiB EC image whose SHA-256 matched the embedded firmware map. Both the `A01ODMDxeDriver` and `A01ODMSmmServiceDriver` modules reference the live ACPI address. The EC image initializes its internal `ACTP` byte to `0x08`, checks for runtime changes, and contains the following relevant nominal presets. [Acer BIOS 1.28 download page](https://www.acer.com/us-en/support/product-support/Predator_PHN16S-71/downloads)

| ACTP | Nominal firmware preset | Live evidence |
| --- | --- | --- |
| `0x07` | 180 W | Temporarily written and read back at idle. |
| `0x08` | 230 W | Read three times in the initial elevated probe and verified after both rollback tests. |
| `0x0A` | 330 W | Found in the firmware table. Never written to the live controller. |

The installed running driver and the bundled driver matched by SHA-256. Static inspection found an `MmMapIoSpace` import and the repository already exposes physical byte access. The unelevated probe failed at device open with Win32 error 5. The elevated read and write probes then succeeded using the existing driver. PawnIO was unnecessary for the tested MMIO route. [Bundled driver](../../PreySense.Core/Resources/PreySenseDriver.sys) · [Driver backend](../../PreySense.Core/Hardware/PreySenseDriverBackend.cs)

| Artifact | SHA-256 |
| --- | --- |
| Acer BIOS 1.28 ZIP | `2279aa4b5f1741ff057401a8c922505bb53d6a28024cc492d1fa18cf25c1976c` |
| EC image from the BIOS payload | `cdad2bd463aaacc7f5e4672117d9f3386aca96c6c034894d826566557c88e6be` |
| Installed and bundled PreySenseDriver.sys | `16f83f056177c4ec24c7e99d01ca9d9d6713bd0497eeedb777a3ffefa99c97f0` |

## Live verification and rollback

1. An elevated read returned `0x08` on all three samples with the 330 W adapter connected.
2. At idle, the driver changed `0x08` to `0x07`. Immediate and delayed reads both returned `0x07`. The probe restored `0x08` in its cleanup path and verified it twice.
3. A follow-up sampled EC-derived fields during the same temporary lower-preset test. Some candidate addresses returned constant values. The 16-bit field at `0xFE8005A4` changed from `0x0918` to `0x0A78` and returned to `0x0918` when `ACTP` was restored. That field is referenced by adapter-power code. Its units and relationship to actual charger current remain unknown.

These tests establish a working write and rollback path and a downstream firmware response. They leave the actual 180 W input ceiling, 330 W operation, battery-drain improvement under load, and reset behavior across sleep or reboot unverified. The last tested state was the original `0x08` preset. No BIOS was flashed, no scheduled task was installed, and no Tuning value box was implemented. Enabling a higher preset would require evidence for the board's input rating and a controlled test that measures input power and battery discharge.

## Windows 11 Quick Settings

The linked PredatorSense post shows a launcher icon in the Win+A panel and reports that renaming `%LOCALAPPDATA%\Microsoft\Windows\Shell\QuickSettingsEntrypointConfiguration.json` removed it. Microsoft's public guidance provides no third-party Quick Settings extension API. The inspected Windows 11 26H2 profile, build `26300.10075`, contained neither the configuration nor a backup copy. [PredatorSense launcher report](https://www.reddit.com/r/AcerPredatorHelios/s/sEpRw4ciqq) · [Microsoft Quick Settings API answer](https://learn.microsoft.com/en-gb/answers/questions/1124942/api-for-adding-an-item-in-the-windows-11-taskbar-p)

An OEM launcher configuration from a matching Windows build would help establish the format and whether the shell accepts a normal desktop app, requires a packaged app identity, or enforces an OEM restriction. PreySense already has an **Open PreySense** tray action. The tray is a supported entry point for direct profile controls if those are added later. No Win+A configuration was written or tested. [PreySense tray implementation](../../PreySense.Frontend/Services/TrayIconManager.cs) · [Microsoft taskbar customization guidance](https://support.microsoft.com/en-us/windows/experience/personalization/customize-the-taskbar-in-windows)
