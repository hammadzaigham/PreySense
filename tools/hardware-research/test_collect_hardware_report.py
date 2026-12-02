import os
from pathlib import Path
import shutil
import subprocess
import unittest


POWERSHELL = shutil.which("pwsh") or shutil.which("powershell")


@unittest.skipUnless(POWERSHELL, "PowerShell is required for collector tests")
class CollectorTests(unittest.TestCase):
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
        result = subprocess.run(
            [POWERSHELL, "-NoProfile", "-Command", script],
            cwd=Path(__file__).resolve().parent,
            env={key: value for key, value in os.environ.items() if key.casefold() != "psmodulepath"},
            capture_output=True,
            text=True,
            timeout=30,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), [
            "RTX, 95-07-26-00-26, 621.47",
            "RTX, [N/A], 621.47",
            "<REDACTED_IP>, 95-07-ab-00-26, 621.47",
        ])
