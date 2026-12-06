# Publishing PreySense

Prefer local publication of the verified production `PreySense.exe`. It is the sole application release asset and the updater's only download. PreySense Probe is distributed separately through PreySense-Diagnostics.

Regular release tags use three components (e.g. `v3.3.4`). Maintenance hotfixes use a nonzero fourth component (e.g. `v3.3.4.1`). Assembly and file versions always have four components. The updater treats omitted and explicit zero revisions equally.

## Choose validation for the change

| Change | Validation |
| --- | --- |
| Cosmetic | Successful production build |
| Functional | Targeted tests covering the affected behavior |
| Hardware | Relevant hardware validation |
| Major | Full regression testing and appropriate smoke testing |
| Documentation only | Review the documentation without rebuilding the application |

Reuse evidence for unchanged functionality. Cosmetic releases require no elevation, application shutdown, UAC approval or screenshots. Refresh screenshots when they help explain a change.

## Local publication

1. Push the reviewed source and release notes. Begin the notes at `docs/releases/vX.Y.Z.md` with `# PreySense vX.Y.Z - Key Improvements`. The publisher uses this heading as the GitHub title, omits it from the body, and pins relative screenshot URLs to the source commit.
2. Build from a clean checkout using `tools/Prepare-ReleaseAssets.ps1` with a dedicated output directory. Apply the validation above. When smoke testing is warranted, run the exact packaged executable and preserve the system's existing configuration and hardware state.
3. Run the publisher without a publication switch for a preflight without remote changes. Add `-Publish` only when explicitly authorized.

```powershell
./tools/Publish-Release.ps1 -Version X.Y.Z -SourceCommit <full-sha> -ArtifactDirectory dist/production
```

The publisher calculates the SHA-256 checksum and generates `release-evidence.json` with the version and source commit. Supply optional evidence with `-TestResults` and/or `-SmokeTestReport`, using filenames in the artifact directory. `-TestResults` accepts one or more TRX files. `-SmokeTestReport` accepts a JSON report with an explicit boolean `passed` result. Failed or invalid evidence blocks publication. Omitted checks are left out of the evidence.

The publisher checks the executable's production identity, version and embedded commit against the requested source. It checks the source and any existing tag on GitHub, stages the executable in a draft, and verifies the uploaded size and SHA-256 before making it public. Only `PreySense.exe` is uploaded. The publisher refuses an existing public release or mismatched draft. If staging stops partway, rerun with the same verified executable to resume a matching draft. Do not run competing publication jobs for the same version.

## Manual GitHub build

Use **Actions → Release → Run workflow** on `main` and type `stage vX.Y.Z`. The workflow builds the selected commit and stages a verified draft. Enable **full_validation** when a full automated Release and collector test run is warranted. The default run builds and verifies the asset without repeating the full CI suites.

Download the `production-candidate` workflow artifact and complete any remaining validation warranted by the change. Pass any supplied TRX files with `-TestResults` and any packaged smoke report with `-SmokeTestReport` when running the local publisher with `-Publish`. GitHub-hosted validation is independent from any physical hardware testing.

CI runs separately on branch changes and pull requests with read-only repository access. It caches the NuGet package store using project and dependency metadata and runs collector tests in parallel with the .NET tests. The manual workflow keeps RID-specific WPF publishing intermediates separate from any optional test build.

## Observed release timing

| Step | Successful v3.3.3 run | Cancelled v3.3.4 run |
| --- | ---: | ---: |
| Checkout | 7 s | 8 s |
| .NET setup | 3 s | 6 s |
| Restore, build and Release tests | 161 s | 91 s before cancellation |
| Publish build and packaging | 27 s | Skipped |
| Notes and GitHub release upload | 6 s | Skipped |

The local route removes runner setup, testing and packaging from the publication critical path. The completed legacy run spent 188 seconds in the test/build and packaging steps. The new upload path has not been timed against a real publication, so these are avoided legacy step durations rather than an end-to-end speedup measurement. [v3.3.3 run](https://github.com/hammadzaigham/PreySense/actions/runs/46984241481) · [Cancelled v3.3.4 run](https://github.com/hammadzaigham/PreySense/actions/runs/47063074393)

References: [GitHub CLI release creation](https://cli.github.com/manual/gh_release_create), [release asset metadata](https://docs.github.com/en/rest/releases/assets), [Actions cache](https://github.com/actions/cache), and [manual workflow dispatch](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow).

## Known CI baseline failures (ACL descriptors on v3.3.6.5 / v3.3.6.6)

GitHub-hosted CI is independent from the verified local publication path. Through **v3.3.6.6**, two ACL descriptor tests failed on hosted runners because exact SDDL string comparisons diverged when Windows re-serialized the same DACL with an auto-inherited (`AI`) control flag. **v3.3.6.7** compares protection, principals, access masks and inheritance semantically in those tests; treat that baseline note as historical for builds at or after v3.3.6.7.

## Known CI baseline failures (v3.3.6.2 / v3.3.6.3)

The full Release CI run ([run 47455183191](https://github.com/hammadzaigham/PreySense/actions/runs/47455183191): 1,341 passed, 12 failed, 12 skipped, plus a test-host hang) reflects pre-existing test-fixture/environment failures that reproduce identically on both the `v3.3.6.2` baseline (`3c8786f`) and `v3.3.6.3`:

- `AdapterPowerLimitTests` (6 failures): `HardwareCapabilityCheck_RejectsUnsupportedOrExcludedModelsAndMissingDriver` fails because `FakePhysicalMemory` does not populate the Quanta ERAM ACTP byte/semantics required by `CheckCapability`.
- `PreySenseDriverBackendTests` (2 failures): `Initialize_ServiceNotRunning_AttemptStartEnabled_StartsServiceAndOpens` and `ServiceOwnership_PreySenseOwnedService_IsStoppedOnDispose` fail because `MockDriverDeviceOps` does not implement in-place service registration repair.
- `GameFanInheritanceTests` (4 failures): `WmiGameCustomUsesSavedSlidersForSelectedMode`, `BalancedToTurboGame_InheritFalse_FollowsTurboCustomCurve_AndRestoresOnExit`, and `ExplicitFanOverrides_ApplyAutoMaxCustom_AndDisableRestoresInherited` (`Software` / `NativeEc`) fail in `EndExclusiveGameSessionAsync` with `ArgumentNullException` (`Parameter 'source'`) identically on `3c8786f` and `HEAD` (`MainViewModel.Games.cs` and `MainViewModel.GameSessionHelpers.cs` are unchanged since `3c8786f`).
- `GpuProcessWarningTests` (test-host timeout): `ApplyIgpuOnlyAsync_FormatsConfirmationForDetectedEmptyAndUnavailableStates` hits the 30s hang timeout identically on `3c8786f` and `HEAD`.

These tests remain enabled so they can be investigated and fixed separately without masking failures.
