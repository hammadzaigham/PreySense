import json
import os
from pathlib import Path
import shutil
import subprocess
import unittest


POWERSHELL = shutil.which("pwsh") or shutil.which("powershell")


@unittest.skipUnless(POWERSHELL, "PowerShell is required for collector tests")
class CollectorTests(unittest.TestCase):
    def test_max_fan_measurement_skips_when_starting_mode_is_unknown(self):
        script = r"""
$ErrorActionPreference = 'Stop'
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path (Get-Location) 'Collect-HardwareReport.ps1'), [ref]$null, [ref]$null)
$measurement = $ast.EndBlock.Statements | Where-Object {
    $_ -is [System.Management.Automation.Language.IfStatementAst] -and
    $_.Extent.Text.StartsWith('if ($MeasureFans)')
}
function Get-Process {}
function Invoke-AcerWmiMethod { throw 'Unexpected hardware request' }
$MeasureFans = $true
$FanControlStatus = 'supported'
foreach ($mode in $null, '0xFF') {
    $AcerWmiReport = @{gamingFunction = @{currentMode = $mode}}
    $FansReport = @{maxFanMeasurement = @{status = ''; note = ''; executed = $false}}
    . ([scriptblock]::Create($measurement.Extent.Text))
    Write-Output $FansReport.maxFanMeasurement.status
    Write-Output $FansReport.maxFanMeasurement.executed
}
"""
        result = self.run_collector_fixture(script)
        self.assertEqual(result.stdout.splitlines(), ["unavailable", "False", "unavailable", "False"])

    def test_vbios_version_survives_redaction(self):
        # Load only the pure formatting functions. The collector entry point requires elevation.
        script = r"""
$ErrorActionPreference = 'Stop'
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path (Get-Location) 'Collect-HardwareReport.ps1'), [ref]$null, [ref]$null)
foreach ($name in 'Format-NvidiaSmiRow', 'Protect-RedactedText') {
    $function = $ast.Find({
        param($node)
        $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name
    }, $true)
    . ([scriptblock]::Create($function.Extent.Text))
}
$script:SensitiveLiterals = @()
foreach ($row in 'RTX, 95.07.26.00.26, 621.47', 'RTX, [N/A], 621.47', '192.168.0.1, 95.07.ab.00.26, 621.47') {
    Protect-RedactedText (Format-NvidiaSmiRow $row)
}
"""
        result = self.run_collector_fixture(script)
        self.assertEqual(result.stdout.splitlines(), [
            "RTX, 95-07-26-00-26, 621.47",
            "RTX, [N/A], 621.47",
            "<REDACTED_IP>, 95-07-ab-00-26, 621.47",
        ])

    def test_lighting_discovers_wmi_and_hid_independently_without_writes(self):
        script = r"""
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path (Get-Location) 'Collect-HardwareReport.ps1'), [ref]$null, [ref]$null)
foreach ($name in 'Read-AcerSmbiosLighting', 'Get-AcerWmiLighting', 'Get-KeyboardLighting') {
    $node = $ast.Find({
        param($node)
        $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name
    }, $true)
    . ([scriptblock]::Create($node.Extent.Text))
}
$class = @{CimClassMethods = @{}}
foreach ($name in 'SetGamingKBBacklight', 'SetGamingRgbKb', 'SetGamingLED', 'GetGamingLED') {
    $inputType = if ($name -eq 'SetGamingRgbKb') {'UInt64'} elseif ($name -eq 'GetGamingLED') {'UInt32'} else {'UInt8Array'}
    $outputType = if ($name -eq 'GetGamingLED') {'UInt8Array'} else {'UInt32'}
    $class.CimClassMethods[$name] = @{ Parameters = @(
        @{ Name = 'gmInput'; CimType = $inputType; Qualifiers = @{ In = @{ Value = $true } } }
        @{ Name = 'gmOutput'; CimType = $outputType; Qualifiers = @{ Out = @{ Value = $true } } }
        @{ Name = 'gmReturn'; CimType = 'UInt8'; Qualifiers = @{ Out = @{ Value = $true } } }
    )}
}
function Get-CimInstance {
    param($Namespace, $ClassName, $ErrorAction, $Filter)
    switch ($ClassName) {
        'MSSmBios_RawSMBiosTables' {
            if ($case -eq 'failed') { throw 'SMBIOS read denied' }
            if ($case -in 'wmi', 'combined', 'barFailure', 'extended', 'badSignature') {
                $minor = if ($case -eq 'extended') { 91 } else { 89 }
                @{ SMBiosData = [byte[]](0, 4, 0, 0, 65, 0, 0, 172, 15, 0, 0, 2, $minor, 8, 4, 0, 10, 2, 0, 23, 1, 0, 0, 0) }
            }
        }
        'Win32_PnPEntity' {
            if ($case -in 'hid', 'combined') {
                @{ Name = 'Fixture HID'; Status = 'OK'; Service = 'HidUsb'; HardwareID = @('HID\VID_048D') }
            }
            if ($case -eq 'failed') { throw 'HID enumeration denied' }
        }
        'AcerGamingFunction' { @{ Instance = 1 } }
        default { throw "Unexpected query $ClassName" }
    }
}
function Invoke-CimMethod {
    param($InputObject, $MethodName, $Arguments, $ErrorAction)
    if ($MethodName -ne 'GetGamingLED' -or $Arguments.gmInput -ne 0x10) { throw 'Unexpected lighting operation' }
    if ($case -eq 'barFailure') { throw 'Lightbar query failed' }
    if ($case -eq 'extended') {
        @{ gmReturn = 0; gmOutput = [byte[]](0, 0, 0, 0, 0, 0xFC, 0x3F, 255, 255, 255, 255, 255, 255) }
    }
    else { @{ gmReturn = 0; gmOutput = [byte[]](0, 0, 0, 0, 0, 0xFC, 0xF0, 0xC0, 255) } }
}
$results = [ordered]@{}
foreach ($case in 'wmi', 'hid', 'combined', 'missing', 'failed', 'barFailure', 'extended', 'badSignature') {
    $metadata = if ($case -in 'wmi', 'combined', 'barFailure', 'extended', 'badSignature') { $class }
    if ($case -eq 'badSignature') { $metadata.CimClassMethods.SetGamingRgbKb.Parameters[0].CimType = 'UInt32' }
    $results[$case] = Get-KeyboardLighting -GamingClass $metadata
}
ConvertTo-Json -InputObject $results -Depth 12 -Compress
"""
        reports = json.loads(self.run_collector_fixture(script).stdout)
        for case, status, hid in (
            ("wmi", "supported", "notDetected"),
            ("hid", "unverified", "candidatesDetected"),
            ("combined", "supported", "candidatesDetected"),
            ("missing", "unverified", "notDetected"),
            ("failed", "failed", "failed"),
        ):
            self.assertEqual(reports[case]["status"], status)
            self.assertEqual(reports[case]["hidStatus"], hid)
            self.assertFalse(reports[case]["controlVerified"])
        self.assertEqual(reports["wmi"]["wmi"]["smbios"]["keyboardZoneCount"], 4)
        self.assertEqual(reports["wmi"]["wmi"]["lightbarProbe"]["ledCounts"],
                         {"front": 1, "left": 2, "right": 3, "rear": 0})
        self.assertTrue(reports["wmi"]["wmi"]["lightbarInterfaceDetected"])
        self.assertIn("SMBIOS read denied", reports["failed"]["wmi"]["smbiosError"])
        self.assertEqual(reports["barFailure"]["wmi"]["lightbarProbe"]["status"], "failed")
        self.assertEqual(reports["barFailure"]["wmi"]["keyboardStatus"], "supported")
        self.assertEqual(reports["extended"]["wmi"]["lightbarProbe"]["ledCounts"]["front"], 2)
        self.assertFalse(reports["badSignature"]["wmi"]["methods"]["SetGamingRgbKb"]["signatureMatches"])
        self.assertEqual(reports["badSignature"]["status"], "unverified")
        self.assertEqual(reports["badSignature"]["wmi"]["lightbarProbe"]["status"], "supported")
        self.assertFalse(reports["badSignature"]["wmi"]["lightbarInterfaceDetected"])

    def test_compass_boost_requires_auto_and_restores_after_abort(self):
        script = r"""
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path (Get-Location) 'Collect-HardwareReport.ps1'), [ref]$null, [ref]$null)
$node = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -eq 'Invoke-CompassBoostValidation'
}, $true)
. ([scriptblock]::Create($node.Extent.Text))
function Get-Process {}
function Get-CimInstance { @{ PowerOnline = $true } }
function Start-Sleep {}
function Read-AcerGamingSensor {
    param($SensorId)
    if ($SensorId -in 2, 6) { return 2000 }
    if ($case -eq 'hot' -and $script:behavior -eq 3) { return 76 }
    return 52
}
function Invoke-AcerWmiMethod {
    param($ClassName, $MethodName, $InputValue)
    $output = 0
    $ok = $true
    switch ($MethodName) {
        'GetGamingFanBehavior' {
            $output = if ($InputValue -eq 1) { $script:behavior -shl 8 } else { $script:behavior -shl 14 }
        }
        'GetGamingMiscSetting' { $output = 4 -shl 8 }
        'GetGamingFanSpeed' { $output = if ($case -eq 'mismatch') { 9 -shl 8 } else { 10 -shl 8 } }
        'SetGamingFanBehavior' {
            $script:writes += $InputValue
            if ($InputValue -eq 0xC30009) { $script:behavior = 3 }
            elseif ($case -eq 'restoreFailure') { $ok = $false }
            else { $script:behavior = 1 }
        }
        'SetGamingFanSpeed' {
            $script:writes += $InputValue
            if ($case -eq 'partialFailure' -and $InputValue -eq 0x0A04) { $ok = $false }
        }
        default { throw "Unexpected WMI operation: $MethodName" }
    }
    @{ ok = $ok; outputU64 = $output }
}
$identity = @{ computerSystem = @{model='Predator PHN16-71'}; bios = @{smbiosBiosVersion='V1.20'}; ecVersion='1.05' }
$gaming = @{ methods = @('SetGamingFanBehavior', 'GetGamingFanBehavior', 'SetGamingFanSpeed', 'GetGamingFanSpeed') }
$reports = [ordered]@{}
foreach ($case in 'success', 'notAuto', 'hot', 'mismatch', 'partialFailure', 'restoreFailure') {
    $script:behavior = if ($case -eq 'notAuto') { 2 } else { 1 }
    $script:writes = @()
    $report = Invoke-CompassBoostValidation -Identity $identity -Gaming $gaming
    $reports[$case] = @{ status = $report.status; commands = $script:writes; restored = $report.restoration }
}
ConvertTo-Json -InputObject $reports -Compress -Depth 7
"""
        reports = json.loads(self.run_collector_fixture(script).stdout.splitlines()[-1])
        self.assertEqual(reports["notAuto"]["status"], "skipped")
        self.assertEqual(reports["notAuto"]["commands"], [])
        self.assertEqual(reports["success"]["status"], "sampled")
        self.assertEqual(reports["success"]["commands"], [0xC30009, 0x0A01, 0x0A04, 0x410009])
        for case in ("hot", "mismatch", "partialFailure"):
            self.assertEqual(reports[case]["status"], "failed")
            self.assertEqual(reports[case]["commands"][-1], 0x410009)
            self.assertTrue(reports[case]["restored"]["verified"])
        self.assertEqual(reports["restoreFailure"]["status"], "restore_failed")
        self.assertFalse(reports["restoreFailure"]["restored"]["verified"])

    def test_emira_fan_table_decodes_only_for_matching_firmware(self):
        script = r"""
$ErrorActionPreference = 'Stop'
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path (Get-Location) 'Collect-HardwareReport.ps1'), [ref]$null, [ref]$null)
$node = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -eq 'ConvertFrom-AcerFanTable'
}, $true)
. ([scriptblock]::Create($node.Extent.Text))
# Issue #94 coherent Turbo capture.
$hex = '00ff37003700000000000101053c263c26083408340102054136413609c409c40103ff463b463b0c1c0c1c0004ff4b404b400f0a0f0a0005ff50454e45132413240006ff7f4a524a157c157c0007ff7f7f7f4d177017d40008ff7f7f7f7f177017d40009ff7f7f7f7f177017d4000aff7f7f7f7f177017d4000000000000000000000000'
$bytes = [byte[]]@([regex]::Matches($hex, '..') | ForEach-Object { [Convert]::ToByte($_.Value, 16) })
$identity = @{ computerSystem = @{model='Predator PH16-73'}; bios = @{smbiosBiosVersion='V1.53'}; ecVersion='1.05' }
$valid = ConvertFrom-AcerFanTable $bytes $identity 0x5570
$wrongChip = ConvertFrom-AcerFanTable $bytes $identity 0x5571
$bytes[131] = 1
$badPadding = ConvertFrom-AcerFanTable $bytes $identity 0x5570
ConvertTo-Json -InputObject @{valid=$valid; wrongChip=$wrongChip; badPadding=$badPadding} -Depth 6 -Compress
"""
        report = json.loads(self.run_collector_fixture(script).stdout)
        self.assertIsNone(report["wrongChip"])
        self.assertIsNone(report["badPadding"])
        table = report["valid"]
        self.assertEqual(table["recordSizeBytes"], 11)
        self.assertEqual(len(table["stages"]), 11)
        self.assertEqual(table["terminalCpuTargetRpm"], 6000)
        self.assertEqual(table["terminalGpuTargetRpm"], 6100)
        self.assertIsNone(table["maxCpuRpm"])
        self.assertIsNone(table["maxGpuRpm"])

    def run_collector_fixture(self, script):
        result = subprocess.run(
            [POWERSHELL, "-NoProfile", "-Command", script],
            cwd=Path(__file__).resolve().parent,
            env={key: value for key, value in os.environ.items() if key.casefold() != "psmodulepath"},
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return result
