# Battery startup recovery for [#204](https://github.com/hammadzaigham/PreySense/issues/204)

The PHN16S-71 report shows an early 60 Hz failure and describes Balanced after a battery restart. The v4.0.3.4 change already retries a failed startup display write. The following additional cases were reproduced with simulated providers. The report does not establish which occurred on the laptop.

- A failed initial WMI mode read skipped saved mode selection. A failed settled read after an acknowledged switch also left no mode for Windows policy selection. The hardware owner now retries incomplete discovery and unsettled readback once each after 250 ms. It checks the source again before a mode change and never retries a mode write. Only the confirmed mode selects tuning. Eco defaults to Windows power efficiency unless overridden or disabled.
- A panel initially advertising only its current 240 Hz rate returned a successful no-op. A battery startup no-op above 60 Hz now uses the existing single five-second retry. The display worker enumerates modes and verifies the built-in route again. A manual built-in panel selection cancels the retry.

## Qualification

Reviewed the [inventory](compatibility-inventory.json), [matrix](compatibility-matrix.md) and [equivalence evidence](equivalence-evidence.md) across Predator and Nitro models. Quanta ITE, Compal, ENE Haru and systems with unverified or protected firmware share these host checks. Each keeps its own supported modes, power-source restrictions and firmware capabilities. External and shared-source displays remain excluded from automatic writes. No EC protocol, factory CPU limit, boost policy or hardware eligibility changed.

The `battery_boot` tests run a PHN16S-71 mock WMI session on the hardware owner, exercise the startup timer in a simulated host and replay delayed display enumeration with a second, external display. A physical battery restart is still needed to confirm panel timing, the mode LED, Windows policy and OEM MSR/MMIO behavior. The reported diagnostic values alone do not authorize writing CPU limits or boost settings that the user left unset.
