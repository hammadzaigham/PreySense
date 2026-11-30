# PreySense Xbox Game Bar Widget (Phase 1 Prototype)

> **Status:** Phase 1 UI & Controller-Navigation Prototype — **Simulated State Only**  
> This widget does **not** connect to PreySense IPC or write to EC/RAPL/NVAPI hardware.

## What Phase 1 Includes

- **Official Xbox Game Bar UWP Widget (`Microsoft.Gaming.XboxGameBar` `7.3.2607010`)**:
  - Declares `microsoft.gameBarUIExtension` (`Id="PreySenseWidget"`) in [Package.appxmanifest](Package.appxmanifest).
  - Handles `ms-gamebarwidget` protocol activation in [App.xaml.cs](App.xaml.cs) and creates `XboxGameBarWidget`.
  - Supports pinning (`PinningSupported`), horizontal/vertical resizing (`320x360` min to `720x900` max, `400x560` default), Compact Mode adaptation, and does **not** intercept or remap the Xbox Guide button.
- **Simulated PreySense Tuning Controls**:
  - **Active Game & Profile Management**: Toggleable `Simulate Active Game Session` (`Cyberpunk 2077` vs `No Active Game`), gaming session active indicator, `Save for this game`, `Restore saved profile`, `Restore global config`, and clear visual distinction between temporary session overrides and saved profiles.
  - **Performance Controls**: Mode selector (`Eco`, `Quiet`, `Balanced`, `Performance`, `Turbo`, plus `Custom` badge), `CPU Turbo Boost` toggle, `CPU Sustained Power Limit (PL1)` (`5–300 W`, step `5 W`), `GPU Power Limit` (`5–175 W`, step `5 W`), `Fan Mode` (`Auto`, `Max`, `Custom`) + `Max Fan Speed` quick toggle.
  - **Collapsible Advanced Tuning**: `CPU Boost Power Limit (PL2)` (`5–300 W`, step `5 W`), `CPU Tau` (12 discrete PreySense steps: `Off, 1s, 2s, 4s, 8s, 16s, 32s, 56s, 64s, 128s, 256s, ∞`), `CPU Boost Policy` (7 Windows `PERFBOOSTMODE` options), and `Custom Fan Duty` (`0–100%` CPU & GPU sliders when Fan Mode is `Custom`).
  - **Existing Overlay Integration**: Simulated `Show Performance Overlay` toggle (no duplicate live-metrics overlay).
- **Controller & Compact Mode Usability**:
  - `XYFocusKeyboardNavigation="Enabled"`, `UseSystemFocusVisuals="True"` with `#00AEC7` focus visuals, `ScrollViewer` `IsTabStop="False"`, large hit targets, and `-`/`+` step buttons alongside sliders.

## Prerequisites & Required Workloads

Classic C# UWP (`UAP10.0`) projects **cannot** be built with the standalone .NET SDK (`dotnet build`) alone because the UWP XAML compiler, `.NET Native` toolchain, and `Microsoft.Gaming.XboxGameBar.winmd` UWP targets ship with Visual Studio.

Install **Visual Studio 2022** (or **Visual Studio Build Tools 2022**) with:
1. **Universal Windows Platform development** workload
2. **Windows 10/11 SDK** (`10.0.22621.0` or `10.0.26100.0`; minimum target `10.0.19041.0`)
3. **.NET Native** and **C# UWP** components (included in the UWP workload)

## Build & Local Deployment

### Option A: Visual Studio 2022 (Recommended for Dev)
1. Open `PreySense.GameBar\PreySense.GameBar.csproj` in Visual Studio 2022 (`x64` configuration).
2. Enable **Developer Mode** in Windows: **Settings -> System -> For developers -> Developer Mode**.
3. Build and deploy (**Build -> Deploy Solution** or `F5`). Visual Studio automatically registers the unpacked UWP app via `Add-AppxPackage -Register`.

### Option B: PowerShell Scripts (`PreySense.GameBar\scripts\`)

```powershell
# 1. Build the .msix/.appx package (requires VS 2022 / Build Tools + UWP workload)
.\PreySense.GameBar\scripts\Build-Widget.ps1 -Configuration Release -Platform x64

# 2. Sign with a local self-signed dev cert and sideload
#    Use -TrustCertificate in an elevated PowerShell prompt on first run (prompts for confirmation).
.\PreySense.GameBar\scripts\Install-Widget.ps1 -Mode Sideload -TrustCertificate

# Or, for unpacked inner-loop dev deployment (requires Windows Developer Mode):
.\PreySense.GameBar\scripts\Install-Widget.ps1 -Mode Register -Configuration Debug
```

### Uninstalling

```powershell
.\PreySense.GameBar\scripts\Uninstall-Widget.ps1
# Pass -RemoveCertificate to also delete the CN=PreySenseDev cert from CurrentUser\My
```

## Finding & Pinning the Widget in Xbox Game Bar

1. Press **`Win + G`** to open Xbox Game Bar.
2. Open the **Widget Menu** (top bar icon / `Home` menu).
3. Locate **PreySense** in the widget list and click the **Star** icon to favorite it.
4. Click **PreySense** to open the widget, and optionally click the **Pin** icon in its title bar to keep it visible during gameplay.
