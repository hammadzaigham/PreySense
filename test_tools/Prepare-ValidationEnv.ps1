[CmdletBinding()]
param(
    [string]$ValidationDirectory = 'D:\Development\PreySense\publish\validation',
    [switch]$SkipPublish
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$publishScript = Join-Path $repoRoot '.github\publish.ps1'
$fixtureExe = Join-Path $PSScriptRoot 'fixtures\DevGame.exe'

if (-not (Test-Path -LiteralPath $fixtureExe -PathType Leaf)) {
    throw "Development game fixture executable not found at '$fixtureExe'."
}

$ValidationDirectory = [IO.Path]::GetFullPath($ValidationDirectory)
$distConfig = Join-Path $repoRoot 'dist\preysense.json'
if ($ValidationDirectory -eq [IO.Path]::GetFullPath((Join-Path $repoRoot 'dist'))) {
    throw "Refusing to use 'dist' as the validation directory; use 'publish\validation' so dist/preysense.json is never overwritten."
}

if (-not $SkipPublish) {
    $relativeOutput = $ValidationDirectory
    if ($ValidationDirectory.StartsWith($repoRoot, [StringComparison]::OrdinalIgnoreCase)) {
        $relativeOutput = $ValidationDirectory.Substring($repoRoot.Length).TrimStart('\', '/')
    }
    & powershell -NoProfile -ExecutionPolicy Bypass -File $publishScript -Output $relativeOutput
    if ($LASTEXITCODE -ne 0) {
        throw "Publish to '$relativeOutput' failed with exit code $LASTEXITCODE."
    }
}

$exePath = Join-Path $ValidationDirectory 'PreySense.exe'
if (-not (Test-Path -LiteralPath $exePath -PathType Leaf)) {
    throw "Validation executable not found at '$exePath'."
}

$configPath = Join-Path $ValidationDirectory 'preysense.json'
$seedConfig = [ordered]@{
    SchemaVersion = 3
    Theme = 'Dark'
    Games = [ordered]@{
        Enabled = $true
        ShowPerformanceModeControl = $true
        ShowCpuBoostControl = $true
        ShowCpuPowerLimitControl = $true
        ShowGpuPowerLimitControl = $true
        ScanDirectories = @((Split-Path -Parent $fixtureExe))
        ArtworkCacheEnabled = $true
        SteamGridDbApiKey = $null
        SteamGridDbApiKeyProtected = $null
        Profiles = @(
            [ordered]@{
                Id = 'dev-game-profile'
                DisplayName = 'Dev Game Fixture'
                ExecutablePath = $fixtureExe
                PowerMode = 5
                Enabled = $true
                ApplyCpuLimits = $false
                ApplyGpuLimits = $false
                ApplyCpuBoost = $false
                FanMode = 0
                RuntimeExecutables = @()
            }
        )
    }
}

$seedConfig | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $configPath -Encoding UTF8

[pscustomobject]@{
    ValidationDirectory = $ValidationDirectory
    ExePath = $exePath
    ConfigPath = $configPath
    SeededGameId = 'dev-game-profile'
    FixtureExe = $fixtureExe
    DistConfigUntouched = (Test-Path -LiteralPath $distConfig)
} | ConvertTo-Json -Depth 4
