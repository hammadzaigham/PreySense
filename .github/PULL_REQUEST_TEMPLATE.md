## Summary
<!-- Briefly describe what this PR changes and why. -->

## Testing Checklist
- [ ] `cargo clippy --workspace --locked --all-targets -- -D warnings`
- [ ] `cargo test --workspace --locked`
- [ ] `python -m unittest discover -s tools/hardware-research -p "test_*.py"`
- [ ] `.\target\release\PreySense.exe --selftest --simulate=phn16s-71` (when UI/hardware behavior changed)

## Notes
<!-- Any hardware caveats, safety gates, or follow-up items. -->
