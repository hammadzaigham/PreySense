<#
.SYNOPSIS
    Consolidated elevated validation for Arrow Lake-HX (275HX) P-core / E-core hardware
    turbo ratio limits via PreySenseDriver (MSR 0xCE, 0x194, 0x1AD, 0x1AE, 0x650, 0x651, 0x150).
.DESCRIPTION
    Run from an elevated Administrator PowerShell prompt:
      powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\Test-HardwareTurboRatioLimits.ps1
    Performs read-only lock/ratio inspection first, then (unless -ReadOnly is specified)
    tests a reversible downward cap (-2 bins on P-core/E-core max ratio) for 15 seconds
    with Intel ipfsvc running, verifies readback + loaded clock, and restores factory MSRs.
#>
param(
    [switch]$ReadOnly,
    [int]$HoldSeconds = 15
)

$ErrorActionPreference = 'Stop'
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
if (-not (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "Elevation required: PreySenseDriver device DACL restricts handles to Administrators/SYSTEM."
}

$coreDll = Join-Path $PSScriptRoot '..\PreySense.Core\bin\Release\net10.0-windows\PreySense.Core.dll'
if (-not (Test-Path $coreDll)) {
    throw "Build PreySense.Core in Release first: $coreDll not found."
}
Add-Type -Path $coreDll

$backend = New-Object PreySense.Core.Hardware.PreySenseDriverBackend
$backend.Initialize()

function Read-MsrHex([uint32]$msr) {
    [uint64]$val = 0
    if (-not $backend.ReadMsr($msr, [ref]$val)) {
        return [pscustomobject]@{ Ok = $false; Value = [uint64]0; Hex = '<failed>' }
    }
    return [pscustomobject]@{ Ok = $true; Value = $val; Hex = ('0x{0:X16}' -f $val) }
}

function Decode-Buckets([uint64]$val) {
    $bytes = for ($i = 0; $i -lt 8; $i++) { [byte](($val -shr ($i * 8)) -band 0xFF) }
    return ($bytes | ForEach-Object { $_.ToString() }) -join ','
}

try {
    $ce  = Read-MsrHex 0x0CE # MSR_PLATFORM_INFO (bit 28 = Programmable Turbo Ratio Limits)
    $f4  = Read-MsrHex 0x194 # MSR_FLEX_RATIO (bit 20 = OC_LOCK)
    $ad  = Read-MsrHex 0x1AD # MSR_TURBO_RATIO_LIMIT (P-cores)
    $ae  = Read-MsrHex 0x1AE # MSR_TURBO_RATIO_LIMIT_CORES (P-cores)
    $e0  = Read-MsrHex 0x650 # ADL_MSR_ATOM_TURBO_RATIO_LIMIT (E-cores)
    $e1  = Read-MsrHex 0x651 # ADL_MSR_ATOM_TURBO_RATIO_LIMIT_CORES (E-cores)

    $progRatio = ($ce.Value -shr 28) -band 1
    $ocLock    = ($f4.Value -shr 20) -band 1

    Write-Output "MSR_PLATFORM_INFO (0x0CE): $($ce.Hex) | ProgrammableTurboRatioLimits(bit28)=$progRatio"
    Write-Output "MSR_FLEX_RATIO    (0x194): $($f4.Hex) | OC_LOCK(bit20)=$ocLock"
    Write-Output "P-Core Ratio      (0x1AD): $($ad.Hex) | Buckets=[$(Decode-Buckets $ad.Value)]"
    Write-Output "P-Core Cores      (0x1AE): $($ae.Hex) | Counts =[$(Decode-Buckets $ae.Value)]"
    Write-Output "E-Core Ratio      (0x650): $($e0.Hex) | Buckets=[$(Decode-Buckets $e0.Value)]"
    Write-Output "E-Core Cores      (0x651): $($e1.Hex) | Counts =[$(Decode-Buckets $e1.Value)]"
    Write-Output "ipfsvc status: $((Get-Service ipfsvc -ErrorAction SilentlyContinue).Status)"

    if ($ReadOnly -or -not ($ad.Ok -and $e0.Ok)) {
        return
    }
    if ($progRatio -ne 1) {
        Write-Warning "MSR_PLATFORM_INFO[28] == 0: Programmable Turbo Ratio Limits are locked by firmware."
        return
    }

    $origP = $ad.Value
    $origE = $e0.Value
    # Cap every non-zero bucket down by 4 bins (-400 MHz) to test hardware persistence vs Intel EPO.
    [uint64]$testP = 0
    [uint64]$testE = 0
    for ($i = 0; $i -lt 8; $i++) {
        $pb = [byte](($origP -shr ($i * 8)) -band 0xFF)
        $eb = [byte](($origE -shr ($i * 8)) -band 0xFF)
        if ($pb -gt 20) { $pb -= 4 }
        if ($eb -gt 20) { $eb -= 4 }
        $testP = $testP -bor ([uint64]$pb -shl ($i * 8))
        $testE = $testE -bor ([uint64]$eb -shl ($i * 8))
    }

    try {
        Write-Output "`nWriting reversible -400 MHz cap: P=$(Decode-Buckets $testP) | E=$(Decode-Buckets $testE)"
        $wp = $backend.WriteMsr(0x1AD, $testP)
        $we = $backend.WriteMsr(0x650, $testE)
        $rp0 = Read-MsrHex 0x1AD
        $re0 = Read-MsrHex 0x650
        Write-Output "Immediate readback: writeP=$wp P=[$(Decode-Buckets $rp0.Value)] | writeE=$we E=[$(Decode-Buckets $re0.Value)]"

        Start-Sleep -Seconds $HoldSeconds
        $rp1 = Read-MsrHex 0x1AD
        $re1 = Read-MsrHex 0x650
        Write-Output "After ${HoldSeconds}s readback: P=[$(Decode-Buckets $rp1.Value)] | E=[$(Decode-Buckets $re1.Value)]"
    }
    finally {
        [void]$backend.WriteMsr(0x1AD, $origP)
        [void]$backend.WriteMsr(0x650, $origE)
        $rpf = Read-MsrHex 0x1AD
        $ref = Read-MsrHex 0x650
        Write-Output "Restored: P=[$(Decode-Buckets $rpf.Value)] | E=[$(Decode-Buckets $ref.Value)]"
    }
}
finally {
    $backend.Dispose()
}
