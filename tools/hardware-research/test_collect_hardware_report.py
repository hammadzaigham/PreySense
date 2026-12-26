import json
import os
import shutil
import subprocess
import unittest
from pathlib import Path

POWERSHELL = shutil.which("pwsh") or shutil.which("powershell")


@unittest.skipUnless(POWERSHELL, "PowerShell is required for collector tests")
class CollectorTests(unittest.TestCase):
    def test_ec_discovery_excludes_composite_bus_and_vendor_substrings(self):
        script = r"""
$ErrorActionPreference = 'Stop'
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path (Get-Location) 'Collect-HardwareReport.ps1'), [ref]$null, [ref]$null)
$assignment = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.AssignmentStatementAst] -and
        $node.Left.Extent.Text -eq '$ecPnp'
}, $true)
function Get-SafeCim {
    param($ClassName, $Filter)
    foreach ($id in 'ROOT\CompositeBus', 'ACPI\PNP0C09\0', 'ACPI\VEN_PNP&DEV_0C09\1', 'HID\ENEK5130\0', 'ACPI\PNP0C090\0') {
        @{PNPDeviceID = $id}
    }
}
. ([scriptblock]::Create($assignment.Extent.Text))
$ecPnp | ForEach-Object { $_.PNPDeviceID }
"""
        result = self.run_collector_fixture(script)
        self.assertEqual(result.stdout.splitlines(), [
            r"ACPI\PNP0C09\0", r"ACPI\VEN_PNP&DEV_0C09\1",
        ])

    def test_mux_unknown_is_not_supported(self):
        script = r"""
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path (Get-Location) 'Collect-HardwareReport.ps1'), [ref]$null, [ref]$null)
$classification = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.IfStatementAst] -and
        $node.Extent.Text.StartsWith('if ($null -ne $AcerWmiReport.gamingFunction.gpuMuxMode') -and
        $node.Extent.Text.Contains('$GpuReport.muxDds.status')
}, $true)
$hasNvidia = $true
foreach ($raw in 1, 2, 3, 0, 255, $null) {
    $mux = if ($null -ne $raw) { @{rawByte = $raw} } else { $null }
    $AcerWmiReport = @{gamingFunction = @{gpuMuxMode = $mux}}
    $GpuReport = @{muxDds = @{status = 'unverified'}}
    . ([scriptblock]::Create($classification.Extent.Text))
    $GpuReport.muxDds.status
}
$hasNvidia = $false
$AcerWmiReport.gamingFunction.gpuMuxMode = $null
. ([scriptblock]::Create($classification.Extent.Text))
$GpuReport.muxDds.status
"""
        result = self.run_collector_fixture(script)
        self.assertEqual(result.stdout.splitlines(), [
            "supported", "supported", "supported",
            "unverified", "unverified", "unverified", "unsupported",
        ])

    def test_discovery_native_table_preserves_twelve_record_layout(self):
        script = r"""
$ErrorActionPreference = 'Stop'
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path (Get-Location) 'Collect-HardwareReport.ps1'), [ref]$null, [ref]$null)
$function = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -eq 'ConvertFrom-AcerFanTable'
}, $true)
. ([scriptblock]::Create($function.Extent.Text))
$identity = @{
    computerSystem = @{model = 'Predator PH16-71'}
    baseBoard = @{product = 'Discovery_RTX'}
    bios = @{smbiosBiosVersion = 'V1.16'}
    ecVersion = '1.06'
}
$raw = New-Object byte[] 132
for ($i = 0; $i -lt 12; $i++) {
    $p = $i * 10
    $raw[$p] = $i
    $raw[$p+1] = 255
    $raw[$p+2] = 127
    $raw[$p+4] = 127
    $raw[$p+6] = 0x17
    $raw[$p+7] = 0x0C
    $raw[$p+8] = 0x17
    $raw[$p+9] = 0xD4
}
$raw[120] = 0xA5
$decoded = ConvertFrom-AcerFanTable $raw $identity 0x5570
$decoded | ConvertTo-Json -Depth 5 -Compress
"""
        for model, board in (("PH16-71", "Discovery_RTX"), ("PH18-71", "EQS_RTX")):
            with self.subTest(model=model):
                result = self.run_collector_fixture(
                    script.replace("PH16-71", model).replace("Discovery_RTX", board)
                )
                decoded = json.loads(result.stdout)
                self.assertEqual(decoded["recordSizeBytes"], 10)
                self.assertEqual(len(decoded["stages"]), 12)
                self.assertEqual(decoded["terminalCpuTargetRpm"], 5900)
                self.assertEqual(decoded["terminalGpuTargetRpm"], 6100)

    def test_discovery_decode_rejects_mismatched_board_product(self):
        script = r"""
$ErrorActionPreference = 'Stop'
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path (Get-Location) 'Collect-HardwareReport.ps1'), [ref]$null, [ref]$null)
$function = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -eq 'ConvertFrom-AcerFanTable'
}, $true)
. ([scriptblock]::Create($function.Extent.Text))
$identity = @{
    computerSystem = @{model = 'Predator PH16-71'}
    baseBoard = @{product = 'Other_Board'}
    bios = @{smbiosBiosVersion = 'V1.16'}
    ecVersion = '1.06'
}
$raw = New-Object byte[] 132
for ($i = 0; $i -lt 12; $i++) {
    $p = $i * 10
    $raw[$p] = $i
    $raw[$p+1] = 255
    $raw[$p+2] = 127
    $raw[$p+4] = 127
    $raw[$p+6] = 0x17
    $raw[$p+7] = 0x0C
    $raw[$p+8] = 0x17
    $raw[$p+9] = 0xD4
}
$decoded = ConvertFrom-AcerFanTable $raw $identity 0x5570
if ($null -eq $decoded) { 'null' } else { $decoded | ConvertTo-Json -Depth 5 -Compress }
"""
        for model, board in (("PH16-71", "Other_Board"), ("PH18-71", "Discovery_RTX"), ("PH16-71", "EQS_RTX")):
            with self.subTest(model=model, board=board):
                result = self.run_collector_fixture(
                    script.replace("PH16-71", model).replace("Other_Board", board)
                )
                self.assertEqual(result.stdout.strip(), "null")

    def test_fan_report_keeps_current_readings_without_running_a_fan_test(self):
        script = r"""
$ErrorActionPreference = 'Stop'
$source = Get-Content -LiteralPath ./Collect-HardwareReport.ps1 -Raw
$ast = [System.Management.Automation.Language.Parser]::ParseInput($source, [ref]$null, [ref]$null)
$parameters = $ast.ParamBlock.Parameters | ForEach-Object { $_.Name.VariablePath.UserPath }
if ('MeasureFans' -in $parameters -or 'FanSampleTimeoutSeconds' -in $parameters -or $source.Contains('0x820009')) {
    throw 'Max fan testing must not be offered by the collector.'
}
$ValidateCompassBoost = $false
function Invoke-AcerWmiMethod { throw 'Unexpected hardware request' }
function Write-CollectorLog {}
$AcerWmiReport = @{
    gamingFunction = @{
        present = $true
        methods = @('SetGamingFanBehavior')
        supportedModes = @('Balanced')
        sensors = @{cpuFanRpm = 2100; gpuFanRpm = 1900; cpuTempC = 49; gpuTempC = 47}
    }
    apgeAction = @{present = $false}
}
$start = $source.IndexOf('#region 5. Fan Capabilities')
$end = $source.IndexOf('$Capabilities.Add(', $start)
. ([scriptblock]::Create($source.Substring($start, $end - $start)))
$FansReport | ConvertTo-Json -Depth 6 -Compress
"""
        report = json.loads(self.run_collector_fixture(script).stdout)
        self.assertNotIn("maxFanMeasurement", report)
        self.assertNotIn("compassBoostValidation", report)
        self.assertEqual(report["baselineSensors"]["cpuFanRpm"], 2100)
        self.assertEqual(report["baselineSensors"]["gpuFanRpm"], 1900)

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

    def test_hid_descriptor_reporting_and_read_only_safety(self):
        script = r"""
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path (Get-Location) 'Collect-HardwareReport.ps1'), [ref]$null, [ref]$null)
$descriptorAst = $ast.Find({
    param($node)
    $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -eq 'Get-HidLightingDescriptors'
}, $true)
if (-not $descriptorAst) { throw 'Get-HidLightingDescriptors not found' }
$descriptorText = $descriptorAst.Extent.Text
foreach ($forbidden in 'HidD_SetFeature', 'HidD_SetOutputReport', 'WriteFile') {
    if ($descriptorText -match $forbidden) {
        throw "Forbidden write API found in Get-HidLightingDescriptors: $forbidden"
    }
}
# Compile the embedded C# probe class without enumerating live hardware by extracting its Add-Type block
$csharpMatch = [regex]::Match($descriptorText, "(?s)Add-Type -TypeDefinition @'\r?\n(.*?)\r?\n'@")
if (-not $csharpMatch.Success) { throw 'Embedded C# probe source not found' }
if (-not ('PreySenseHidLightingProbe' -as [type])) {
    Add-Type -TypeDefinition $csharpMatch.Groups[1].Value -Language CSharp -ErrorAction Stop
}
$sanitizedPath = [PreySenseHidLightingProbe]::SanitizePath(
    '\\?\hid#enek5130&col03#5&3a9e8b12&0&0002#{4d1e55b2-f16f-11cf-88cb-001111000030}')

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
            if ($case -in 'wmiZeroHid', 'descriptorFailureWithWmi') {
                @{ SMBiosData = [byte[]](0, 4, 0, 0, 65, 0, 0, 172, 15, 0, 0, 2, 89, 8, 4, 0, 10, 2, 0, 23, 1, 0, 0, 0) }
            }
        }
        'Win32_PnPEntity' {
            if ($case -eq 'descriptorFailureWithPnp') {
                @{ Name = 'Acer Lighting HID'; Status = 'OK'; Service = 'HidUsb'; HardwareID = @('HID\1025174B&Col02') }
            }
        }
        'AcerGamingFunction' { @{ Instance = 1 } }
        default { throw "Unexpected query $ClassName" }
    }
}
function Invoke-CimMethod {
    param($InputObject, $MethodName, $Arguments, $ErrorAction)
    if ($MethodName -ne 'GetGamingLED' -or $Arguments.gmInput -ne 0x10) { throw 'Unexpected lighting write' }
    @{ gmReturn = 0; gmOutput = [byte[]](0, 0, 0, 0, 0, 0xFC, 0xF0, 0xC0, 255) }
}
function Get-HidLightingDescriptors {
    if ($case -in 'descriptorFailureWithWmi', 'descriptorFailureWithPnp', 'descriptorFailureOnly') {
        throw 'SetupDi enumeration failed'
    }
    if ($case -eq 'descriptorOnly') {
        return @(
            [ordered]@{
                enumerationIndex        = 4
                sanitizedPath           = $sanitizedPath
                openSucceeded           = $true
                openWin32Error          = 0
                vendorId                = '0x048D'
                productId               = '0x667B'
                versionNumber           = '0x0001'
                usagePage               = '0xFF5A'
                usage                   = '0x0001'
                inputReportByteLength   = 0
                outputReportByteLength  = 0
                featureReportByteLength = 65
                featureValueCapsCount   = 4
                featureButtonCapsCount  = 0
                featureReportIds        = @('0xA1', '0xA2', '0xA3', '0xA4')
                hasReportA1             = $true
                hasReportA2             = $true
                hasReportA3             = $true
                hasReportA4             = $true
                readOnlyReportA1Hex     = 'A1-02-01-02'
                advertisedTargets       = @('0x01', '0x02')
                reportA1Win32Error      = 0
            }
        )
    }
    return @()
}

$results = [ordered]@{ sanitizedPath = $sanitizedPath; cases = [ordered]@{} }
foreach ($case in 'descriptorOnly', 'wmiZeroHid', 'noWmiZeroHid', 'descriptorFailureWithWmi', 'descriptorFailureWithPnp', 'descriptorFailureOnly') {
    $metadata = if ($case -in 'wmiZeroHid', 'descriptorFailureWithWmi') { $class } else { $null }
    $results.cases[$case] = Get-KeyboardLighting -GamingClass $metadata
}
ConvertTo-Json -InputObject $results -Depth 12 -Compress
"""
        payload = json.loads(self.run_collector_fixture(script).stdout)
        self.assertEqual(
            payload["sanitizedPath"],
            r"\\?\hid#enek5130&col03#<INSTANCE_REDACTED>#{4d1e55b2-f16f-11cf-88cb-001111000030}",
        )
        cases = payload["cases"]

        # Descriptor-only candidate detected cleanly without marking verified
        desc_only = cases["descriptorOnly"]
        self.assertEqual(desc_only["status"], "unverified")
        self.assertEqual(desc_only["hidStatus"], "candidatesDetected")
        self.assertEqual(desc_only["hidDescriptorStatus"], "candidatesDetected")
        self.assertFalse(desc_only["controlVerified"])
        self.assertEqual(len(desc_only["hidDescriptors"]), 1)
        desc = desc_only["hidDescriptors"][0]
        self.assertEqual(desc["usagePage"], "0xFF5A")
        self.assertEqual(desc["featureReportByteLength"], 65)
        self.assertEqual(desc["featureReportIds"], ["0xA1", "0xA2", "0xA3", "0xA4"])
        self.assertTrue(desc["hasReportA1"] and desc["hasReportA4"])
        self.assertEqual(desc["advertisedTargets"], ["0x01", "0x02"])

        # Zero HID candidates must never mark RGB unsupported when WMI/SMBIOS exists or when unverified
        wmi_zero = cases["wmiZeroHid"]
        self.assertEqual(wmi_zero["status"], "supported")
        self.assertEqual(wmi_zero["hidStatus"], "notDetected")
        self.assertEqual(wmi_zero["hidDescriptorStatus"], "notDetected")
        self.assertEqual(wmi_zero["wmi"]["smbios"]["keyboardZoneCount"], 4)
        self.assertFalse(wmi_zero["controlVerified"])

        no_wmi_zero = cases["noWmiZeroHid"]
        self.assertEqual(no_wmi_zero["status"], "unverified")
        self.assertNotEqual(no_wmi_zero["status"], "unsupported")
        self.assertEqual(no_wmi_zero["hidStatus"], "notDetected")
        self.assertFalse(no_wmi_zero["controlVerified"])

        # Descriptor failure preserves independent WMI / PnP discovery
        self.assertEqual(cases["descriptorFailureWithWmi"]["status"], "supported")
        self.assertEqual(cases["descriptorFailureWithWmi"]["hidDescriptorStatus"], "failed")
        self.assertIn("SetupDi enumeration failed", cases["descriptorFailureWithWmi"]["hidDescriptorError"])

        self.assertEqual(cases["descriptorFailureWithPnp"]["status"], "unverified")
        self.assertEqual(cases["descriptorFailureWithPnp"]["hidStatus"], "candidatesDetected")
        self.assertEqual(cases["descriptorFailureWithPnp"]["hidDescriptorStatus"], "failed")

        self.assertEqual(cases["descriptorFailureOnly"]["status"], "failed")
        self.assertEqual(cases["descriptorFailureOnly"]["hidStatus"], "failed")

    def test_redaction_protects_instance_ids_serials_hosts_and_paths(self):
        script = r"""
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path (Get-Location) 'Collect-HardwareReport.ps1'), [ref]$null, [ref]$null)
foreach ($name in 'Add-SensitiveLiteral', 'Protect-RedactedText') {
    $fn = $ast.Find({
        param($node)
        $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name
    }, $true)
    . ([scriptblock]::Create($fn.Extent.Text))
}
$script:SensitiveLiterals = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
Add-SensitiveLiteral -Value 'NHQTESTSERIAL99'
Add-SensitiveLiteral -Value 'PREDATOR-HOST01'
Add-SensitiveLiteral -Value 'Default string'

$samples = [ordered]@{
    hidInterfaceRaw  = Protect-RedactedText '\\?\hid#enek5130&col03#5&3a9e8b12&0&0002#{4d1e55b2-f16f-11cf-88cb-001111000030}'
    hidInterfaceJson = Protect-RedactedText '"\\\\?\\hid#1025174b&col02#4&9f8e7d6c&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}"'
    pnpInstanceRaw   = Protect-RedactedText 'HID\VID_048D&PID_667B&MI_00&COL02\8&1A2B3C4D&0&0001'
    pnpInstanceJson  = Protect-RedactedText '"USB\\VID_048D&PID_667B\\SN987654321"'
    hardwareIdKept   = Protect-RedactedText 'HID\VID_048D&PID_667B&MI_00&COL02'
    acpiRegPathKept  = Protect-RedactedText 'HKLM\HARDWARE\ACPI\DSDT\ACRSYS'
    userPathPlain    = Protect-RedactedText 'C:\Users\alice\Desktop\PreySense-report.zip'
    userPathJson     = Protect-RedactedText '"C:\\Users\\alice\\Desktop\\PreySense-report.zip"'
    userPathSlash    = Protect-RedactedText 'C:/Users/alice/report.zip'
    hostAndSerial    = Protect-RedactedText 'Host PREDATOR-HOST01 serial NHQTESTSERIAL99 share \\FILESRV01\logs ip 10.0.0.42 mac AA:BB:CC:DD:EE:FF oem Default string'
    dashMac          = Protect-RedactedText 'mac AA-BB-CC-DD-EE-FF'
    erm4HexDump      = Protect-RedactedText '01-02-03-04-05-06-07-08-FF-FF-BB-BB'
}
ConvertTo-Json -InputObject $samples -Compress
"""
        redacted = json.loads(self.run_collector_fixture(script).stdout)
        self.assertEqual(
            redacted["hidInterfaceRaw"],
            r"\\?\hid#enek5130&col03#<INSTANCE_REDACTED>#{<REDACTED_UUID>}",
        )
        self.assertNotIn("5&3a9e8b12", redacted["hidInterfaceRaw"])
        self.assertIn("enek5130&col03", redacted["hidInterfaceRaw"])

        self.assertNotIn("4&9f8e7d6c", redacted["hidInterfaceJson"])
        self.assertIn("1025174b&col02", redacted["hidInterfaceJson"])
        self.assertIn("<INSTANCE_REDACTED>", redacted["hidInterfaceJson"])

        self.assertEqual(
            redacted["pnpInstanceRaw"],
            r"HID\VID_048D&PID_667B&MI_00&COL02\<INSTANCE_REDACTED>",
        )
        self.assertEqual(
            redacted["pnpInstanceJson"],
            r'"USB\\VID_048D&PID_667B\\<INSTANCE_REDACTED>"',
        )
        self.assertEqual(redacted["hardwareIdKept"], r"HID\VID_048D&PID_667B&MI_00&COL02")
        self.assertEqual(redacted["acpiRegPathKept"], r"HKLM\HARDWARE\ACPI\DSDT\ACRSYS")
        self.assertEqual(redacted["userPathPlain"], r"C:\Users\<REDACTED>\Desktop\PreySense-report.zip")
        self.assertEqual(redacted["userPathJson"], r'"C:\\Users\\<REDACTED>\\Desktop\\PreySense-report.zip"')
        self.assertEqual(redacted["userPathSlash"], "C:/Users/<REDACTED>/report.zip")

        host_line = redacted["hostAndSerial"]
        self.assertNotIn("PREDATOR-HOST01", host_line)
        self.assertNotIn("NHQTESTSERIAL99", host_line)
        self.assertNotIn("FILESRV01", host_line)
        self.assertNotIn("10.0.0.42", host_line)
        self.assertNotIn("AA:BB:CC:DD:EE:FF", host_line)
        self.assertIn("<REDACTED_HOST>", host_line)
        self.assertIn("<REDACTED_IP>", host_line)
        self.assertIn("<REDACTED_MAC>", host_line)
        self.assertIn("Default string", host_line)
        self.assertEqual(redacted["dashMac"], "mac <REDACTED_MAC>")
        self.assertEqual(redacted["erm4HexDump"], "01-02-03-04-05-06-07-08-FF-FF-BB-BB")

    def run_collector_fixture(self, script):
        if POWERSHELL is None:
            self.skipTest("PowerShell is required for collector tests")
        result = subprocess.run(
            [POWERSHELL, "-NoProfile", "-Command", script],
            check=False,
            cwd=Path(__file__).resolve().parent,
            env={key: value for key, value in os.environ.items() if key.casefold() != "psmodulepath"},
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return result
