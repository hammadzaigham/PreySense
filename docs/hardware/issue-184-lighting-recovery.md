# PT314-51s typing recovery after wake (#184)

The reported wake log shows successful PSEE reads. Those reads cannot establish
that a later keypress produced visible colors. Two mock transactions reproduced
gaps in the Rust keyboard path.

- After a typing effect faded to black at nonzero brightness, a PSEE drop during
  the next keypress went unnoticed inside the two-second interval. A dark frame
  now arms the next visible write for verification and the existing single replay.
- After a periodic read failed, an immediate retry could return success while
  reads still failed. The check now remains due until verification succeeds
  when the memory adapter is present.

The regression runs in
`acer_ec_sink_reverifies_psee_after_post_wake_drop_and_power_toggle`.
It exercises a three-zone mock and simulated time. Physical wake behavior and
key delivery on the affected laptop remain unverified.

## Cross-model qualification

Checked all 25 entries in [the inventory](compatibility-inventory.json) against
the [matrix](compatibility-matrix.md), [firmware evidence](equivalence-evidence.md)
and the existing keyboard PSEE gate. Only PT314-51s / Clubman_TLM (GH47H EC
1.08) matches. PHN16-72 / EQE_RTX uses the separate logo gate. All other
families retain their existing paths. Register access, ownership, rollback,
device discovery and missing-adapter behavior are unchanged.
