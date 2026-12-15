## Summary
<!-- Briefly describe what this PR changes and why. -->

## Testing Checklist
- [ ] `dotnet test PreySense.Tests/PreySense.Tests.csproj -c Release --filter "TestCategory!=Hardware" --blame-hang-timeout 15s`
- [ ] `python -m unittest discover -s tools/hardware-research -p "test_*.py"`
- [ ] `.\test_tools\Run.ps1 -SmokeTest` (when UI/hardware behavior changed)

## Notes
<!-- Any hardware caveats, safety gates, or follow-up items. -->
