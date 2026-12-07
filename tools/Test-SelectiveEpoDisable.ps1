<#
.SYNOPSIS
    Consolidated elevated A/B validation for selective Intel EPO bypass via a temporary
    non-Balanced Windows power scheme personality (preserving ipfsvc/dptftcs/DTT thermal/APO/XTU).
.DESCRIPTION
    Run from an elevated Administrator PowerShell prompt:
      powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\Test-SelectiveEpoDisable.ps1
    Creates a temporary duplicate of High Performance (non-Balanced personality), applies
    distinct P-core/E-core PROCFREQMAX (3600/2600 MHz) and PERFEPP (15/70%), monitors
    readback + loaded CPU clocks + ipfsvc/dptftcs service health for HoldSeconds (default 120s),
    then restores the original Balanced scheme and deletes the temporary scheme.
#>
param(
    [int]$HoldSeconds = 120
)

$ErrorActionPreference = 'Stop'
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
if (-not (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "Elevation required to create/activate temporary test power scheme and inspect DriverData."
}

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class SelectiveEpoTest {
    [DllImport("powrprof.dll")] public static extern uint PowerGetActiveScheme(IntPtr r, out IntPtr p);
    [DllImport("powrprof.dll")] public static extern uint PowerSetActiveScheme(IntPtr r, ref Guid g);
    [DllImport("powrprof.dll")] public static extern uint PowerDuplicateScheme(IntPtr r, ref Guid src, out IntPtr dstPtr);
    [DllImport("powrprof.dll")] public static extern uint PowerDeleteScheme(IntPtr r, ref Guid g);
    [DllImport("powrprof.dll")] public static extern uint PowerReadACValueIndex(IntPtr r, ref Guid s, ref Guid sub, ref Guid set, out uint v);
    [DllImport("powrprof.dll")] public static extern uint PowerReadDCValueIndex(IntPtr r, ref Guid s, ref Guid sub, ref Guid set, out uint v);
    [DllImport("powrprof.dll")] public static extern uint PowerWriteACValueIndex(IntPtr r, ref Guid s, ref Guid sub, ref Guid set, uint v);
    [DllImport("powrprof.dll")] public static extern uint PowerWriteDCValueIndex(IntPtr r, ref Guid s, ref Guid sub, ref Guid set, uint v);
    [DllImport("kernel32.dll")] public static extern IntPtr LocalFree(IntPtr p);

    public static Guid GetActive() {
        IntPtr p;
        uint rc = PowerGetActiveScheme(IntPtr.Zero, out p);
        if (rc != 0) throw new InvalidOperationException("PowerGetActiveScheme failed: " + rc);
        try { return Marshal.PtrToStructure<Guid>(p); } finally { LocalFree(p); }
    }

    public static Guid Duplicate(Guid src) {
        IntPtr p;
        uint rc = PowerDuplicateScheme(IntPtr.Zero, ref src, out p);
        if (rc != 0) throw new InvalidOperationException("PowerDuplicateScheme failed: " + rc);
        try { return Marshal.PtrToStructure<Guid>(p); } finally { LocalFree(p); }
    }
}
"@

$sub   = [Guid]"54533251-82be-4824-96c1-47b60b740d00"
$f0    = [Guid]"75b0ae3f-bce0-45a7-8c89-c9611c25e100" # E-core max freq
$f1    = [Guid]"75b0ae3f-bce0-45a7-8c89-c9611c25e101" # P-core max freq
$epp0  = [Guid]"36687f9e-e3a5-4dbf-b1dc-15eb381c6863" # E-core EPP
$epp1  = [Guid]"36687f9e-e3a5-4dbf-b1dc-15eb381c6864" # P-core EPP
$hiPerf = [Guid]"8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"

$origScheme = [SelectiveEpoTest]::GetActive()
$tempScheme = [Guid]::Empty

function Read-Scheme($g) {
    $res = @{}
    foreach ($pair in @(@("F0",$f0), @("F1",$f1), @("Epp0",$epp0), @("Epp1",$epp1))) {
        [uint32]$ac=0; [uint32]$dc=0
        [void][SelectiveEpoTest]::PowerReadACValueIndex([IntPtr]::Zero, [ref]$g, [ref]$sub, [ref]$pair[1], [ref]$ac)
        [void][SelectiveEpoTest]::PowerReadDCValueIndex([IntPtr]::Zero, [ref]$g, [ref]$sub, [ref]$pair[1], [ref]$dc)
        $res[$pair[0]] = "$ac/$dc"
    }
    return $res
}

function Sample-Clock {
    $c = Get-Counter '\Processor Information(_Total)\% Processor Performance','\Processor Information(_Total)\Processor Frequency' -ErrorAction SilentlyContinue
    $perf = [math]::Round($c.CounterSamples[0].CookedValue, 1)
    $freq = [math]::Round($c.CounterSamples[1].CookedValue, 0)
    return "Perf=${perf}% Base=${freq}MHz Est=$([math]::Round($freq * $perf / 100, 0))MHz"
}

Write-Output "Original Active Scheme: $origScheme"
Write-Output "Services before: ipfsvc=$((Get-Service ipfsvc).Status) dptftcs=$((Get-Service dptftcs).Status)"
Write-Output "DriverData\Intel\DTT\configuration exists: $(Test-Path 'C:\Windows\System32\drivers\DriverData\Intel\DTT\configuration')"

try {
    $tempScheme = [SelectiveEpoTest]::Duplicate($hiPerf)
    Write-Output "Created temporary non-Balanced scheme: $tempScheme"

    [void][SelectiveEpoTest]::PowerWriteACValueIndex([IntPtr]::Zero, [ref]$tempScheme, [ref]$sub, [ref]$f0, 2600)
    [void][SelectiveEpoTest]::PowerWriteDCValueIndex([IntPtr]::Zero, [ref]$tempScheme, [ref]$sub, [ref]$f0, 2600)
    [void][SelectiveEpoTest]::PowerWriteACValueIndex([IntPtr]::Zero, [ref]$tempScheme, [ref]$sub, [ref]$f1, 3600)
    [void][SelectiveEpoTest]::PowerWriteDCValueIndex([IntPtr]::Zero, [ref]$tempScheme, [ref]$sub, [ref]$f1, 3600)
    [void][SelectiveEpoTest]::PowerWriteACValueIndex([IntPtr]::Zero, [ref]$tempScheme, [ref]$sub, [ref]$epp0, 70)
    [void][SelectiveEpoTest]::PowerWriteDCValueIndex([IntPtr]::Zero, [ref]$tempScheme, [ref]$sub, [ref]$epp0, 75)
    [void][SelectiveEpoTest]::PowerWriteACValueIndex([IntPtr]::Zero, [ref]$tempScheme, [ref]$sub, [ref]$epp1, 15)
    [void][SelectiveEpoTest]::PowerWriteDCValueIndex([IntPtr]::Zero, [ref]$tempScheme, [ref]$sub, [ref]$epp1, 20)

    $rcSet = [SelectiveEpoTest]::PowerSetActiveScheme([IntPtr]::Zero, [ref]$tempScheme)
    Write-Output "Activated temp scheme rc=$rcSet"

    $j = 1..4 | ForEach-Object { Start-Job { $sw = [Diagnostics.Stopwatch]::StartNew(); while ($sw.ElapsedMilliseconds -lt 2500) { $null = [math]::Sqrt(123456.789) } } }
    Start-Sleep -Milliseconds 1200
    Write-Output "Loaded clock under 3600/2600 MHz cap: $(Sample-Clock)"
    $j | Wait-Job | Remove-Job

    $steps = [math]::Max(1, [int]($HoldSeconds / 30))
    for ($s = 0; $s -le $steps; $s++) {
        if ($s -gt 0) { Start-Sleep -Seconds 30 }
        $r = Read-Scheme $tempScheme
        Write-Output ("T+{0}s: F0(E)={1} F1(P)={2} Epp0(E)={3} Epp1(P)={4}" -f ($s*30), $r.F0, $r.F1, $r.Epp0, $r.Epp1)
    }

    Write-Output "Services after: ipfsvc=$((Get-Service ipfsvc).Status) dptftcs=$((Get-Service dptftcs).Status)"
}
finally {
    [void][SelectiveEpoTest]::PowerSetActiveScheme([IntPtr]::Zero, [ref]$origScheme)
    if ($tempScheme -ne [Guid]::Empty) {
        [void][SelectiveEpoTest]::PowerDeleteScheme([IntPtr]::Zero, [ref]$tempScheme)
    }
    Write-Output "Restored active scheme: $([SelectiveEpoTest]::GetActive())"
}
