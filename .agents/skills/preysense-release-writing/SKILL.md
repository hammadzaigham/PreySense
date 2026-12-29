---
name: preysense-release-writing
description: Draft or review PreySense release notes against a release tag, the current source, and the portable executable.
---

## Establish the release range

Read `AGENTS.md`, `crates/preysense-defs/src/lib.rs`, and `.github/workflows/release.yml`. Verify the latest published stable release in the project's GitHub Releases metadata. A local tag can exist without a published release. Resolve the published tag and candidate to commits and record whether the candidate includes uncommitted files. Compare those exact revisions. For a working-tree draft, inspect the diff against the published tag and include relevant untracked files after inspecting them.

Use `tools/Get-ReleaseChanges.ps1` to group paths, then inspect the net changes and compare key behavior with the published source and release notes. A commit subject or recently edited file is a starting point for investigation. The shipped baseline and candidate determine whether an item belongs in the notes.

## Review coverage and write the notes

Check interface and themes, hardware tuning, fans, lighting, game management, the overlay, localization, configuration reliability, installation and updates, removed functionality, and hardware compatibility. Include only areas with meaningful changes from the stable release. Check whether a removed feature was present in a published build. Omit experiments that were introduced and removed within the same development cycle.

Write for someone who uses the laptop and has never read the code. Lead with the changes they will notice most. Use short sentences and familiar words. Describe what people can do, what went wrong, and what now works. Use the same names people see in the app. Avoid technical jargon, internal identifiers, unexplained abbreviations, and implementation details. Keep a model name, setting, or number when it helps someone recognize whether the change affects them.

Omit minor changes that do not meaningfully affect how people use PreySense. Skip routine cleanup, tiny visual adjustments, internal optimizations, build changes, and test counts. Group related fixes under one practical outcome. Keep important safety, compatibility, data loss, and required action details even if the code change was small.

Never add a routine Upgrading section. Include essential migration instructions only when the release requires user action. Never include a Full Changelog section or a comparison link in published release notes. Keep the notes proportional to the release. Check each item against the net diff and the candidate's tests or runtime evidence. Avoid exaggerated language and performance or compatibility claims without evidence.

## Validate the release

Require a descriptive first Markdown heading in the format `# PreySense v{version} - {Key Improvements}`. Use that heading as the GitHub release name and omit it from the published body. Use headings and short bullets that the native updater can render. Preserve reviewed descriptions unless revision was requested. Use `docs/releases/vVERSION.md` only when the intended version is known. Otherwise use an unversioned draft and record the baseline, candidate, and pending version outside the release copy. Verify the candidate tag, assembly version, file version, and portable executable metadata together once the version is assigned. Regenerate the notes against the integrated candidate before publishing. Drafting does not authorize publishing or pushing a tag. Follow the risk-based validation in `docs/release-publication.md`. A successful production build covers cosmetic changes. Use targeted tests for functional changes, relevant physical validation for hardware changes, and a full regression run plus appropriate smoke testing for major changes. Documentation-only changes need no application rebuild. Reuse evidence for unchanged functionality, report only checks actually run, and refresh screenshots only when useful.

Prefer the verified local publisher and keep CI separate. Compare uploaded hashes with the verified package and check the live release title, links, version and updater asset names. Preserve stable assets. Use literal UTF-8 Markdown, not interpolated PowerShell here-strings.
