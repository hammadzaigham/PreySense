[CmdletBinding(DefaultParameterSetName = 'Preview')]
param(
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+(?:\.[1-9]\d*)?$')][string]$Version,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-fA-F]{40}$')][string]$SourceCommit,
    [Parameter(Mandatory)][string]$ArtifactDirectory,
    [Parameter(ParameterSetName = 'Publish', Mandatory)][switch]$Publish,
    [Parameter(ParameterSetName = 'Draft', Mandatory)][switch]$StageDraft
)

$ErrorActionPreference = 'Stop'
$repo = 'hammadzaigham/PreySense'
$root = Split-Path -Parent $PSScriptRoot
$tag = "v$Version"
$SourceCommit = $SourceCommit.ToLowerInvariant()
$directory = (Get-Item -LiteralPath $ArtifactDirectory).FullName
function Invoke-CheckedGitHub {
    $result = & gh @args
    if ($LASTEXITCODE -ne 0) { throw "GitHub CLI failed ($LASTEXITCODE): $($args[0]) $($args[1])" }
    $result
}

$evidence = Get-Content -LiteralPath (Join-Path $directory 'release-evidence.json') -Raw | ConvertFrom-Json
if ($evidence.sourceCommit -ne $SourceCommit -or $evidence.version -ne $Version) {
    throw 'Release evidence must identify the requested version and full source SHA.'
}
$assets = @(foreach ($name in @('PreySense.exe')) {
    $file = Get-Item -LiteralPath (Join-Path $directory $name)
    if ($file.PSIsContainer) { throw "Expected an asset file: $name" }
    $digest = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($digest -ne $evidence.sha256.$name) { throw "Evidence hash does not match $name." }
    [pscustomobject]@{ Name = $name; Path = $file.FullName; Size = $file.Length; Digest = "sha256:$digest" }
})
$exe = [Diagnostics.FileVersionInfo]::GetVersionInfo($assets[0].Path)
$expectedFileVersion = if (([version]$Version).Revision -lt 0) { "$Version.0" } else { $Version }
if ($exe.ProductName -cne 'PreySense' -or $exe.FileVersion -ne $expectedFileVersion -or
    $exe.ProductVersion -ne "$Version+$SourceCommit") {
    throw 'Executable metadata must identify a production build of this version and exact source commit.'
}
function Get-EvidenceFile([string]$name) {
    if (!$name -or [IO.Path]::GetFileName($name) -cne $name) {
        throw 'Evidence references must be filenames in the artifact directory.'
    }
    $file = Get-Item -LiteralPath (Join-Path $directory $name)
    if ($file.PSIsContainer -or $file.Length -eq 0) { throw "Missing or empty evidence: $name" }
    $file.FullName
}
if (!$evidence.testResults) { throw 'A successful Release test TRX is required.' }
foreach ($test in $evidence.testResults) {
    [xml]$trx = Get-Content -LiteralPath (Get-EvidenceFile $test) -Raw
    $summary = $trx.TestRun.ResultSummary
    $counters = $summary.Counters
    if ($summary.outcome -notin @('Completed', 'Passed') -or [int]$counters.passed -lt 1 -or
        [int]$counters.failed -ne 0 -or [int]$counters.error -ne 0 -or [int]$counters.timeout -ne 0 -or
        [int]$counters.aborted -ne 0) {
        throw "Test evidence does not show a successful run: $test"
    }
}
if (!$StageDraft) {
    if ($evidence.smokeTest.passed -isnot [bool] -or !$evidence.smokeTest.passed) {
        throw 'The exact packaged executable must pass a smoke test before publication.'
    }
    $null = Get-EvidenceFile $evidence.smokeTest.report
}

$notes = @(& git -C $root show ("{0}:docs/releases/{1}.md" -f $SourceCommit, $tag))
if ($LASTEXITCODE -ne 0) { throw "Reviewed release notes for $tag are missing from the source commit." }
$heading = [regex]::Match([string]($notes | Select-Object -First 1),
    "^# (PreySense $([regex]::Escape($tag)) - (\S.{2,99}))$")
$improvements = $heading.Groups[2].Value
if (!$heading.Success -or $improvements -match '^v?\d+(\.\d+)*\s*$' -or $improvements -notmatch '\p{L}') {
    throw "The first line must be '# PreySense $tag - <key improvements>'."
}
$title = $heading.Groups[1].Value.Trim()
$body = ($notes | Select-Object -Skip 1) -join "`n"
$rawBase = "https://raw.githubusercontent.com/$repo/$SourceCommit"
$body = $body -replace 'src="(?:\.\./)+pics/', ('src="' + $rawBase + '/pics/')
$body = $body -replace 'src="/pics/', ('src="' + $rawBase + '/pics/')
$body = $body.Trim()
if (!$body) { throw 'Reviewed release notes must include a body.' }

$remoteCommit = Invoke-CheckedGitHub api "repos/$repo/commits/$SourceCommit" --jq .sha
if ($remoteCommit -ne $SourceCommit) { throw 'Source commit is not verified on GitHub.' }
$ref = "refs/tags/$tag"
function Get-TagCommit {
    $refs = @(& git ls-remote "https://github.com/$repo.git" $ref "$ref^{}")
    if ($LASTEXITCODE -ne 0) { throw 'Could not verify the remote tag.' }
    $peeled = $refs | Where-Object { $_.EndsWith("$ref^{}") } | Select-Object -First 1
    if ($peeled) { return ($peeled -split '\s+')[0] }
    if ($refs) { return ($refs[0] -split '\s+')[0] }
}
$tagCommit = Get-TagCommit
if ($tagCommit -and $tagCommit -ne $SourceCommit) { throw "Remote $tag points to a different commit." }

$filter = '.[] | select(.tag_name == "' + $tag + '") | .id'
$id = @(Invoke-CheckedGitHub api --paginate "repos/$repo/releases?per_page=100" --jq $filter)
if ($id.Count -gt 1) { throw "Several releases claim $tag." }
$release = $null
if ($id.Count) {
    $release = Invoke-CheckedGitHub api "repos/$repo/releases/$($id[0])" | ConvertFrom-Json
    if (!$release.draft) { throw "A public release already exists for $tag." }
}

# A tag pointing to the old workflow would still start the old publisher.
$workflow = & git -C $root show ("{0}:.github/workflows/release.yml" -f $SourceCommit)
if ($LASTEXITCODE -ne 0 -or ($workflow -match '^\s{2}push:') -or !($workflow -match '^\s{2}workflow_dispatch:')) {
    throw 'Integrate the dispatch-only workflow into the release source before staging.'
}
if ($release) {
    if ($release.name -cne $title -or ([string]$release.body).Trim() -cne $body) {
        throw 'Draft does not match the reviewed release notes.'
    }
    foreach ($uploaded in $release.assets) {
        if (!($assets | Where-Object { $_.Name -ceq $uploaded.name -and $_.Digest -eq $uploaded.digest })) {
            throw "Draft contains an unexpected asset or digest: $($uploaded.name)."
        }
    }
}

Write-Host $title
$assets | ForEach-Object { Write-Host "$($_.Digest)  $($_.Name)" }
if (!$Publish -and !$StageDraft) {
    Write-Host "Dry run: verified $SourceCommit, evidence, and release notes. No remote changes."
    return
}

if (!$tagCommit) {
    $null = Invoke-CheckedGitHub api --method POST "repos/$repo/git/refs" -f "ref=$ref" -f "sha=$SourceCommit"
}
if ((Get-TagCommit) -ne $SourceCommit) { throw 'Remote tag verification failed.' }

$endpoint = "repos/$repo/releases"
if (!$release) {
    $draftFields = @('-f', "tag_name=$tag", '-f', "target_commitish=$SourceCommit",
        '-f', "name=$title", '-f', "body=$body", '-F', 'draft=true')
    $release = Invoke-CheckedGitHub api --method POST $endpoint @draftFields | ConvertFrom-Json
}
$endpoint += "/$($release.id)"
if (!$release.draft -or $release.name -cne $title -or $release.body.Trim() -cne $body) {
    throw 'Draft does not match the reviewed release notes.'
}
foreach ($asset in $assets) {
    $existing = @($release.assets | Where-Object name -CEQ $asset.Name)
    if (!$existing.Count) {
        $null = Invoke-CheckedGitHub release upload $tag $asset.Path --repo $repo
    } elseif ($existing.Count -ne 1 -or $existing[0].digest -ne $asset.Digest) {
        throw "Draft already contains different bytes for $($asset.Name)."
    }
}
$release = Invoke-CheckedGitHub api $endpoint | ConvertFrom-Json
if (!$release.draft -or $release.assets.Count -ne $assets.Count -or
    $release.name -cne $title -or $release.body.Trim() -cne $body) { throw 'Draft changed while staging.' }
foreach ($asset in $assets) {
    $uploaded = @($release.assets | Where-Object name -CEQ $asset.Name)
    if ($uploaded.Count -ne 1 -or $uploaded[0].state -ne 'uploaded' -or
        $uploaded[0].digest -ne $asset.Digest -or $uploaded[0].size -ne $asset.Size) {
        throw "GitHub did not verify $($asset.Name)."
    }
}
if ($Publish) {
    if ((Get-TagCommit) -ne $SourceCommit) { throw 'Remote tag changed before publication.' }
    $release = Invoke-CheckedGitHub api --method PATCH $endpoint -F draft=false | ConvertFrom-Json
    if ($release.draft) { throw 'GitHub did not publish the release.' }
}
$release.html_url
