<#
.SYNOPSIS
Lists reviewed disposable PreySense development outputs. Pass -Execute to remove them.
.DESCRIPTION
Run after active release work and builds have finished. Only the named paths in
this checkout are reviewed. Recovered bytes are file lengths, not filesystem allocation.
#>
[CmdletBinding()]
param([switch]$Execute)

$ErrorActionPreference = 'Stop'
$root = (Get-Item -LiteralPath (Split-Path -Parent $PSScriptRoot)).FullName
$rootPrefix = $root.TrimEnd([IO.Path]::DirectorySeparatorChar) + [IO.Path]::DirectorySeparatorChar
$comparison = [StringComparison]::OrdinalIgnoreCase
$gitRoot = & git -C $root rev-parse --show-toplevel
if ($LASTEXITCODE -ne 0 -or !([IO.Path]::GetFullPath($gitRoot).Equals($root, $comparison))) {
    throw 'The script must be run from the tools directory of its own Git checkout.'
}
if ((Get-Item -LiteralPath $root).Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw 'The repository root is a reparse point.'
}

# Exact paths only. Keep the artwork probe source, validation captures, IDE state,
# mixed or personal bin folders, dist/publish packages, and all linked worktrees.
$candidates = @(
    '.fan-editor-release-test', '.fan-rpm-test', '.firmware-stage-tests',
    '.firmware-stage-tests-candidate', '.firmware-stage-tests-final',
    '.v330-audit-tests', '.v330-candidate-regressions', '.v330-committed-tests',
    '.v330-final-tests', '.v330-integration-tests', '.v330-release-regressions',
    '.v330-artwork-probe/bin', '.v330-artwork-probe/obj',
    'scratch', 'TestResults', '.artifacts/test-results', '.pytest_cache',
    'bin/obj', 'PreySense.Core/bin', 'PreySense.Core/obj', 'PreySense.Frontend/obj',
    'PreySense.GpuPower/bin', 'PreySense.GpuPower/obj',
    'PreySense.Overlay/bin', 'PreySense.Overlay/obj', 'PreySense.Tests/obj',
    'publish/import-dialog-width-055ad099'
)

function Test-GeneratedFile($file, [string]$relativeCandidate) {
    $name = $file.Name
    if ($relativeCandidate -eq '.pytest_cache') {
        return $name -in @('.gitignore', 'CACHEDIR.TAG', 'README.md', 'nodeids', 'lastfailed', 'stepwise')
    }
    if ($name -match '^PreySense.*\.exe$') {
        $version = $file.VersionInfo
        if (!$version.FileVersion -or
            [version]::new($version.FileMajorPart, $version.FileMinorPart, $version.FileBuildPart) -ge [version]'3.3.4') {
            return $false
        }
    }
    if ($name -match '^preysense\..*json$|^preysense\.json$') {
        return $name -match '\.(deps|runtimeconfig|sourcelink|dgspec)\.json$'
    }
    return $name -match '(?i)\.(dll|exe|pdb|so|dylib|baml|resources|cache|config|props|targets|editorconfig|lref|Up2Date|trx)$' -or
        $name -match '(?i)\.(g|g\.i|AssemblyInfo|AssemblyAttributes|resources)\.cs$' -or
        $name -match '(?i)\.(deps|runtimeconfig|sourcelink|dgspec)\.json$|^project\.(assets\.json|nuget\.cache)$' -or
        $name -match '(?i)\.FileListAbsolute\.txt$|^\.msCoverage(Extension)?SourceRootsMapping_.*$' -or
        $name -match '(?i)\.csproj\.BuildWithSkipAnalyzers$|^PublishOutputs\.[0-9a-f]+\.txt$' -or
        $name -eq 'MSTest.TestFramework.Extensions.xml'
}

$plannedBytes = [long]0
$recoveredBytes = [long]0
$failed = $false
foreach ($candidate in $candidates) {
    $path = [IO.Path]::GetFullPath((Join-Path $root $candidate))
    $size = [long]0
    $deleting = $false
    try {
        if (!$path.StartsWith($rootPrefix, $comparison)) { throw 'Path is outside the checkout.' }
        if (!(Test-Path -LiteralPath $path)) {
            Write-Output "Absent   $candidate"
            continue
        }

        $directory = Get-Item -LiteralPath $path -Force
        if (!$directory.PSIsContainer) { throw 'Expected a directory.' }
        for ($parent = $directory; !$parent.FullName.Equals($root, $comparison); $parent = $parent.Parent) {
            if (!$parent.FullName.StartsWith($rootPrefix, $comparison) -or
                ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'Path traverses a reparse point or leaves the checkout.'
            }
        }

        $tracked = & git -C $root ls-files -- "$candidate/"
        if ($LASTEXITCODE -ne 0) { throw 'Cannot verify tracked files.' }
        if ($tracked) { throw 'Contains tracked files.' }

        $folders = [Collections.Generic.List[IO.DirectoryInfo]]::new()
        $files = [Collections.Generic.List[IO.FileInfo]]::new()
        $folders.Add($directory)
        $protected = $null
        $retainedLogs = 0
        $eligible = [long]0
        for ($i = 0; $i -lt $folders.Count; $i++) {
            foreach ($entry in Get-ChildItem -LiteralPath $folders[$i].FullName -Force) {
                if (!$entry.FullName.StartsWith($rootPrefix, $comparison) -or
                    ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $entry.Name -eq '.git') {
                    throw 'Contains a reparse point or another checkout.'
                }
                if ($entry.PSIsContainer) {
                    $folders.Add($entry)
                } else {
                    $size += $entry.Length
                    if ($entry.Name -eq 'preysense.log') {
                        $retainedLogs++
                    } elseif (Test-GeneratedFile $entry $candidate) {
                        $files.Add($entry)
                        $eligible += $entry.Length
                    } elseif (!$protected) {
                        $protected = $entry.Name
                    }
                }
            }
        }
        if ($protected) { throw "Contains a protected or unrecognized file ($protected)." }

        $plannedBytes += $eligible
        $note = if ($retainedLogs) { "  Keep $retainedLogs PreySense log(s)." } else { '' }
        Write-Output ('Candidate {0,-46} {1,9:N2} MiB{2}' -f $candidate, ($eligible / 1MB), $note)
        if (!$Execute) { continue }

        $deleting = $true
        foreach ($file in $files) {
            $current = Get-Item -LiteralPath $file.FullName -Force
            if ($current.PSIsContainer -or ($current.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
                $current.Length -ne $file.Length -or $current.LastWriteTimeUtc -ne $file.LastWriteTimeUtc) {
                throw 'A file changed since inspection.'
            }
            Remove-Item -LiteralPath $file.FullName -Force
            $recoveredBytes += $file.Length
        }
        for ($i = $folders.Count - 1; $i -ge 0; $i--) {
            $folder = $folders[$i]
            if (!(Get-ChildItem -LiteralPath $folder.FullName -Force)) {
                Remove-Item -LiteralPath $folder.FullName -Force
            }
        }
        Write-Output "Cleaned   $candidate"
    } catch {
        if ($deleting) { $failed = $true }
        Write-Output ('Retained  {0,-46} {1,9:N2} MiB  {2}' -f $candidate, ($size / 1MB), $_.Exception.Message)
    }
}

Write-Output ('Eligible: {0:N2} MiB ({1} bytes)' -f ($plannedBytes / 1MB), $plannedBytes)
Write-Output ('Recovered: {0:N2} MiB ({1} bytes)' -f ($recoveredBytes / 1MB), $recoveredBytes)
if (!$Execute) { Write-Output 'Dry run. Re-run with -Execute to remove the listed candidates.' }
if ($failed) { exit 1 }
