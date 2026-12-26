@echo off
setlocal
title PreySense Probe
echo Creating your PreySense hardware report. Nothing is uploaded.
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File "%~dp0Collect-HardwareReport.ps1" -OutputRoot "%~dp0Reports"
if errorlevel 1 (
    echo Could not create the report. Check the message above and try again.
    pause
    exit /b 1
)
echo Review the newest report ZIP before attaching it to your issue.
"%SystemRoot%\explorer.exe" "%~dp0Reports"
