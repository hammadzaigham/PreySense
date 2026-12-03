param(
    [string]$Configuration = "Release",
    [string]$Runtime = "win-x64",
    [string]$Output = "dist",
    [switch]$Experimental
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Split-Path -Parent $scriptDir
Set-Location $root

$outputPath = if ([System.IO.Path]::IsPathRooted($Output)) { $Output } else { Join-Path $root $Output }
$outputPath = [System.IO.Path]::GetFullPath($outputPath)
$rootPrefix = [System.IO.Path]::GetFullPath($root).TrimEnd('\') + '\'
if (-not $outputPath.StartsWith($rootPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "Publish output must be a subdirectory of the repository."
}
# Only clean dedicated artifact directories, never source or the repository root.
$relativeOutput = $outputPath.Substring($rootPrefix.Length)
if (($relativeOutput -split '[\\/]')[0] -notin @('dist', 'publish')) {
    throw "Publish output must be under dist or publish."
}
$ancestor = $outputPath
while ($ancestor.Length -ge $rootPrefix.Length) {
    if ((Test-Path -LiteralPath $ancestor) -and
        ((Get-Item -LiteralPath $ancestor -Force).Attributes -band [System.IO.FileAttributes]::ReparsePoint)) {
        throw "Publish output cannot traverse a symbolic link or junction."
    }
    $ancestor = Split-Path -Parent $ancestor
}

if (Test-Path -LiteralPath $outputPath) {
    $locked = @()
    Get-ChildItem -LiteralPath $outputPath -Force | ForEach-Object {
        try {
            Remove-Item -LiteralPath $_.FullName -Recurse -Force
        }
        catch {
            $locked += $_.Name
        }
    }
    if ($locked -contains "PreySense.exe") {
        throw "Could not replace PreySense.exe in '$outputPath'. Close the running app and publish again."
    }
    if ($locked.Count -gt 0) {
        Write-Host "Left locked files in place: $($locked -join ', ')"
    }
}

New-Item -ItemType Directory -Path $outputPath -Force | Out-Null

# A regular build or test restore can overwrite the RID-specific assets that WPF needs.
$publishArtifacts = Join-Path ([System.IO.Path]::GetTempPath()) ("preysense-publish-" + [Guid]::NewGuid())
try {
    dotnet publish PreySense.Frontend\PreySense.Frontend.csproj `
        -c $Configuration `
        -r $Runtime `
        --self-contained false `
        --artifacts-path $publishArtifacts `
        -p:PublishSingleFile=true `
        -p:IncludeNativeLibrariesForSelfExtract=true `
        -p:DebugType=None `
        -p:DebugSymbols=false `
        -p:PreySenseExperimental=$($Experimental.IsPresent.ToString().ToLowerInvariant()) `
        -o $outputPath

    if ($LASTEXITCODE -ne 0) {
        throw "dotnet publish failed with exit code $LASTEXITCODE."
    }
}
finally {
    if (Test-Path -LiteralPath $publishArtifacts) {
        Remove-Item -LiteralPath $publishArtifacts -Recurse -Force -ErrorAction Continue
    }
}

$publishedExe = Join-Path $outputPath "PreySense.Frontend.exe"
$releaseExe = Join-Path $outputPath "PreySense.exe"
if (Test-Path -LiteralPath $publishedExe) {
    Move-Item -LiteralPath $publishedExe -Destination $releaseExe -Force
}
if (-not (Test-Path -LiteralPath $releaseExe -PathType Leaf)) {
    throw "Publish did not produce PreySense.exe."
}

$pdb = Join-Path $outputPath "PreySense.pdb"
if (Test-Path -LiteralPath $pdb) {
    Remove-Item -LiteralPath $pdb -Force
}
$frontendPdb = Join-Path $outputPath "PreySense.Frontend.pdb"
if (Test-Path -LiteralPath $frontendPdb) {
    Remove-Item -LiteralPath $frontendPdb -Force
}

$sys = Join-Path $outputPath "PreySense.sys"
if (Test-Path -LiteralPath $sys) {
    try {
        Remove-Item -LiteralPath $sys -Force
    }
    catch {
        Write-Host "PreySense.sys is locked. Close PreySense so it is not left next to the exe."
    }
}

Write-Host "Published:"
Get-ChildItem -LiteralPath $outputPath -Force | Select-Object Name, Length, LastWriteTime
