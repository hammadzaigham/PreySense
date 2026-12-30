param(
    [ValidatePattern('^[a-zA-Z0-9_.-]+$')]
    [string]$Target = "all",
    [ValidatePattern('^[a-zA-Z0-9_.-]+$')]
    [string]$Scenario = "phn16s-71",
    [string]$BaselineDir = ".artifacts/dev/visual-baselines",
    [string]$OutDir = ".artifacts/dev/visual-current",
    [string]$DiffDir = ".artifacts/dev/visual-diff",
    [ValidateRange(0.0, 1.0)]
    [double]$MaxRmse = 0.005,
    [switch]$UpdateBaseline
)

$ErrorActionPreference = "Stop"

$BaselineDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($BaselineDir)
$OutDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
$DiffDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($DiffDir)
if ($OutDir.TrimEnd('\', '/') -eq $BaselineDir.TrimEnd('\', '/')) {
    throw 'Output and baseline directories must be different.'
}

$magick = Get-Command magick -CommandType Application -ErrorAction SilentlyContinue
$magickPath = if ($magick) {
    $magick.Source
} elseif (Test-Path "C:\Program Files\ImageMagick-7.1.2-Q16-HDRI\magick.exe") {
    "C:\Program Files\ImageMagick-7.1.2-Q16-HDRI\magick.exe"
} else {
    throw "ImageMagick (magick.exe) not found. Install via winget install ImageMagick.ImageMagick."
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
New-Item -ItemType Directory -Force -Path $DiffDir | Out-Null

# A fresh staging directory isolates the capture from prior files and the installed config.
$repoRoot = Split-Path -Parent $PSScriptRoot
$stageRelative = '.artifacts/dev/visual-run-' + [guid]::NewGuid().ToString('N')
$stage = Join-Path $repoRoot $stageRelative
New-Item -ItemType Directory -Path $stage -Force | Out-Null
Push-Location -LiteralPath $repoRoot
try {
    & "$PSScriptRoot\Invoke-Cargo.ps1" -ArgsLine "run --locked -p preysense-app --bin PreySense -- --render-bmp=$Target --simulate=$Scenario --out=$stageRelative --config=$stageRelative/preysense.json"
    if ($LASTEXITCODE -ne 0) {
        throw "PreySense --render-bmp failed with exit code $LASTEXITCODE"
    }

    $captured = @(Get-ChildItem -LiteralPath $stage -File -Filter '*.bmp' | Sort-Object Name)
    if ($captured.Count -eq 0) {
        throw 'PreySense produced no BMP files for this run.'
    }
    $rendered = @(foreach ($file in $captured) {
        Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $OutDir $file.Name) -Force -PassThru
    })
} finally {
    Pop-Location
    $resolvedStage = (Resolve-Path -LiteralPath $stage).ProviderPath
    $expectedParent = (Resolve-Path -LiteralPath (Join-Path $repoRoot '.artifacts/dev')).ProviderPath
    if ((Split-Path -Parent $resolvedStage) -eq $expectedParent -and
        (Split-Path -Leaf $resolvedStage) -match '^visual-run-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $resolvedStage -Recurse -Force
    }
}

if ($UpdateBaseline) {
    New-Item -ItemType Directory -Force -Path $BaselineDir | Out-Null
    foreach ($file in $rendered) {
        Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $BaselineDir $file.Name) -Force
    }
    Write-Host "Updated $($rendered.Count) baseline(s) in $BaselineDir"
    exit 0
}

if (-not (Test-Path -LiteralPath $BaselineDir -PathType Container)) {
    throw "Baseline directory $BaselineDir does not exist. Re-run with -UpdateBaseline first."
}

$regressions = 0
if ($Target -eq 'all') {
    $renderedNames = @($rendered | ForEach-Object { $_.Name })
    foreach ($baseline in Get-ChildItem -LiteralPath $BaselineDir -File -Filter '*.bmp') {
        if ($baseline.Name -notin $renderedNames) {
            Write-Warning "Missing capture: $($baseline.Name)"
            $regressions++
        }
    }
}
foreach ($file in $rendered) {
    $baselinePath = Join-Path $BaselineDir $file.Name
    if (-not (Test-Path -LiteralPath $baselinePath -PathType Leaf)) {
        Write-Warning "Missing baseline: $($file.Name)"
        $regressions++
        continue
    }
    $diffPng = Join-Path $DiffDir ([System.IO.Path]::ChangeExtension($file.Name, ".diff.png"))
    $dimensions = @(& $magickPath identify -ping -format '%wx%h\n' $baselinePath $file.FullName)
    if ($LASTEXITCODE -ne 0 -or $dimensions.Count -ne 2) {
        throw "ImageMagick could not read the dimensions of $($file.Name)."
    }
    if ($dimensions[0] -ne $dimensions[1]) {
        Write-Host "FAIL  $($file.Name) dimensions $($dimensions[0]) -> $($dimensions[1])"
        $regressions++
        continue
    }
    $prevEap = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        $metricOut = & $magickPath compare -metric RMSE $baselinePath $file.FullName $diffPng 2>&1
        $compareExit = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevEap
    }
    # Windows PowerShell 5.1 wraps native stderr lines in ErrorRecord objects.
    $rmseText = ($metricOut | ForEach-Object { $_.ToString() }) -join "`n"
    if ($compareExit -notin 0, 1 -or $rmseText -notmatch '^\s*[\d.eE+-]+\s+\(([\d.eE+-]+)\)\s*$') {
        throw "ImageMagick compare failed for $($file.Name) (exit ${compareExit}): $rmseText"
    }
    $normalized = [double]::Parse($Matches[1], [System.Globalization.CultureInfo]::InvariantCulture)
    if ($normalized -gt $MaxRmse) {
        Write-Host ("FAIL  {0,-32} RMSE={1:N6} (> {2}) diff={3}" -f $file.Name, $normalized, $MaxRmse, $diffPng)
        $regressions++
    } else {
        Remove-Item -LiteralPath $diffPng -ErrorAction SilentlyContinue
        Write-Host ("PASS  {0,-32} RMSE={1:N6}" -f $file.Name, $normalized)
    }
}

if ($regressions -gt 0) {
    exit 1
}
Write-Host "All $($rendered.Count) visual regression check(s) passed."
