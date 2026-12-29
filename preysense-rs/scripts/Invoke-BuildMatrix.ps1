<#
.SYNOPSIS
    Post-parity release compiler optimization matrix for preysense-rs (ADR Addendum #10).
    Compares opt-level/LTO/codegen-units/CRT variants, preserves PDB symbols separately,
    and writes executable sizes and SHA-256 digests.
    Never uses UPX or target-cpu=native.
#>
[CmdletBinding()]
param(
    [string]$OutputDir = '',
    [switch]$IncludeFatLto,
    [switch]$IncludeOptSize,
    [switch]$IncludeStaticCrt
)

$ErrorActionPreference = 'Stop'

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$wsRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = Join-Path $repoRoot '.artifacts\dev\rust-build-matrix'
}
New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
$invokeCargo = Join-Path $PSScriptRoot 'Invoke-Cargo.ps1'

$variants = @(
    @{ Name = 'thin-lto-opt3'; OptLevel = '3'; Lto = 'thin'; CodegenUnits = '1'; Strip = 'symbols'; Debug = '2'; RustFlags = '' }
)
if ($IncludeFatLto) {
    $variants += @{ Name = 'fat-lto-opt3'; OptLevel = '3'; Lto = 'fat'; CodegenUnits = '1'; Strip = 'symbols'; Debug = '2'; RustFlags = '' }
}
if ($IncludeOptSize) {
    $variants += @{ Name = 'fat-lto-opts'; OptLevel = 's'; Lto = 'fat'; CodegenUnits = '1'; Strip = 'symbols'; Debug = '2'; RustFlags = '' }
}
if ($IncludeStaticCrt) {
    $variants += @{ Name = 'thin-lto-opt3-static-crt'; OptLevel = '3'; Lto = 'thin'; CodegenUnits = '1'; Strip = 'symbols'; Debug = '2'; RustFlags = '-C target-feature=+crt-static' }
}

$results = @()
Push-Location $wsRoot
try {
    foreach ($v in $variants) {
        $targetDir = Join-Path $OutputDir ("target-" + $v.Name)
        $env:CARGO_TARGET_DIR = $targetDir
        $env:CARGO_PROFILE_RELEASE_OPT_LEVEL = $v.OptLevel
        $env:CARGO_PROFILE_RELEASE_LTO = $v.Lto
        $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = $v.CodegenUnits
        $env:CARGO_PROFILE_RELEASE_STRIP = $v.Strip
        $env:CARGO_PROFILE_RELEASE_DEBUG = $v.Debug
        if ([string]::IsNullOrEmpty($v.RustFlags)) {
            Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
        } else {
            $env:RUSTFLAGS = $v.RustFlags
        }
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        & powershell -NoProfile -ExecutionPolicy Bypass -File $invokeCargo -ArgsLine "build --release --bin PreySense"
        $sw.Stop()
        if ($LASTEXITCODE -ne 0) {
            throw "Build failed for variant $($v.Name) (exit $LASTEXITCODE)"
        }

        $exePath = Join-Path $targetDir 'release\PreySense.exe'
        $pdbPath = Join-Path $targetDir 'release\PreySense.pdb'
        $outSub = Join-Path $OutputDir $v.Name
        New-Item -ItemType Directory -Path $outSub -Force | Out-Null
        Copy-Item -LiteralPath $exePath -Destination (Join-Path $outSub 'PreySense.exe') -Force
        if (Test-Path -LiteralPath $pdbPath) {
            Copy-Item -LiteralPath $pdbPath -Destination (Join-Path $outSub 'PreySense.pdb') -Force
        }

        $item = Get-Item -LiteralPath $exePath
        $sha = (Get-FileHash -LiteralPath $exePath -Algorithm SHA256).Hash
        $results += [ordered]@{
            variant        = $v.Name
            optLevel       = $v.OptLevel
            lto            = $v.Lto
            rustFlags      = $v.RustFlags
            buildSeconds   = [Math]::Round($sw.Elapsed.TotalSeconds, 2)
            exeBytes       = $item.Length
            exeMB          = [Math]::Round($item.Length / 1MB, 2)
            pdbBytes       = if (Test-Path -LiteralPath $pdbPath) { (Get-Item -LiteralPath $pdbPath).Length } else { 0 }
            sha256         = $sha
        }
    }
}
finally {
    Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    Remove-Item Env:CARGO_PROFILE_RELEASE_OPT_LEVEL -ErrorAction SilentlyContinue
    Remove-Item Env:CARGO_PROFILE_RELEASE_LTO -ErrorAction SilentlyContinue
    Remove-Item Env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS -ErrorAction SilentlyContinue
    Remove-Item Env:CARGO_PROFILE_RELEASE_STRIP -ErrorAction SilentlyContinue
    Remove-Item Env:CARGO_PROFILE_RELEASE_DEBUG -ErrorAction SilentlyContinue
    Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    Pop-Location
}

$summary = $results | ConvertTo-Json -Depth 4
Set-Content -LiteralPath (Join-Path $OutputDir 'summary.json') -Value $summary -Encoding UTF8
Write-Output $summary
