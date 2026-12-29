# Shared initialization loader for test tools
$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes

$nativeCs = Join-Path $PSScriptRoot 'PreySenseNative.cs'
$hash = (Get-FileHash -LiteralPath $nativeCs -Algorithm SHA256).Hash.Substring(0, 12)
$binDir = Join-Path $PSScriptRoot 'bin'
if (-not (Test-Path $binDir)) {
    New-Item -ItemType Directory -Path $binDir -Force | Out-Null
}
$dllPath = Join-Path $binDir "PreySenseNative_$hash.dll"

$expectedAssemblyName = "PreySenseNative_$hash"
if (-not (Test-Path -LiteralPath $dllPath)) {
    Get-ChildItem -Path $binDir -Filter 'PreySenseNative_*.dll' -ErrorAction SilentlyContinue |
        Remove-Item -Force -ErrorAction SilentlyContinue
    Add-Type -TypeDefinition (Get-Content -LiteralPath $nativeCs -Raw) -OutputAssembly $dllPath
}

$loadedMatching = [AppDomain]::CurrentDomain.GetAssemblies() |
    Where-Object {
        $_.GetName().Name -eq $expectedAssemblyName -and
        $_.GetType('PreySense.TestTools.WindowHelper', $false)
    }
$loadedAny = [AppDomain]::CurrentDomain.GetAssemblies() |
    Where-Object { $_.GetType('PreySense.TestTools.WindowHelper', $false) }

if (-not $loadedMatching -and $script:PreySenseNativeLoadedHash -ne $hash) {
    if ($loadedAny) {
        throw "PreySenseNative.cs changed (expected $expectedAssemblyName) while an older assembly is already loaded in this PowerShell session. Start a fresh PowerShell process."
    }
    try {
        Add-Type -Path $dllPath
        $script:PreySenseNativeLoadedHash = $hash
    } catch [System.IO.FileLoadException] {
        # Some PowerShell hosts block loading locally compiled assemblies from disk (0x80131515);
        # fall back to in-memory compilation while preserving the per-session source hash check.
        Add-Type -TypeDefinition (Get-Content -LiteralPath $nativeCs -Raw)
        $script:PreySenseNativeLoadedHash = $hash
    }
}
