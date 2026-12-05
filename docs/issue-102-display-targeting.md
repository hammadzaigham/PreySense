# Issue #102 Display Targeting

[Issue #102](https://github.com/hammadzaigham/PreySense/issues/102) tracks external display support. Start production integration after Cursor commits the Advanced Optimus fix. Build on its authoritative display state and visibility-aware ComboBox publication. The existing diagnostics panel can continue to report built-in panel details independently of Dashboard selection.

## Display Snapshot

Extend the existing CCD reader to produce an immutable active topology snapshot. For each monitor keep the CCD target device interface path, friendly name, internal/external/unknown classification, source and target adapter LUIDs and IDs, live GDI source name, GPU name, current and compatible refresh rates, primary status, clone membership and a read/write eligibility reason. Active paths come from `QDC_ONLY_ACTIVE_PATHS`. Use all-path EDID association only for the existing ambiguous internal DisplayPort alias case. Do not use an EDID model code, friendly name, Windows primary status, or a GDI source name as a monitor identity. Unknown identity rows can be shown read-only. Build clone membership from active source adapter/ID pairs before resolving names or filtering out incomplete targets. Any unsupported or unresolved grouping that could conceal a clone blocks the affected write.

Use the existing GDI mode enumeration and current-format compatibility filter on the validated source. Enumerate once per distinct source per snapshot. Rates on cloned sources are source-level information and cannot be offered as writable per-monitor rates. Keep topology identity and mode values from the same observation where possible. Discard stale asynchronous results using the existing display revision pattern. [Windows CCD topology](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-querydisplayconfig) · [CCD source identity](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_path_source_info) · [GDI mode changes](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-changedisplaysettingsexw)

## Dashboard and Operation Ownership

- Reuse the Display card and shared compact ComboBox style. Auto-select a sole active monitor and hide the selector. For multiple monitors, default to the verified internal panel. If absent, prefer the active primary, then a deterministic active row. This fallback selects a visible UI row only. Retain a user's selection by monitor identity while that monitor remains active. Show the target name and GPU for the selected monitor. Hide Auto for external or unknown selection. Show the write eligibility reason when refresh changes are disabled.
- Keep authoritative topology and rate data current while hidden. Defer monitor and refresh ComboBox collection and selection notifications through the same visibility boundary as Cursor's DDS fix. Flush the latest complete snapshot once when shown. A flush, topology change, or keyboard navigation through a closed dropdown must never invoke a hardware write. Use deliberate user selection and existing preview confirmation.
- A user refresh request captures the selected monitor identity and source/target binding. Under the existing hardware-operation gate, resolve that same target from fresh active CCD paths and verify the same exclusive route, source format and requested rate immediately before invoking GDI. Never substitute the current primary, a replacement monitor, or a newly selected row. If the snapshot is stale, refresh it and require a new explicit action.
- A preview stores its immutable monitor and route binding together with original and applied rates. Keep or revert applies only to that preview; verify the route and current applied rate before reverting. If the original monitor is gone or the route no longer matches, cancel the preview and report why restoration was skipped. If the user selects another display while a preview is pending, the preview remains owned by its original monitor; finish it before allowing another rate preview. Verify successful writes through readback.
- Automatic AC/battery refresh and DDS restoration use the existing internal-only resolver independently of the Dashboard selection. Retain the existing device-aware DDS serialization. An unavailable, ambiguous or cloned internal source means skip. No external action can create an automatic policy.

## Verification

The first focused tests exercise existing resolver behavior without depending on Cursor's pending API. After integration, add fixture tests against the target resolver, a fake display writer and the real presentation entry points. Record target identity and actual attempted writes in assertions.

| Scenario | Required result |
| --- | --- |
| Internal only / external only | Sole selected monitor, no selector. Correct name, GPU and rates. Auto visible only for the internal panel. |
| Extend with either source primary | Internal panel selected by default. Explicit external selection updates its displayed rates. Only that selected monitor is written on a manual action. |
| Multiple external monitors, including identical models | Distinct identities and rates. Default selection is deterministic. Explicit selection remains stable across source enumeration reorder. |
| Duplicate or unresolved shared source | Rates may display with an explanation; manual, Auto and DDS writes are blocked on that source. |
| Disconnect or source reassignment during preview | Apply/revert refuses stale binding. A different monitor reusing the same GDI name receives zero writes. |
| Same monitor, valid route, timeout / Keep / manual Revert | Preserve original rate, verify round-trip readback, and leave externally changed rates alone. |
| GPU/MUX/DDS transition with external selected | Re-identify the internal panel across its qualified alias transition. DDS restore acts only on that panel. An in-flight manual preview never jumps routes. |
| AC/battery changes with external selected | Auto still acts only on the verified internal panel, and skips external-only and clone topologies. |
| Dashboard hidden across hotplug or DDS | Authoritative topology/rates advance; selector and rate ComboBox collection/selection notifications stay silent. One latest-state flush on show, zero writes. |
| Old read completes after newer hotplug snapshot | Discard old snapshot; refuse queued attempts using stale identity or format. |

After Cursor's physical testing concludes, exercise internal-only, external-only, both primary assignments in Extend, and Duplicate on real hardware. Verify one explicit external refresh preview/revert, disconnection or source reassignment, and the existing Automatic Optimus switch-and-return with the Dashboard hidden.
