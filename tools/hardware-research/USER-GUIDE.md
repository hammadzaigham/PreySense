# Create a PreySense hardware report

PreySense Probe collects details about your laptop so I can check which controls it supports. You don’t need to change your fan settings or run any tests. Nothing is uploaded automatically.

## Quick start

1. Download the [latest PreySense Probe](https://github.com/hammadzaigham/PreySense-Diagnostics/releases/latest/download/PreySense-Probe.zip). Right-click the ZIP and select **Extract All**.
2. Open the extracted folder and double-click **Create Report**. Windows may show the name as **Create Report.cmd**.
3. Select **Yes** when Windows asks for permission. Wait for the **Reports** folder to open.
4. Find the newest ZIP whose name starts with **PreySense-HardwareReport-**. This is the file to attach.

## Before you share

Check the ZIP and log for personal details such as your Windows username, serial numbers and file paths. Remove private details from the files you upload. Never share `preysense.json`.

[Report a hardware problem](https://github.com/hammadzaigham/PreySense/issues/new?template=hardware_support.yml) or reply to your existing issue. Tell me what you tried and what happened. Attach the report ZIP and `preysense.log` from the folder containing `PreySense.exe`. If the log is missing, paste `%LOCALAPPDATA%\PreySense` into the File Explorer address bar.

## If you get stuck

- **Can’t find Create Report?** Download the latest package and extract it into a new folder.
- **No Reports window?** Look inside the extracted folder for **Reports**. If an error appears, save a screenshot of it.
- **Several ZIP files?** Sort by **Date modified** and pick the newest hardware report. The original `PreySense-Probe.zip` contains the tool itself.
