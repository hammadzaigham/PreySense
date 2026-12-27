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
    @{ Name = 'thin-lto-opt3'; RustFlags = '-C opt-level=3 -C lto=thin -C codegen-units=1 -C strip=symbols -C debuginfo=2' }
)
if ($IncludeFatLto) {
    $variants += @{ Name = 'fat-lto-opt3'; RustFlags = '-C opt-level=3 -C lto=fat -C codegen-units=1 -C strip=symbols -C debuginfo=2' }
}
if ($IncludeOptSize) {
    $variants += @{ Name = 'fat-lto-opts'; RustFlags = '-C opt-level=s -C lto=fat -C codegen-units=1 -C strip=symbols -C debuginfo=2' }
}
if ($IncludeStaticCrt) {
    $variants += @{ Name = 'thin-lto-opt3-static-crt'; RustFlags = '-C opt-level=3 -C lto=thin -C codegen-units=1 -C strip=symbols -C debuginfo=2 -C target-feature=+crt-static' }
}

$results = @()
Push-Location $wsRoot
try {
    foreach ($v in $variants) {
        $targetDir = Join-Path $OutputDir ("target-" + $v.Name)
        $env:CARGO_TARGET_DIR = $targetDir
        $env:RUSTFLAGS = $v.RustFlags
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        & powershell -NoProfile -ExecutionPolicy Bypass -File $invokeCargo -ArgsLine 'build --release --bin PreySense'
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
    Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    Pop-Location
}

$summary = $results | ConvertTo-Json -Depth 4
Set-Content -LiteralPath (Join-Path $OutputDir 'summary.json') -Value $summary -Encoding UTF8
Write-Output $summary
