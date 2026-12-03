# Experimental diagnostic distribution

Codex and Cursor share [PreySense-Diagnostics](https://github.com/hammadzaigham/PreySense-Diagnostics) for public diagnostic downloads. The agent assigned to the issue owns its package and comment. Coordinate through the assignment and check the repository, release and issue before publishing.

1. Confirm the account with `gh auth status`. Read the latest conversation using `gh issue view <issue> -R hammadzaigham/PreySense --comments`. Proceed when there is a verified package or a substantive evidence-backed reply.
2. Build from the exact clean source commit and record its full SHA. Verify the intended diagnostic command, its safeguards, configuration isolation and updater isolation. Review the archive contents for credentials, machine-specific paths, personal data, private configuration and unrelated binaries.
3. Name the ZIP and diagnostic release tag with the issue, model and source commit, for example `issue-94-ph16-73-f5c771d.zip` and `issue-94-ph16-73-f5c771d`. Calculate the ZIP hash with `Get-FileHash -Algorithm SHA256` and publish a matching `.sha256` file. Check `gh release view <tag> -R hammadzaigham/PreySense-Diagnostics` first. If the name exists, verify the existing bytes. Use a distinct revision suffix for different verified contents and never overwrite an asset.
4. Use `gh release create <tag> <zip> <checksum> -R hammadzaigham/PreySense-Diagnostics --title <title> --notes-file <file> --latest=false`. Include the source SHA and the applicable issue in the notes. Download the ZIP from the public browser-download URL without authentication and verify the downloaded SHA-256 before sharing it.
5. Post the package link with `gh issue comment <issue> -R hammadzaigham/PreySense --body-file <file>`. Include the hardware and firmware prerequisites, exact command, expected outputs, what the tester should return after reviewing it, and the distinction between verified behavior and the hypothesis being tested. For a write probe, include safe skip and recovery instructions. Record the comment URL and public download URL.

Diagnostic tags and assets belong in the diagnostics repository. Stable PreySense releases, tags, assets, and updater metadata stay separate. Keep issues open until the reporter confirms resolution.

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
