<#
.SYNOPSIS
    Generate the self-contained PreySense benchmark SVGs in docs/benchmarks/
    from verified Measure-PreySensePerf.ps1 JSON outputs.
.DESCRIPTION
    Reads tray and dashboard benchmark JSON files, validates every required
    field and invariant (version match, executable size/hash match, non-negative
    finite numbers, exact MiB conversion), and writes:
      - efficiency-overview.svg  (2x2 KPI icon cards + compact comparison table + methodology footer)
      - memory-footprint.svg     (shared 0-40 MiB linear bar chart with min-max range markers)
      - cpu-utilization.svg      (bar-free CPU/I/O stat cards + separate linear Threads and Handles scales)
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\scripts\New-BenchmarkCharts.ps1
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File .\scripts\New-BenchmarkCharts.ps1 `
        -TrayJsonPath .\docs\benchmarks\v4.0.3.5-tray.json `
        -DashboardJsonPath .\docs\benchmarks\v4.0.3.5-dashboard.json `
        -OutputDirectory .\docs\benchmarks
#>
[CmdletBinding()]
param(
    [string]$TrayJsonPath = '',
    [string]$DashboardJsonPath = '',
    [string]$OutputDirectory = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$scriptDir = $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($scriptDir)) {
    $scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
}
if ([string]::IsNullOrWhiteSpace($TrayJsonPath)) {
    $TrayJsonPath = Join-Path $scriptDir '..\docs\benchmarks\v4.0.3.5-tray.json'
}
if ([string]::IsNullOrWhiteSpace($DashboardJsonPath)) {
    $DashboardJsonPath = Join-Path $scriptDir '..\docs\benchmarks\v4.0.3.5-dashboard.json'
}
if ([string]::IsNullOrWhiteSpace($OutputDirectory)) {
    $OutputDirectory = Join-Path $scriptDir '..\docs\benchmarks'
}

$culture = [Globalization.CultureInfo]::InvariantCulture
$utf8NoBom = [Text.UTF8Encoding]::new($false)
$fontStack = "'Segoe UI', -apple-system, BlinkMacSystemFont, Roboto, Helvetica, Arial, sans-serif"

function Escape-Xml([string]$Text) {
    return [Security.SecurityElement]::Escape($Text)
}

function Format-Number([double]$Value, [string]$Format) {
    return $Value.ToString($Format, $culture)
}

function Assert-NonNegativeNumber($Value, [string]$Name) {
    if ($null -eq $Value -or $Value -is [string] -or $Value -is [bool]) {
        throw "Invalid or missing numeric field '$Name'."
    }
    $num = [double]$Value
    if ($num -lt 0 -or [double]::IsNaN($num) -or [double]::IsInfinity($num)) {
        throw "Field '$Name' must be a finite non-negative number (got $num)."
    }
    return $num
}

function Assert-StatsObject($Obj, [string]$Name) {
    if ($null -eq $Obj) {
        throw "Missing stats object '$Name'."
    }
    $avg = Assert-NonNegativeNumber $Obj.avg "$Name.avg"
    $min = Assert-NonNegativeNumber $Obj.min "$Name.min"
    $max = Assert-NonNegativeNumber $Obj.max "$Name.max"
    if ($min -gt $max) {
        throw "Invalid stats range for '$Name': min ($min) > max ($max)."
    }
    return [pscustomobject]@{
        avg = $avg
        min = $min
        max = $max
    }
}

function Read-BenchmarkJson([string]$Path, [string]$Label) {
    if (-not (Test-Path -LiteralPath $Path)) {
        throw "Benchmark JSON not found for ${Label}: $Path"
    }
    $raw = Get-Content -LiteralPath $Path -Raw -Encoding UTF8
    # Strip optional UTF-8 BOM if present
    $raw = $raw.TrimStart([char]0xFEFF)
    $data = $raw | ConvertFrom-Json

    if ([string]::IsNullOrWhiteSpace($data.fileVersion)) {
        throw "Missing fileVersion in $Label JSON."
    }
    if ([string]::IsNullOrWhiteSpace($data.sha256)) {
        throw "Missing sha256 in $Label JSON."
    }
    if (-not $data.samples -or @($data.samples).Count -lt 1) {
        throw "Missing samples array in $Label JSON."
    }

    $samples = @($data.samples)
    $declaredCount = [int](Assert-NonNegativeNumber $data.sampleCount "$Label.sampleCount")
    if ($declaredCount -ne $samples.Count) {
        throw "$Label sampleCount ($declaredCount) does not match samples.Count ($($samples.Count))."
    }

    $ioValues = @()
    foreach ($sample in $samples) {
        $ioValues += (Assert-NonNegativeNumber $sample.ioWriteBytesPerSec "$Label.samples.ioWriteBytesPerSec")
    }
    $ioAvg = ($ioValues | Measure-Object -Average).Average
    $ioZeroCount = @($ioValues | Where-Object { $_ -eq 0 }).Count

    $privateStats = Assert-StatsObject $data.privateMB "$Label.privateMB"
    $workingStats = Assert-StatsObject $data.workingSetMB "$Label.workingSetMB"
    $threadStats  = Assert-StatsObject $data.threads "$Label.threads"
    $handleStats  = Assert-StatsObject $data.handles "$Label.handles"

    $fileSizeBytes = [long](Assert-NonNegativeNumber $data.fileSizeBytes "$Label.fileSizeBytes")
    $sampleSeconds = Assert-NonNegativeNumber $data.sampleSeconds "$Label.sampleSeconds"
    $avgCpuPct = Assert-NonNegativeNumber $data.avgProcessCpuPct "$Label.avgProcessCpuPct"

    return [pscustomobject]@{
        fileVersion   = [string]$data.fileVersion
        sha256        = [string]$data.sha256
        arguments     = [string]$data.arguments
        fileSizeBytes = $fileSizeBytes
        exeMiB        = [double]$fileSizeBytes / 1048576.0
        sampleCount   = $declaredCount
        sampleSeconds = $sampleSeconds
        private       = $privateStats
        working       = $workingStats
        threads       = $threadStats
        handles       = $handleStats
        avgCpuPct     = $avgCpuPct
        ioAvgBps      = [double]$ioAvg
        ioZeroCount   = $ioZeroCount
    }
}

function Format-BytesPerSec([double]$Bps) {
    if ($Bps -eq 0) { return '0 B/s' }
    if ($Bps -lt 1024) { return (Format-Number $Bps '0.#') + ' B/s' }
    if ($Bps -lt 1048576) { return (Format-Number ($Bps / 1024.0) '0.0') + ' KiB/s' }
    return (Format-Number ($Bps / 1048576.0) '0.00') + ' MiB/s'
}

function Format-CpuCompact([double]$Pct) {
    if ($Pct -eq 0) { return '0%' }
    return (Format-Number $Pct '0.00') + '%'
}

function Format-CpuExact([double]$Pct) {
    if ($Pct -eq 0) { return '0%' }
    return (Format-Number $Pct '0.####') + '%'
}

function Get-SimulatedModel([string]$ArgsText) {
    if ($ArgsText -match '--simulate=([A-Za-z0-9_-]+)') {
        return $matches[1].ToUpperInvariant()
    }
    return 'Hardware'
}

function Get-NiceMax([double]$Value, [double]$Step) {
    if ($Value -le 0) { return $Step }
    return [Math]::Ceiling($Value / $Step) * $Step
}

function Get-AxisTickElements([double]$PlotX, [double]$PlotWidth, [double]$AxisTopY, [double]$AxisBottomY, [double]$MaxVal, [int]$TickCount, [string]$UnitSuffix = '') {
    $sb = [Text.StringBuilder]::new()
    for ($i = 0; $i -le $TickCount; $i++) {
        $frac = $i / [double]$TickCount
        $val = $MaxVal * $frac
        $x = $PlotX + ($PlotWidth * $frac)
        $xStr = Format-Number $x '0.##'
        $label = (Format-Number $val '0') + $UnitSuffix
        $anchor = 'middle'
        if ($i -eq 0) { $anchor = 'start' }
        elseif ($i -eq $TickCount) { $anchor = 'end' }
        [void]$sb.Append("  <line class=`"grid`" x1=`"$xStr`" y1=`"$(Format-Number $AxisTopY '0.##')`" x2=`"$xStr`" y2=`"$(Format-Number $AxisBottomY '0.##')`"/>`n")
        [void]$sb.Append("  <text class=`"axis`" x=`"$xStr`" y=`"$(Format-Number ($AxisBottomY + 17) '0.##')`" text-anchor=`"$anchor`">$(Escape-Xml $label)</text>`n")
    }
    return $sb.ToString().TrimEnd("`n")
}

function New-EfficiencyOverviewSvg($Tray, $Dash) {
    $ver = "v$($Tray.fileVersion)"
    $model = Get-SimulatedModel $Tray.arguments
    $exeMiBStr = (Format-Number $Tray.exeMiB '0.00') + ' MiB'
    $exeBytesStr = $Tray.fileSizeBytes.ToString('#,0', $culture) + ' bytes'

    $trayPriv = (Format-Number $Tray.private.avg '0.00') + ' MiB'
    $trayWork = (Format-Number $Tray.working.avg '0.00') + ' MiB'
    $trayCpu = Format-CpuCompact $Tray.avgCpuPct
    $trayThr = Format-Number $Tray.threads.avg '0.0'
    $trayHdl = Format-Number $Tray.handles.avg '0'
    $trayIo = Format-BytesPerSec $Tray.ioAvgBps
    $dashPriv = (Format-Number $Dash.private.avg '0.00') + ' MiB'
    $dashWork = (Format-Number $Dash.working.avg '0.00') + ' MiB'
    $dashCpu = Format-CpuCompact $Dash.avgCpuPct
    $dashThr = Format-Number $Dash.threads.avg '0.0'
    $dashHdl = Format-Number $Dash.handles.avg '0'

    $middot = [char]0x00B7
    $footerLine1 = "Simulated $model $middot Release build"
    $footerLine2 = "Averages $middot $($Tray.sampleCount) tray and $($Dash.sampleCount) dashboard samples"

    $desc = "Measured resource consumption for PreySense $ver Release on Windows in simulated $model mode: $trayPriv idle private memory (tray average, range $(Format-Number $Tray.private.min '0.00') to $(Format-Number $Tray.private.max '0.00') MiB), $trayCpu observed idle CPU, $exeMiBStr ($exeBytesStr) portable executable, $trayIo observed idle disk writes. Comparison table: private memory $trayPriv tray vs $dashPriv dashboard; working set $trayWork vs $dashWork; CPU $trayCpu vs $(Format-CpuExact $Dash.avgCpuPct); threads $trayThr vs $(Format-Number $Dash.threads.avg '0.##'); handles $trayHdl vs $dashHdl. Averages from $($Tray.sampleCount) tray samples over $(Format-Number $Tray.sampleSeconds '0.00') s and $($Dash.sampleCount) dashboard samples over $(Format-Number $Dash.sampleSeconds '0.00') s."

    $svg = @"
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 520 776" width="520" height="776" role="img" aria-labelledby="ov-title ov-desc">
  <title id="ov-title">PreySense $(Escape-Xml $ver) Efficiency Overview</title>
  <desc id="ov-desc">$(Escape-Xml $desc)</desc>
  <defs>
    <style>
      .bg { fill: #0b0e13; stroke: #1e2633; stroke-width: 1; }
      .card { fill: #161b24; stroke: #232b39; stroke-width: 1; }
      .rule { stroke: #1e2633; stroke-width: 1; }
      .row-rule { stroke: #1b2330; stroke-width: 1; }
      .title { font: 700 24px $fontStack; fill: #f8fafc; letter-spacing: -0.4px; }
      .ver { font: 500 19px $fontStack; fill: #94a3b8; font-variant-numeric: tabular-nums; }
      .kpi-green { font: 700 36px $fontStack; fill: #6ee7b7; letter-spacing: -0.6px; font-variant-numeric: tabular-nums; }
      .kpi-white { font: 700 36px $fontStack; fill: #f8fafc; letter-spacing: -0.6px; font-variant-numeric: tabular-nums; }
      .kpi-label { font: 400 18px $fontStack; fill: #bdc8d6; }
      .section { font: 600 23px $fontStack; fill: #f8fafc; letter-spacing: -0.25px; }
      .th { font: 500 18px $fontStack; fill: #b1becf; }
      .td-label { font: 400 19px $fontStack; fill: #e2e8f0; }
      .td-tray { font: 500 19px $fontStack; fill: #6ee7b7; font-variant-numeric: tabular-nums; }
      .td-dash { font: 500 19px $fontStack; fill: #f1f5f9; font-variant-numeric: tabular-nums; }
      .footer { font: 400 18px $fontStack; fill: #b1becf; font-variant-numeric: tabular-nums; }
    </style>
  </defs>

  <!-- Outer container -->
  <rect class="bg" x="0.5" y="0.5" width="519" height="775" rx="20"/>

  <!-- Header -->
  <text class="title" x="28" y="50">Small footprint. Full control.</text>
  <text class="ver" x="492" y="50" text-anchor="end">$(Escape-Xml $ver)</text>

  <!-- 2x2 KPI Icon Cards -->
  <!-- Card 1: Idle private memory -->
  <g transform="translate(28, 74)">
    <rect class="card" width="224" height="144" rx="16"/>
    <g transform="translate(20, 18) scale(1.08)" fill="none" stroke="#6ee7b7" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="2" y="6" width="20" height="10" rx="2"/>
      <path d="M6 16v2.5M10 16v2.5M14 16v2.5M18 16v2.5"/>
      <path d="M6 10h2M11 10h2M16 10h2"/>
    </g>
    <text class="kpi-green" x="20" y="84">$(Escape-Xml $trayPriv)</text>
    <text class="kpi-label" x="20" y="117">Idle private memory</text>
  </g>

  <!-- Card 2: Observed idle CPU -->
  <g transform="translate(268, 74)">
    <rect class="card" width="224" height="144" rx="16"/>
    <g transform="translate(20, 18) scale(1.08)" fill="none" stroke="#6ee7b7" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="4" y="4" width="16" height="16" rx="2"/>
      <rect x="8" y="8" width="8" height="8" rx="1"/>
      <path d="M12 20v2M12 2v2M17 20v2M17 2v2M7 20v2M7 2v2M2 12h2M2 17h2M2 7h2M20 12h2M20 17h2M20 7h2"/>
    </g>
    <text class="kpi-green" x="20" y="84">$(Escape-Xml $trayCpu)</text>
    <text class="kpi-label" x="20" y="117">Observed idle CPU</text>
  </g>

  <!-- Card 3: Portable executable -->
  <g transform="translate(28, 232)">
    <rect class="card" width="224" height="144" rx="16"/>
    <g transform="translate(20, 18) scale(1.08)" fill="none" stroke="#86bfff" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M12 3l8 4.5v9L12 21l-8-4.5v-9L12 3z"/>
      <path d="M12 12l8-4.5M12 12v9M12 12L4 7.5"/>
    </g>
    <text class="kpi-white" x="20" y="84">$(Escape-Xml $exeMiBStr)</text>
    <text class="kpi-label" x="20" y="117">Portable executable</text>
  </g>

  <!-- Card 4: Observed idle writes -->
  <g transform="translate(268, 232)">
    <rect class="card" width="224" height="144" rx="16"/>
    <g transform="translate(20, 18) scale(1.08)" fill="none" stroke="#86bfff" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M22 12H2"/>
      <path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>
      <path d="M6 16h.01M10 16h.01"/>
    </g>
    <text class="kpi-white" x="20" y="84">$(Escape-Xml $trayIo)</text>
    <text class="kpi-label" x="20" y="117">Observed idle writes</text>
  </g>

  <!-- Section Divider -->
  <line class="rule" x1="28" y1="402" x2="492" y2="402"/>

  <!-- Comparison Table -->
  <text class="section" x="28" y="440">Runtime resource consumption</text>

  <text class="th" x="28" y="474">Metric</text>
  <text class="th" x="338" y="474" text-anchor="end">Tray idle</text>
  <text class="th" x="492" y="474" text-anchor="end">Dashboard</text>
  <line class="rule" x1="28" y1="486" x2="492" y2="486"/>

  <!-- Row 1: Private memory -->
  <text class="td-label" x="28" y="513">Private memory</text>
  <text class="td-tray" x="338" y="513" text-anchor="end">$(Escape-Xml $trayPriv)</text>
  <text class="td-dash" x="492" y="513" text-anchor="end">$(Escape-Xml $dashPriv)</text>
  <line class="row-rule" x1="28" y1="526" x2="492" y2="526"/>

  <!-- Row 2: Working set -->
  <text class="td-label" x="28" y="553">Working set</text>
  <text class="td-tray" x="338" y="553" text-anchor="end">$(Escape-Xml $trayWork)</text>
  <text class="td-dash" x="492" y="553" text-anchor="end">$(Escape-Xml $dashWork)</text>
  <line class="row-rule" x1="28" y1="566" x2="492" y2="566"/>

  <!-- Row 3: CPU -->
  <text class="td-label" x="28" y="593">CPU</text>
  <text class="td-tray" x="338" y="593" text-anchor="end">$(Escape-Xml $trayCpu)</text>
  <text class="td-dash" x="492" y="593" text-anchor="end">$(Escape-Xml $dashCpu)</text>
  <line class="row-rule" x1="28" y1="606" x2="492" y2="606"/>

  <!-- Row 4: Threads -->
  <text class="td-label" x="28" y="633">Threads</text>
  <text class="td-tray" x="338" y="633" text-anchor="end">$(Escape-Xml $trayThr)</text>
  <text class="td-dash" x="492" y="633" text-anchor="end">$(Escape-Xml $dashThr)</text>
  <line class="row-rule" x1="28" y1="646" x2="492" y2="646"/>

  <!-- Row 5: Handles -->
  <text class="td-label" x="28" y="673">Handles</text>
  <text class="td-tray" x="338" y="673" text-anchor="end">$(Escape-Xml $trayHdl)</text>
  <text class="td-dash" x="492" y="673" text-anchor="end">$(Escape-Xml $dashHdl)</text>

  <!-- Methodology Footer -->
  <text class="footer" x="28" y="722">$footerLine1</text>
  <text class="footer" x="28" y="749">$footerLine2</text>
</svg>
"@
    return ($svg -replace "`r`n", "`n") + "`n"
}

function New-MemoryFootprintSvg($Tray, $Dash) {
    $ver = "v$($Tray.fileVersion)"
    $model = Get-SimulatedModel $Tray.arguments
    $rawMax = @($Tray.private.max, $Tray.working.max, $Dash.private.max, $Dash.working.max) | Measure-Object -Maximum | Select-Object -ExpandProperty Maximum
    $scaleMax = [Math]::Max(40.0, (Get-NiceMax ([double]$rawMax) 10.0))
    $plotX = 128.0
    $plotWidth = 280.0
    $pxPerMiB = $plotWidth / $scaleMax

    $rows = @(
        @{ label = 'Tray private';  stats = $Tray.private; color = 'bar-green' },
        @{ label = 'Tray working';  stats = $Tray.working; color = 'bar-blue'  },
        @{ label = 'Dash private';  stats = $Dash.private; color = 'bar-green' },
        @{ label = 'Dash working';  stats = $Dash.working; color = 'bar-blue'  }
    )

    $grid = Get-AxisTickElements $plotX $plotWidth 64 236 $scaleMax 4 ' MiB'

    $barSb = [Text.StringBuilder]::new()
    for ($i = 0; $i -lt $rows.Count; $i++) {
        $r = $rows[$i]
        $yCenter = 88 + ($i * 42)
        $barY = $yCenter - 7
        $wAvg = $r.stats.avg * $pxPerMiB
        $xMin = $plotX + ($r.stats.min * $pxPerMiB)
        $xMax = $plotX + ($r.stats.max * $pxPerMiB)
        $valStr = (Format-Number $r.stats.avg '0.00') + ' MiB'
        $rx = if ($wAvg -lt 8) { '2' } else { '4' }

        [void]$barSb.Append("  <text class=`"lbl`" x=`"28`" y=`"$($yCenter + 5)`">$(Escape-Xml $r.label)</text>`n")
        [void]$barSb.Append("  <rect class=`"track`" x=`"$(Format-Number $plotX '0.##')`" y=`"$barY`" width=`"$(Format-Number $plotWidth '0.##')`" height=`"14`" rx=`"4`"/>`n")
        [void]$barSb.Append("  <rect class=`"$($r.color)`" x=`"$(Format-Number $plotX '0.##')`" y=`"$barY`" width=`"$(Format-Number $wAvg '0.##')`" height=`"14`" rx=`"$rx`"/>`n")
        if (($xMax - $xMin) -ge 1.0) {
            [void]$barSb.Append("  <line class=`"range`" x1=`"$(Format-Number $xMin '0.##')`" y1=`"$yCenter`" x2=`"$(Format-Number $xMax '0.##')`" y2=`"$yCenter`"/>`n")
            [void]$barSb.Append("  <line class=`"range`" x1=`"$(Format-Number $xMin '0.##')`" y1=`"$($yCenter - 4)`" x2=`"$(Format-Number $xMin '0.##')`" y2=`"$($yCenter + 4)`"/>`n")
            [void]$barSb.Append("  <line class=`"range`" x1=`"$(Format-Number $xMax '0.##')`" y1=`"$($yCenter - 4)`" x2=`"$(Format-Number $xMax '0.##')`" y2=`"$($yCenter + 4)`"/>`n")
        }
        [void]$barSb.Append("  <text class=`"val`" x=`"492`" y=`"$($yCenter + 5)`" text-anchor=`"end`">$(Escape-Xml $valStr)</text>`n")
    }

    $desc = "Memory footprint for PreySense $ver Release in simulated $model mode on a shared 0 to $(Format-Number $scaleMax '0') MiB linear scale. Tray private average $(Format-Number $Tray.private.avg '0.00') MiB (min $(Format-Number $Tray.private.min '0.00'), max $(Format-Number $Tray.private.max '0.00')); tray working set average $(Format-Number $Tray.working.avg '0.00') MiB (min $(Format-Number $Tray.working.min '0.00'), max $(Format-Number $Tray.working.max '0.00')); dashboard private average $(Format-Number $Dash.private.avg '0.00') MiB (min $(Format-Number $Dash.private.min '0.00'), max $(Format-Number $Dash.private.max '0.00')); dashboard working set average $(Format-Number $Dash.working.avg '0.00') MiB (min $(Format-Number $Dash.working.min '0.00'), max $(Format-Number $Dash.working.max '0.00'))."

    $svg = @"
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 520 338" width="520" height="338" role="img" aria-labelledby="mem-title mem-desc">
  <title id="mem-title">PreySense $(Escape-Xml $ver) Memory Footprint</title>
  <desc id="mem-desc">$(Escape-Xml $desc)</desc>
  <defs>
    <style>
      .bg { fill: #0b0e13; stroke: #1e2633; stroke-width: 1; }
      .heading { font: 600 18px $fontStack; fill: #f8fafc; letter-spacing: -0.2px; }
      .ver { font: 500 13.5px $fontStack; fill: #94a3b8; font-variant-numeric: tabular-nums; }
      .grid { stroke: #1f2836; stroke-width: 1; }
      .axis { font: 400 11.5px $fontStack; fill: #8b98ab; font-variant-numeric: tabular-nums; }
      .lbl { font: 400 13.5px $fontStack; fill: #cbd5e1; }
      .val { font: 500 13.5px $fontStack; fill: #f1f5f9; font-variant-numeric: tabular-nums; }
      .track { fill: #161b24; }
      .bar-green { fill: #6ee7b7; }
      .bar-blue { fill: #86bfff; }
      .range { stroke: #f8fafc; stroke-width: 1.5; stroke-linecap: round; opacity: 0.85; }
      .legend { font: 400 12px $fontStack; fill: #9caab9; }
      .footer { font: 400 12px $fontStack; fill: #8b98ab; font-variant-numeric: tabular-nums; }
    </style>
  </defs>

  <rect class="bg" x="0.5" y="0.5" width="519" height="337" rx="18"/>

  <!-- Header -->
  <text class="heading" x="28" y="42">Memory Footprint</text>
  <text class="ver" x="492" y="42" text-anchor="end">$(Escape-Xml $ver) $([char]0x00B7) MiB (avg)</text>

  <!-- Shared Linear Axis & Grid -->
$grid

  <!-- Bars & Min-Max Whiskers -->
$($barSb.ToString().TrimEnd("`n"))

  <!-- Legend -->
  <circle cx="33" cy="282" r="4.5" fill="#6ee7b7"/>
  <text class="legend" x="44" y="286">Private memory</text>
  <circle cx="155" cy="282" r="4.5" fill="#86bfff"/>
  <text class="legend" x="166" y="286">Working set</text>
  <line x1="258" y1="282" x2="274" y2="282" stroke="#f8fafc" stroke-width="1.5" stroke-linecap="round" opacity="0.85"/>
  <line x1="258" y1="278" x2="258" y2="286" stroke="#f8fafc" stroke-width="1.5" stroke-linecap="round" opacity="0.85"/>
  <line x1="274" y1="278" x2="274" y2="286" stroke="#f8fafc" stroke-width="1.5" stroke-linecap="round" opacity="0.85"/>
  <text class="legend" x="282" y="286">Min&#x2013;max range</text>

  <!-- Footer -->
  <text class="footer" x="28" y="314">Simulated $model $([char]0x00B7) Release $([char]0x00B7) Shared 0&#x2013;$(Format-Number $scaleMax '0') MiB linear scale (n=$($Tray.sampleCount) / n=$($Dash.sampleCount))</text>
</svg>
"@
    return ($svg -replace "`r`n", "`n") + "`n"
}

function New-CpuUtilizationSvg($Tray, $Dash) {
    $ver = "v$($Tray.fileVersion)"
    $model = Get-SimulatedModel $Tray.arguments

    $trayCpuExact = Format-CpuExact $Tray.avgCpuPct
    $dashCpuExact = Format-CpuExact $Dash.avgCpuPct
    $trayIo = Format-BytesPerSec $Tray.ioAvgBps
    $dashIo = Format-BytesPerSec $Dash.ioAvgBps

    $thrScaleMax = [Math]::Max(20.0, (Get-NiceMax ([Math]::Max($Tray.threads.max, $Dash.threads.max)) 10.0))
    $hdlScaleMax = [Math]::Max(400.0, (Get-NiceMax ([Math]::Max($Tray.handles.max, $Dash.handles.max)) 100.0))

    $plotX = 118.0
    $plotWidth = 286.0

    # Threads panel (y 216..270)
    $thrGrid = Get-AxisTickElements $plotX $plotWidth 212 272 $thrScaleMax 4 ''
    $thrTrayW = $Tray.threads.avg * ($plotWidth / $thrScaleMax)
    $thrDashW = $Dash.threads.avg * ($plotWidth / $thrScaleMax)
    $thrTrayMinX = $plotX + ($Tray.threads.min * ($plotWidth / $thrScaleMax))
    $thrTrayMaxX = $plotX + ($Tray.threads.max * ($plotWidth / $thrScaleMax))
    $thrDashMinX = $plotX + ($Dash.threads.min * ($plotWidth / $thrScaleMax))
    $thrDashMaxX = $plotX + ($Dash.threads.max * ($plotWidth / $thrScaleMax))

    # Handles panel (y 336..390)
    $hdlGrid = Get-AxisTickElements $plotX $plotWidth 336 396 $hdlScaleMax 4 ''
    $hdlTrayW = $Tray.handles.avg * ($plotWidth / $hdlScaleMax)
    $hdlDashW = $Dash.handles.avg * ($plotWidth / $hdlScaleMax)

    $hdlConstant = ($Tray.handles.min -eq $Tray.handles.max -and $Dash.handles.min -eq $Dash.handles.max)
    $hdlSubtitle = if ($hdlConstant) {
        "0&#x2013;$(Format-Number $hdlScaleMax '0') linear scale (constant across run)"
    } else {
        "0&#x2013;$(Format-Number $hdlScaleMax '0') linear scale (min&#x2013;max whisker)"
    }
    $hdlTrayWhisker = ''
    $hdlDashWhisker = ''
    $hdlTrayValExtra = ''
    $hdlDashValExtra = ''
    if (-not $hdlConstant) {
        $htMinX = $plotX + ($Tray.handles.min * ($plotWidth / $hdlScaleMax))
        $htMaxX = $plotX + ($Tray.handles.max * ($plotWidth / $hdlScaleMax))
        $hdMinX = $plotX + ($Dash.handles.min * ($plotWidth / $hdlScaleMax))
        $hdMaxX = $plotX + ($Dash.handles.max * ($plotWidth / $hdlScaleMax))
        if (($htMaxX - $htMinX) -ge 1.0) {
            $hdlTrayWhisker = "  <line class=`"range`" x1=`"$(Format-Number $htMinX '0.##')`" y1=`"352`" x2=`"$(Format-Number $htMaxX '0.##')`" y2=`"352`"/>"
        }
        if (($hdMaxX - $hdMinX) -ge 1.0) {
            $hdlDashWhisker = "  <line class=`"range`" x1=`"$(Format-Number $hdMinX '0.##')`" y1=`"380`" x2=`"$(Format-Number $hdMaxX '0.##')`" y2=`"380`"/>"
        }
        $hdlTrayValExtra = " <tspan class=`"val-sub`">($(Format-Number $Tray.handles.min '0')&#x2013;$(Format-Number $Tray.handles.max '0'))</tspan>"
        $hdlDashValExtra = " <tspan class=`"val-sub`">($(Format-Number $Dash.handles.min '0')&#x2013;$(Format-Number $Dash.handles.max '0'))</tspan>"
    }

    $cpuFooter = if ($Tray.avgCpuPct -eq 0 -or $Dash.avgCpuPct -eq 0) {
        "Simulated $model $([char]0x00B7) Release $([char]0x00B7) 0% CPU reflects sampling resolution"
    } else {
        "Simulated $model $([char]0x00B7) Release $([char]0x00B7) Average process resource use"
    }

    $desc = "CPU and runtime overhead for PreySense $ver Release in simulated $model mode. Observed process CPU (no bar scaling): tray idle $trayCpuExact, dashboard $dashCpuExact (average percent of total logical CPU). Observed disk writes: tray idle $trayIo, dashboard $dashIo across all sampled intervals. Threads on a separate 0 to $(Format-Number $thrScaleMax '0') linear scale: tray $(Format-Number $Tray.threads.avg '0.0') (range $(Format-Number $Tray.threads.min '0') to $(Format-Number $Tray.threads.max '0')), dashboard $(Format-Number $Dash.threads.avg '0.0') (range $(Format-Number $Dash.threads.min '0') to $(Format-Number $Dash.threads.max '0')). Handles on a separate 0 to $(Format-Number $hdlScaleMax '0') linear scale: tray $(Format-Number $Tray.handles.avg '0'), dashboard $(Format-Number $Dash.handles.avg '0')."

    $svg = @"
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 520 462" width="520" height="462" role="img" aria-labelledby="cpu-title cpu-desc">
  <title id="cpu-title">PreySense $(Escape-Xml $ver) CPU &amp; Runtime Overhead</title>
  <desc id="cpu-desc">$(Escape-Xml $desc)</desc>
  <defs>
    <style>
      .bg { fill: #0b0e13; stroke: #1e2633; stroke-width: 1; }
      .card { fill: #161b24; stroke: #232b39; stroke-width: 1; }
      .heading { font: 600 18px $fontStack; fill: #f8fafc; letter-spacing: -0.2px; }
      .ver { font: 500 13.5px $fontStack; fill: #94a3b8; font-variant-numeric: tabular-nums; }
      .card-title { font: 600 13px $fontStack; fill: #cbd5e1; }
      .stat-lbl { font: 400 13px $fontStack; fill: #9caab9; }
      .stat-green { font: 600 16px $fontStack; fill: #6ee7b7; font-variant-numeric: tabular-nums; }
      .stat-white { font: 600 16px $fontStack; fill: #f8fafc; font-variant-numeric: tabular-nums; }
      .card-note { font: 400 11.5px $fontStack; fill: #8b98ab; }
      .panel-title { font: 600 14px $fontStack; fill: #f1f5f9; }
      .panel-scale { font: 400 12px $fontStack; fill: #8b98ab; font-variant-numeric: tabular-nums; }
      .grid { stroke: #1f2836; stroke-width: 1; }
      .axis { font: 400 11.5px $fontStack; fill: #8b98ab; font-variant-numeric: tabular-nums; }
      .lbl { font: 400 13px $fontStack; fill: #cbd5e1; }
      .val { font: 500 13px $fontStack; fill: #f1f5f9; font-variant-numeric: tabular-nums; }
      .val-sub { font: 400 11px $fontStack; fill: #8b98ab; font-variant-numeric: tabular-nums; }
      .track { fill: #161b24; }
      .bar-green { fill: #6ee7b7; }
      .bar-blue { fill: #86bfff; }
      .range { stroke: #f8fafc; stroke-width: 1.5; stroke-linecap: round; opacity: 0.85; }
      .footer { font: 400 12px $fontStack; fill: #8b98ab; font-variant-numeric: tabular-nums; }
    </style>
  </defs>

  <rect class="bg" x="0.5" y="0.5" width="519" height="461" rx="18"/>

  <!-- Header -->
  <text class="heading" x="28" y="42">CPU &amp; Runtime Overhead</text>
  <text class="ver" x="492" y="42" text-anchor="end">$(Escape-Xml $ver)</text>

  <!-- Observed CPU Stat Card (no arbitrary progress bars) -->
  <g transform="translate(28, 60)">
    <rect class="card" width="224" height="106" rx="14"/>
    <text class="card-title" x="16" y="26">Observed process CPU</text>
    <text class="stat-lbl" x="16" y="52">Tray idle</text>
    <text class="stat-green" x="208" y="53" text-anchor="end">$(Escape-Xml $trayCpuExact)</text>
    <text class="stat-lbl" x="16" y="76">Dashboard</text>
    <text class="stat-white" x="208" y="77" text-anchor="end">$(Escape-Xml $dashCpuExact)</text>
    <text class="card-note" x="16" y="95">Avg % of total logical CPU</text>
  </g>

  <!-- Observed Disk Writes Stat Card (no arbitrary progress bars) -->
  <g transform="translate(268, 60)">
    <rect class="card" width="224" height="106" rx="14"/>
    <text class="card-title" x="16" y="26">Observed disk writes</text>
    <text class="stat-lbl" x="16" y="52">Tray idle</text>
    <text class="stat-green" x="208" y="53" text-anchor="end">$(Escape-Xml $trayIo)</text>
    <text class="stat-lbl" x="16" y="76">Dashboard</text>
    <text class="stat-white" x="208" y="77" text-anchor="end">$(Escape-Xml $dashIo)</text>
    <text class="card-note" x="16" y="95">Across all sampled intervals</text>
  </g>

  <!-- Separate Linear Panel A: Threads -->
  <text class="panel-title" x="28" y="198">Threads</text>
  <text class="panel-scale" x="492" y="198" text-anchor="end">0&#x2013;$(Format-Number $thrScaleMax '0') linear scale (min&#x2013;max whisker)</text>
$thrGrid

  <text class="lbl" x="28" y="233">Tray idle</text>
  <rect class="track" x="$(Format-Number $plotX '0.##')" y="221" width="$(Format-Number $plotWidth '0.##')" height="14" rx="4"/>
  <rect class="bar-green" x="$(Format-Number $plotX '0.##')" y="221" width="$(Format-Number $thrTrayW '0.##')" height="14" rx="4"/>
  <line class="range" x1="$(Format-Number $thrTrayMinX '0.##')" y1="228" x2="$(Format-Number $thrTrayMaxX '0.##')" y2="228"/>
  <line class="range" x1="$(Format-Number $thrTrayMinX '0.##')" y1="224" x2="$(Format-Number $thrTrayMinX '0.##')" y2="232"/>
  <line class="range" x1="$(Format-Number $thrTrayMaxX '0.##')" y1="224" x2="$(Format-Number $thrTrayMaxX '0.##')" y2="232"/>
  <text class="val" x="492" y="233" text-anchor="end">$(Format-Number $Tray.threads.avg '0.0') <tspan class="val-sub">($(Format-Number $Tray.threads.min '0')&#x2013;$(Format-Number $Tray.threads.max '0'))</tspan></text>

  <text class="lbl" x="28" y="261">Dashboard</text>
  <rect class="track" x="$(Format-Number $plotX '0.##')" y="249" width="$(Format-Number $plotWidth '0.##')" height="14" rx="4"/>
  <rect class="bar-blue" x="$(Format-Number $plotX '0.##')" y="249" width="$(Format-Number $thrDashW '0.##')" height="14" rx="4"/>
  <line class="range" x1="$(Format-Number $thrDashMinX '0.##')" y1="256" x2="$(Format-Number $thrDashMaxX '0.##')" y2="256"/>
  <line class="range" x1="$(Format-Number $thrDashMinX '0.##')" y1="252" x2="$(Format-Number $thrDashMinX '0.##')" y2="260"/>
  <line class="range" x1="$(Format-Number $thrDashMaxX '0.##')" y1="252" x2="$(Format-Number $thrDashMaxX '0.##')" y2="260"/>
  <text class="val" x="492" y="261" text-anchor="end">$(Format-Number $Dash.threads.avg '0.0') <tspan class="val-sub">($(Format-Number $Dash.threads.min '0')&#x2013;$(Format-Number $Dash.threads.max '0'))</tspan></text>

  <!-- Separate Linear Panel B: Handles -->
  <text class="panel-title" x="28" y="322">Handles</text>
  <text class="panel-scale" x="492" y="322" text-anchor="end">$hdlSubtitle</text>
$hdlGrid

  <text class="lbl" x="28" y="357">Tray idle</text>
  <rect class="track" x="$(Format-Number $plotX '0.##')" y="345" width="$(Format-Number $plotWidth '0.##')" height="14" rx="4"/>
  <rect class="bar-green" x="$(Format-Number $plotX '0.##')" y="345" width="$(Format-Number $hdlTrayW '0.##')" height="14" rx="4"/>
$hdlTrayWhisker
  <text class="val" x="492" y="357" text-anchor="end">$(Format-Number $Tray.handles.avg '0')$hdlTrayValExtra</text>

  <text class="lbl" x="28" y="385">Dashboard</text>
  <rect class="track" x="$(Format-Number $plotX '0.##')" y="373" width="$(Format-Number $plotWidth '0.##')" height="14" rx="4"/>
  <rect class="bar-blue" x="$(Format-Number $plotX '0.##')" y="373" width="$(Format-Number $hdlDashW '0.##')" height="14" rx="4"/>
$hdlDashWhisker
  <text class="val" x="492" y="385" text-anchor="end">$(Format-Number $Dash.handles.avg '0')$hdlDashValExtra</text>

  <!-- Footer -->
  <text class="footer" x="28" y="438">$cpuFooter</text>
</svg>
"@
    return ($svg -replace "`r`n", "`n") + "`n"
}

$tray = Read-BenchmarkJson $TrayJsonPath 'tray'
$dash = Read-BenchmarkJson $DashboardJsonPath 'dashboard'

if ($tray.fileVersion -ne $dash.fileVersion) {
    throw "Version mismatch: tray=$($tray.fileVersion), dashboard=$($dash.fileVersion)."
}
if ($tray.sha256 -ne $dash.sha256) {
    throw "Executable SHA-256 mismatch between tray and dashboard JSON."
}
if ($tray.fileSizeBytes -ne $dash.fileSizeBytes) {
    throw "Executable fileSizeBytes mismatch between tray and dashboard JSON."
}

$outDirInfo = [IO.Directory]::CreateDirectory($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory))

$outputs = @(
    @{ name = 'efficiency-overview.svg'; content = (New-EfficiencyOverviewSvg $tray $dash) },
    @{ name = 'memory-footprint.svg';    content = (New-MemoryFootprintSvg $tray $dash) },
    @{ name = 'cpu-utilization.svg';     content = (New-CpuUtilizationSvg $tray $dash) }
)

foreach ($item in $outputs) {
    $path = Join-Path $outDirInfo.FullName $item.name
    [IO.File]::WriteAllText($path, $item.content, $utf8NoBom)
    Write-Output "Wrote $path ($($item.content.Length) chars)"
}
