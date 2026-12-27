# Diagnostic distribution

## PreySense Probe

PreySense Probe is distributed independently through [Acer-Firmware-Archive](https://github.com/hammadzaigham/Acer-Firmware-Archive). Starting with PreySense v3.3.4.1, application releases and the application updater carry only `PreySense.exe`.

1. Build the standalone `PreySense-Probe.zip` and its SHA-256 sidecar with `./tools/Prepare-ProbePackage.ps1 -Output dist/probe`. Use a fresh output directory and test the packaged collector.
2. For the initial independent package or a later diagnostic functionality change, create a draft release in `hammadzaigham/Acer-Firmware-Archive` using the Probe's own version (for example, `probe-v1.3.4`). Record the source commit, review the asset and checksum, and leave prior tags and assets intact.
3. Publish the verified Probe release as the archive repository's latest stable release. Verify the public [permanent ZIP link](https://github.com/hammadzaigham/Acer-Firmware-Archive/releases/latest/download/PreySense-Probe.zip) and compare its SHA-256 with the uploaded checksum. Issue-specific test packages are prereleases and should not replace it.

## Issue-specific diagnostics

Contributors share [Acer-Firmware-Archive](https://github.com/hammadzaigham/Acer-Firmware-Archive) for public diagnostic downloads. The person assigned to an issue owns its package and comment. Check the repository, release, and issue before publishing anything new.

1. Confirm the account with `gh auth status`. Read the latest conversation using `gh issue view <issue> -R hammadzaigham/PreySense --comments`.
2. Build from the exact clean source commit and record its full SHA. Verify the command, its safety checks, config isolation, and updater isolation. Check the archive for credentials, machine-specific paths, personal data, private config files, and unrelated binaries.
3. Name the ZIP and tag with the issue, model, and source commit (for example, `issue-94-ph16-73-f5c771d.zip` and `issue-94-ph16-73-f5c771d`). Generate a matching `.sha256` file with `Get-FileHash -Algorithm SHA256`. Check `gh release view <tag> -R hammadzaigham/Acer-Firmware-Archive` first — never overwrite an existing asset.
4. Run `gh release create <tag> <zip> <checksum> -R hammadzaigham/Acer-Firmware-Archive --title <title> --notes-file <file> --latest=false`. Include the source SHA and issue number in the notes. Re-download the ZIP without authentication and check its SHA-256 before sharing it.
5. Post the link with `gh issue comment <issue> -R hammadzaigham/PreySense --body-file <file>`. State prerequisites, the exact command, expected output, what to send back, and what is already proven vs. still being tested. For any test that writes to hardware, include safe skip and recovery steps.

Diagnostic tags and assets stay in `Acer-Firmware-Archive`. Stable `PreySense` releases contain only `PreySense.exe` so the updater stays unaffected. Keep issues open until the reporter confirms the fix.

## GitHub Comment & Release Notes Authoring Precaution

PowerShell double-quoted here-strings (`@" ... "@`) interpret backticks (`` ` ``) as escape sequences (turning `` `n ``, `` `f ``, `` `b ``, `` `t ``, and inline code spans into control characters and malformed Markdown).

To prevent corrupted comments or release notes:

1. **Always author GitHub comments and release notes using either**:
   - A literal UTF-8 Markdown file written directly (e.g., via file write tools, passed to `gh issue comment --body-file`, `gh release create --notes-file`, or `gh api --method PATCH ... -F body=@<file>`), **or**
   - A **single-quoted** PowerShell here-string (`@' ... '@`) written with UTF-8 encoding.
   - Never use double-quoted PowerShell here-strings (`@" ... "@`) for Markdown containing backticks or code fences.
2. **Always verify the published text through the GitHub API immediately after posting or editing**:
   - Fetch the live body via `gh api repos/<owner>/<repo>/issues/comments/<id> --jq .body` (or `releases/tags/<tag>`).
   - Confirm zero unexpected ASCII control characters (`[\x00-\x08\x0B\x0C\x0E-\x1F]`) and intact inline code spans, links, and fenced code blocks.
   - If formatting issues are found, **edit the existing comment/release in place** rather than creating duplicate comments or re-uploading unchanged ZIP assets.
