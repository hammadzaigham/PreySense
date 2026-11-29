$ErrorActionPreference = 'Stop'
$dll = Join-Path $PSScriptRoot 'bin\Release\net10.0-windows\LightingDiagnostics.dll'
if (Test-Path -LiteralPath $dll) {
    & dotnet $dll
} else {
    & dotnet run --project (Join-Path $PSScriptRoot 'LightingDiagnostics.csproj') -c Release
}
exit $LASTEXITCODE
