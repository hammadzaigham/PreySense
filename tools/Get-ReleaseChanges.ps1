param(
    [Parameter(Mandatory)][string]$Previous,
    [string]$Candidate = 'HEAD'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$changes = git -C $root diff --name-status --find-renames $Previous $Candidate --
if ($LASTEXITCODE -ne 0) { throw 'Could not compare the release revisions.' }

$changes | ForEach-Object {
    $columns = $_ -split "`t"
    $path = $columns[-1]
    $area = switch -Regex ($path) {
        '^PreySense.Tests/' { 'Tests'; break }
        '(^\.github/|^docs/releases/|^Directory.Build.props$)' { 'Release'; break }
        '(Update|MarkdownNotes)' { 'Updater'; break }
        '(Game|Artwork)' { 'Games'; break }
        '^PreySense.Overlay/' { 'Overlay'; break }
        '^PreySense.Frontend/' { 'Desktop UI'; break }
        '^PreySense.Core/' { 'Core'; break }
        default { 'Other' }
    }
    [pscustomobject]@{ Area = $area; Change = $columns[0]; Path = $path }
} | Sort-Object Area, Path
