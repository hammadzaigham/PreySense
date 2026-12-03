# PreySense Experimental Diagnostic Distribution Workflow

This document defines the shared workflow for distributing experimental hardware diagnostic packages and communicating with GitHub issue reporters across agents (Cursor and Codex) without touching stable production releases or the updater.

## Repository & Release Policy

- **Dedicated public repository**: [`hammadzaigham/PreySense-Diagnostics`](https://github.com/hammadzaigham/PreySense-Diagnostics)
- **Production isolation**: Never create experimental releases, tags, or diagnostic binary assets in the main `hammadzaigham/PreySense` repository. Keep stable releases (e.g., `v3.3.3`) and automatic update infrastructure untouched.
- **Immutable releases & naming**:
  - Tag format: `issue-<number>-<model>-<short-sha>` (e.g., `issue-94-ph16-73-f5c771d`)
  - Asset format: `PreySense-Issue<number>-<MODEL>-<short-sha>.zip` alongside `CHECKSUMS.txt`
  - Never overwrite an existing diagnostic package or tag with different contents; publish a new tag/asset for a new checkpoint.
- **Verification before posting**:
  1. Confirm the archive matches the stated source commit and contains no personal paths, credentials, tokens, or private configurations.
  2. Include the ZIP SHA-256 checksum and per-file checksums (`CHECKSUMS.txt`).
  3. Verify the uploaded release asset is publicly downloadable (unauthenticated `HEAD` / `curl -sI -L` returns `200 OK` with exact `Content-Length`) before linking it in an issue comment.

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
