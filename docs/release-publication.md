# Publishing PreySense

Use the exact production `PreySense.exe` from the packaged smoke test. It is the sole application release asset and the updater's only download. PreySense Probe is distributed separately through PreySense-Diagnostics.

Regular release tags use three components (e.g. `v3.3.4`). Maintenance hotfixes use a nonzero fourth component (e.g. `v3.3.4.1`). Assembly and file versions always have four components. The updater treats omitted and explicit zero revisions equally.

## Local publication

1. Integrate the dispatch-only release workflow before tagging. Push the reviewed source and notes to GitHub. The first line of `docs/releases/vX.Y.Z.md` must be a heading of the form `# PreySense vX.Y.Z - Key Improvements`. Both publication paths use that heading as the GitHub title and omit it from the body. Relative image sources under `pics/` become raw URLs pinned to the source commit.
2. From a clean checkout, run the Release tests with TRX output and use `tools/Prepare-ReleaseAssets.ps1` to build the production package. Smoke-test the **packaged** executable without rebuilding it. Save the smoke report and successful TRX files beside the executable.
3. Add `release-evidence.json` to that directory. An example follows. Fill in real values after verification. The manifest is the maintainer's attestation that the listed test and smoke evidence applies to this source and these exact asset hashes. Only the production assets are uploaded to the release.

```json
{
  "version": "X.Y.Z",
  "sourceCommit": "<full source SHA>",
  "sha256": {
    "PreySense.exe": "<SHA-256>"
  },
  "testResults": ["release-tests.trx"],
  "smokeTest": {
    "passed": true,
    "report": "packaged-smoke.md"
  }
}
```

Run the publisher without a switch for a read-only preflight. Add `-Publish` only when authorized to make the release public.

```powershell
./tools/Publish-Release.ps1 -Version X.Y.Z -SourceCommit <full-sha> -ArtifactDirectory dist
```

The publisher checks the production executable's version and embedded commit, validates evidence and hashes, and checks the source and any existing tag on GitHub. It stages the executable in a draft and verifies GitHub's uploaded size and SHA-256 before making it public. It refuses an existing public release or mismatched draft and does not clobber assets. If staging stops partway, rerun with the same verified executable to resume a matching draft. Do not run competing publication jobs for the same version.

## Manual GitHub build

Use **Actions → Release → Run workflow** on `main` and type `stage vX.Y.Z`. This builds and tests the selected commit and stages a verified draft. Download the `production-candidate` workflow artifact. Smoke-test that executable, add the report and `smokeTest` fields to the evidence, then run the same local publisher with `-Publish`. A GitHub-hosted build does not stand in for hardware smoke testing.

CI runs separately on branch changes and pull requests with read-only repository access. It caches the NuGet package store using project and dependency metadata and runs collector tests in parallel with the .NET tests. The manual workflow still isolates RID-specific WPF publishing intermediates from the test build.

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
