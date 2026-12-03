# Maximum fan behavior on PHN16S-71 and PHN16-71

The term “maximum” can describe a factory record, a software RPM request, the Acer Max mode, or measured fan speed. Each has a different source of evidence.

| Operation | PHN16S-71, ZBJ-KQ EC 1.08 | PHN16-71, ZGRJ EC 1.05 |
| --- | --- | --- |
| Terminal factory record | Index 11 of the 12-record, 11-byte layout. Protected in the native compiler and hybrid baseline. The RPM fields provide the Custom boost ceiling and vary with the verified cooling variant. | Index 10 of the 11-record, 10-byte layout. CPU and GPU stage indexes are independently capped at 10 in the normal temperature path. The terminal RPM fields vary with performance mode. Performance also has GPU falling threshold 77 °C in this record. Keep its bytes intact for any future writer. |
| Acer Max | PreySense restores an owned custom table before issuing the dedicated WMI Max behavior. An elevated Probe run observed peaks of 6,143 CPU / 6,360 GPU RPM and restored Auto and the original performance mode. The sample did not meet the stabilization criterion. | The same OEM Max behavior returned stabilized 6,417 CPU / 6,023 GPU RPM, peaks 6,436 / 6,039, and restored Auto and the original Performance mode. Performance's terminal fields are 4,450 CPU / 4,500 GPU RPM, so the measured Max run cannot be explained as selecting that terminal record's RPM targets alone. |
| Software 100% | Software Custom enters the WMI Custom behavior and uses the hybrid table and boost transport. The verified firmware arithmetic is `table_rpm + (ceiling_rpm - table_rpm) × percent / 100`. At 100% it requests the Stage 11 RPM for each fan. This establishes the request, with actual speed subject to fan feedback and operating conditions. | Software absolute RPM is unverified. WMI Custom sliders issue OEM boost percentages. The ZGRJ ceiling and 100% arithmetic remain unverified. |
| PWM and thermal safeguards | The Custom path compares target RPM to tachometer feedback. The physical output duty and the OEM Max PWM path were not captured in the Max run. Native table compilation retains Stage 11. | The normal table path compares target RPM to tachometer feedback. The Max selection, raw PWM output, and emergency override paths are unresolved. |

The application selects Max through `SetGamingFanBehavior` via its existing WMI wrapper. The Custom path uses the separate behavior and fan-speed requests. For experimental testing, log which path was selected, measured RPM, stable mode, and restoration status. Label raw PWM as unknown unless measured or tied to a validated firmware field. A snapshot of the factory table in Max can help distinguish an override from a table change while leaving native fan-table writes gated.

Evidence: [PHN16S-71 boost arithmetic and live checks](ec-native-igpu-and-power-research.md#4-direct-ec-boost-0x0549--0x054a--0x0564--hybrid-fan-control-architecture), [local and community hardware results](hardware_wmi_and_services.md), [PHN16-71 Mode and Max captures](https://github.com/hammadzaigham/PreySense/issues/91#issuecomment-7361234875).

## ZGRJ host and EC traces

- The PHN16-71 Acer gaming WMI GUID `7A4DDFE7-5B5D-40B4-8595-4408E0CC7F56` resolves to AML `WMBH`. Fan behavior set/get are method IDs `0x0E/0x0F`, and percentage set/get are `0x10/0x11`. `WSMI` stages the method and payload in MTID and WMIB with CTID `0x4842`, then issues software SMI `0xD0`. Tachometer queries take the separate GGSI path through CPUF/GPUF. The matching capsule contains `A01WMISmmCallback` (FFS GUID `FAD93433-76B9-4482-4567-3BEACEA9B35D`). The exact SMM-to-EC mapping for Max and Custom remains unresolved.
- The EC feedback paths at image offsets `0x10780` and `0x20CAB` compare the normal table target against the CPU/GPU tachometers. The output helpers at `0x1083B` and `0x20D66` store an eight-bit output at `0x1808` and `0x1807`, respectively. Both can force `0xFF` when bit 4 of XRAM `0x0563` is set. This establishes a full-output path. Its relationship to the Acer Max request still requires the SMM trace.
- The factory loader at `0x103B2` copies all 11 records, including stage 10. Its dispatch paths include host mailbox commands `0x83` and `0x98`. The latter invokes additional firmware routines. Neither command has been established as an isolated, host-safe restore transaction. Stage 10 can be reached in ordinary cooling. That finding alone leaves its editability and emergency interactions unresolved.
- The command handler at `0x1202C` forwards an eight-bit byte from XRAM `0x0A07` to the CPU output helper. No independently reversible host command for a 16-bit absolute RPM target has been established. In particular, the PHN16S-71 direct boost fields are unsuitable as a register map for this firmware.

The opt-in EC Probe test exercises the existing OEM percentage contract, with before/after fan-behavior readback, bounded sampling and verified return to Auto. Its result distinguishes WMI acceptance, request readback, measured RPM and recovery. The Linux driver's Acer WMI implementation independently documents the percentage payload and behavior readback masks. [Acer WMI reference](https://github.com/torvalds/linux/blob/master/drivers/platform/x86/acer-wmi.c)

## Stage fields and editor coverage

| Stage | Role and field permissions |
| --- | --- |
| PHN16S-71 stage 0 | Lead-in RPM applies before the first rise. The Advanced Stage Editor already exposes its RPM targets, thresholds and delay. A fall from stage 0 cannot select a lower stage. The graph starts with the first transition and draws the lead-in as its initial level. |
| PHN16S-71 stages 1–10 | Normal cooling stages. The writer includes their RPM targets, thresholds and transition counters. The editor derives the filter field from factory behavior. |
| PHN16S-71 stage 11 | Supplies the verified Software Custom boost ceiling. An outbound rise cannot select a higher stage. Independent safety of modifying the other fields remains unverified. The existing writer protects the full record. |
| PHN16-71 stage 0 | Initial normal cooling record. It carries outgoing rise and counter fields. The 10-byte format has no dedicated per-stage filter byte. |
| PHN16-71 stages 1–9 | Normal cooling with separate CPU and GPU stage indexes. The current record governs outgoing transitions. The 127 °C threshold is a literal comparison in the traced firmware and lies outside the graph temperature domain. |
| PHN16-71 stage 10 | Highest normal stage. Performance has a 77 °C GPU falling threshold, so editing this record can affect retreat. Whether any field can be written safely depends on ownership, exact reload and emergency behavior. |

A stage with no meaningful outgoing transition can still have fields worth exposing in the Advanced Stage Editor. Graph point counts alone cannot describe those permissions.

## Single-byte PHN16-71 validation candidate

The ZGRJ CPU feedback routine at image offset 0x10780 calls the stage lookup at 0x1087E. The lookup reads the CPU stage index at XRAM 0x0555 and multiplies by the 10-byte record size. The CPU target reader uses XRAM 0x0800 plus that record offset plus 6, and loads both target bytes.

For Performance mode on the matching PHN16-71 V1.20 / ZGRJ 1.05, a candidate is CPU stage 5's low byte at XRAM 0x0839. Its exact factory field is 09 92 (2,450 RPM). Replacing 92 with C4 requests 2,500 RPM while retaining the high byte, all thresholds, and every other record. The proposed target remains below the next CPU stage's 2,700 RPM. The offline fixture verifies the exact complete 132-byte baseline and rejects the wrong active stage or an already modified snapshot. Live consent, model/chip verification, serial access, thermal sampling, and recovery are separate requirements for the diagnostic executor.

Restoration must verify that the current mode and full table still match either the captured original or the exact single-byte mutation. A mode change can replace the table, so restoring a saved byte from the old mode into a new mode is unsafe. Confirm recovery against the complete fresh baseline when the starting mode still owns the table.

## PHN16-71 validation handoff

- The [issue #91 test package](https://github.com/hammadzaigham/PreySense/issues/91#issuecomment-7368682267) was built from source commit cd733acdd9a1f28475d1fbc038a2248ec1b64ebf. Physical results are pending. The probe distinguishes no attempt, ambiguous driver outcome, verified table readback, sampled persistence, RPM response and exact restoration. Tachometer variation can also produce a sampled rise.
- The diagnostic consumes the existing signature-checked EC temperature provider and valid Acer WMI readings. It takes the warmer reading when both are available. An absent valid reading for either component blocks the write. Live temperature freshness on the reporter's configuration remains to be established.
- The Performance fixture exercises stage 9 rising into stage 10 and stage 10 holding at 78 °C GPU or retreating at 77 °C when the CPU falling condition is satisfied. That constrains the normal transition model. It does not establish safe field writes.
- Absolute RPM remains blocked by the unresolved WMI SMM-to-EC command path and lack of an established ownership release operation. Full native tables remain blocked by unverified early-exit recovery across a mode-triggered reload and unverified terminal-field interactions with the Max/emergency paths. The diagnostic is deliberately limited to one known field in one exact live table.

The offline compiler reproduces the 110-byte factory records for all five captured modes. It validates record indices, 7-bit temperature fields, the counter byte and both big-endian 16-bit RPM fields. The probe baseline check also requires all 22 padding bytes to match. An encodable target, including a target above the factory curve ceiling, grants no hardware write permission.

The normal cooling simulator evaluates CPU and GPU against their separate current records with independent counter inputs and the same effective temperatures. The Performance fixture demonstrates CPU advancement while GPU retreats. The simulator takes counter snapshots as inputs because timer scheduling, counter updates outside this branch, override ownership and measured tachometer response are separate behaviors.

If the first report shows verified readback, sustained stage 5, and exact restoration, compare its baseline and modified RPM samples and sample timestamps before selecting a follow-up. Use matched baseline, mutation and restored sampling windows at the same mode and stage, comparing the change against baseline tachometer variation. Abort if stage, mode, Auto ownership, telemetry or exact table checks fail. Select any stronger stimulus only using the first report and a verified reversible write path. If the first report shows unresolved restoration, investigate the recovery evidence before attempting another mutation.

### Shared layout integration

Reviewed against Cursor's `experimental/hardware-validation` at `e45ee3e`. Apply these changes when the branch is ready for integration.

- Resolve `NativeFanTableLayout.Compass` using the existing PHN16-71 BIOS/EC identity predicate. Use the layout for metadata and dispatch to `CompassFanTableCompiler` and `CompassFanTransition` for model-specific encoding and simulation. The compiler takes 11 indexed records and returns exactly 110 bytes. Preserve the separate 132-byte diagnostic snapshot contract, including its 22 padding bytes, for mode-specific baseline and recovery checks.
- Advertise `OfflineCompilableOnly` and add `OfflineTableCompilation` alongside the existing WMI percentage method. Keep `WritableRecordCount = 0`, live field permissions protected, lead-in live editing disabled, and restoration `Unverified`. Leave direct boost and native table writes gated. The separate diagnostic retains its own consent, identity, mode, ownership, thermal, exact-readback and recovery checks.
- Preserve `IndependentCpuGpu`, with separate stage indices and counter inputs. Keep the filter field unavailable. Stage 0 remains the initial cooling record, and Stage 10 remains reachable in normal cooling. Keep `HasTerminalCustomCeiling = false` and preserve the terminal record in live workflows until its field-level write safety is established.
- Keep operational RPM bounds separate from the unsigned 16-bit encoding range. Neither 65,535 RPM nor the highest target in a factory mode establishes a usable limit for validation or the graph axis. An OEM Max tachometer sample establishes observed speed under those test conditions. Custom-target bounds and their mode or cooling-variant dependence remain unverified.
- At integration, retain the five byte-exact fixture round trips, the independent CPU/GPU transition case, and the rejection of stale mode or table data during recovery. Add a layout regression that verifies offline compilation is advertised while live writes, writable graph boundaries and production restoration remain disabled.
