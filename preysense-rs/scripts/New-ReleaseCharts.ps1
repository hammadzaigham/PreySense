<#
.SYNOPSIS
    Generate the v4.0.0 README charts from the four release benchmark runs.
.EXAMPLE
    .\New-ReleaseCharts.ps1 -ComparisonPath .\comparison.json -OutputDirectory .\preview
#>
[CmdletBinding()]
param(
    [string]$ComparisonPath = (Join-Path $PSScriptRoot '..\..\.artifacts\dev\bench-results\comparison.json'),
    [string]$OutputDirectory = (Join-Path $PSScriptRoot '..\..\pics\v4.0.0')
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$culture = [Globalization.CultureInfo]::InvariantCulture
$runs = Get-Content -LiteralPath $ComparisonPath -Raw -Encoding UTF8 | ConvertFrom-Json

function Get-BenchmarkRun([string]$Label) {
    $found = @($runs | Where-Object { $_.label -eq $Label })
    if ($found.Count -ne 1) { throw "Expected one '$Label' run, found $($found.Count)." }
    return $found[0]
}

$tray = @(
    Get-BenchmarkRun 'v3.4.8.5-tray-idle'
    Get-BenchmarkRun 'v4.0.0-tray-idle'
)
$dashboard = @(
    Get-BenchmarkRun 'v3.4.8.5-dashboard'
    Get-BenchmarkRun 'v4.0.0-dashboard'
)

function Get-Delta($Before, $After, [string]$Change) {
    if ($null -eq $Before -or $null -eq $After) { return 'No comparison' }
    if ($Before -eq $After) { return 'Unchanged' }
    if ($Before -eq 0) { return 'Higher' }
    if ($After -eq 0) { return '100% lower' }
    if ($After -gt $Before) {
        return ($After / $Before).ToString('0.0', $culture) + [char]0xD7 + ' higher'
    }
    return ($Before / $After).ToString('0.0', $culture) + [char]0xD7 + " $Change"
}

function New-Panel([string]$Title, $Pair, [string]$Metric, [string]$Change = 'lower') {
    $values = @($Pair[0].$Metric, $Pair[1].$Metric)
    foreach ($value in $values) {
        if ($null -eq $value -and $Metric -eq 'firstWindowMs') { continue }
        if ($null -eq $value -or $value -is [string] -or $value -is [bool] -or
            $value -lt 0 -or [double]::IsNaN($value) -or [double]::IsInfinity($value)) {
            throw "Invalid $Metric measurement for '$Title'."
        }
    }

    $maximum = [Math]::Max([double]$values[0], [double]$values[1])
    $delta = Get-Delta $values[0] $values[1] $Change
    $badge = '#343940'
    $ink = '#E5E7EB'
    if ($null -ne $values[1] -and $values[0] -gt $values[1]) {
        $badge = '#324034'
        $ink = '#C8DFC3'
    }

    $rows = for ($i = 0; $i -lt 2; $i++) {
        $label = @('C#', 'Rust')[$i]
        $color = @('#94A3B8', '#C8DFC3')[$i]
        $value = $values[$i]
        $display = 'N/A'
        $width = '0'
        if ($null -ne $value) {
            $display = $value.ToString('0.##', $culture)
            if ($maximum -gt 0) {
                $width = (302.0 * $value / $maximum).ToString('0.####', $culture)
            }
        }
        @"
    <g transform="translate(22 $(68 + 44 * $i))">
      <text y="16" fill="$color">$label</text>
      <rect x="56" width="302" height="20" rx="5" fill="#333333"/>
      <rect x="56" width="$width" height="20" rx="5" fill="$color"/>
      <text x="458" y="16" text-anchor="end" font-weight="600">$display</text>
    </g>
"@
    }
    @"
    <rect width="502" height="158" rx="14" fill="#232323"/>
    <text x="22" y="36" font-size="17" font-weight="600">$([Security.SecurityElement]::Escape($Title))</text>
    <rect x="338" y="14" width="142" height="32" rx="16" fill="$badge"/>
    <text x="409" y="36" text-anchor="middle" font-size="16" font-weight="600" fill="$ink">$([Security.SecurityElement]::Escape($delta))</text>
$($rows -join "`n")
"@
}

function New-Chart([string]$Title, [string[]]$Panels, [string]$Note = '') {
    $height = 472
    $footer = ''
    if ($Note) {
        $height += 36
        $footer = '<text x="28" y="483" fill="#C1C7CF">' + [Security.SecurityElement]::Escape($Note) + '</text>'
    }
    $heading = [Security.SecurityElement]::Escape($Title)
    $grid = for ($i = 0; $i -lt 4; $i++) {
        $x = 28 + 522 * ($i % 2)
        $y = 110 + 176 * [Math]::Floor($i / 2)
        @"
  <g transform="translate($x $y)">
$($Panels[$i])
  </g>
"@
    }
    @"
<svg xmlns="http://www.w3.org/2000/svg" width="1080" height="$height" viewBox="0 0 1080 $height" role="img" aria-labelledby="title">
  <title id="title">PreySense $heading - v3.4.8.5 (C# / .NET 10) vs v4.0.0 (Native Rust)</title>
  <rect width="1080" height="$height" rx="18" fill="#181818"/>
  <g font-family="Segoe UI, -apple-system, sans-serif" font-size="18" fill="#E5E7EB" style="font-variant-numeric:tabular-nums">
  <text x="28" y="47" font-size="30" font-weight="600">$heading</text>
  <text x="28" y="80" fill="#C1C7CF">Same Windows 11 laptop, isolated disposable configs</text>
  <circle cx="737" cy="37" r="7" fill="#94A3B8"/>
  <text x="755" y="43">PreySense v3.4.8.5 (C# / .NET 10)</text>
  <circle cx="737" cy="70" r="7" fill="#C8DFC3"/>
  <text x="755" y="76">PreySense v4.0.0 (Native Rust)</text>
$($grid -join "`n")
  $footer
  </g>
</svg>
"@
}

$memory = New-Chart 'Memory usage' @(
    New-Panel 'Tray-Idle Private RAM (MB)' $tray 'privateMB_avg'
    New-Panel 'Tray-Idle Working Set (MB)' $tray 'workingSetMB_avg'
    New-Panel 'Dashboard Private RAM (MB)' $dashboard 'privateMB_avg'
    New-Panel 'Dashboard Working Set (MB)' $dashboard 'workingSetMB_avg'
)
$runtime = New-Chart 'Startup and runtime' @(
    New-Panel 'Startup to First Window (ms)' $dashboard 'firstWindowMs' 'faster'
    New-Panel 'Tray-Idle Threads' $tray 'threads_avg'
    New-Panel 'Tray-Idle Handles' $tray 'handles_avg'
    New-Panel 'Standalone Executable Size (MB)' $tray 'exeMB' 'smaller'
) 'Executable size only. C# executable + .NET 10 Runtime    |    Native Rust: No runtime needed'

$directory = [IO.Directory]::CreateDirectory($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory))
$utf8 = [Text.UTF8Encoding]::new($false)
[IO.File]::WriteAllText((Join-Path $directory.FullName 'benchmark-memory.svg'), $memory, $utf8)
[IO.File]::WriteAllText((Join-Path $directory.FullName 'benchmark-runtime.svg'), $runtime, $utf8)
