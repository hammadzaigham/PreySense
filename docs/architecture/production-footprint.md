# PreySense Production Executable Footprint

Measured on `chore/tests-and-docs-consolidation` (`D:/Development/PreySense-wt-tests-docs`, `net10.0-windows`, `Release`).

## Publish Configuration (`.github/publish.ps1`)

The production portable executable is published via:

```powershell
dotnet publish PreySense.Frontend\PreySense.Frontend.csproj `
    -c Release -r win-x64 --self-contained false `
    -p:PublishSingleFile=true `
    -p:IncludeNativeLibrariesForSelfExtract=true `
    -p:DebugType=None -p:DebugSymbols=false
```

Key characteristics:
- **Framework-dependent single-file (`--self-contained false`, `PublishSingleFile=true`):** Relies on the host .NET 10 Windows Desktop Runtime rather than bundling the CLR/WPF runtime (~140+ MB saved).
- **No PDBs (`DebugType=None`, `DebugSymbols=false`):** `PreySense.Core`, `PreySense.Overlay`, and `.github/publish.ps1` strip debug symbols from the published output.
- **No IL trimming (`PublishTrimmed` unset):** WPF (`UseWPF=true`) and `System.Management` / WMI reflection are not trim-safe without extensive rooting annotations.

## Release Build Output Breakdown (`PreySense.Frontend/bin/Release/net10.0-windows`)

| Artifact | Size (bytes) | Size (KB) | Notes |
| --- | ---: | ---: | --- |
| `PreySense.dll` | 1,701,888 | 1,662.0 | WPF views, view models, BAML resources, `appicon.ico`, `en-US` RESX |
| `PreySense.Core.dll` | 1,528,320 | 1,492.5 | Hardware control, EC/driver, config, games, embedded resources |
| `NvAPIWrapper.dll` | 467,968 | 457.0 | NVIDIA NVAPI managed wrapper (`NvAPIWrapper.Net` 0.8.1.101) |
| `runtimes\win\lib\net10.0\System.Management.dll` | 314,680 | 307.3 | Windows WMI runtime implementation |
| `PreySense.exe` (apphost) | 243,200 | 237.5 | Native .NET apphost stub |
| `PreySense.GpuPower.dll` | 166,912 | 163.0 | NVAPI/NVPCF Bank 5 GPU power-cap library |
| `CommunityToolkit.Mvvm.dll` | 146,760 | 143.3 | MVVM source generators / observables |
| `runtimes\win\lib\net10.0\System.ServiceProcess.ServiceController.dll` | 92,472 | 90.3 | Windows service control runtime |
| `PreySense.Overlay.dll` | 77,824 | 76.0 | Native WinForms/GDI+ FPS & telemetry overlay |
| `System.Management.dll` (ref/stub) | 74,504 | 72.8 | Reference/fallback assembly |
| `hi-IN\PreySense.resources.dll` | 61,440 | 60.0 | Hindi satellite assembly |
| `fr-FR\PreySense.resources.dll` | 47,104 | 46.0 | French satellite assembly |
| `es-ES\PreySense.resources.dll` | 46,592 | 45.5 | Spanish satellite assembly |
| `tr-TR\PreySense.resources.dll` | 45,568 | 44.5 | Turkish satellite assembly |
| `zh-CN\PreySense.resources.dll` | 43,520 | 42.5 | Simplified Chinese satellite assembly |
| `System.ServiceProcess.ServiceController.dll` (ref/stub) | 35,080 | 34.3 | Reference/fallback assembly |
| `PreySense.deps.json` + `PreySense.runtimeconfig.json` | 5,920 | 5.8 | Runtime host metadata |

*(Note: `PreySense.pdb` (489,560 B) and `PreySense.GpuPower.pdb` (40,688 B) are present in `bin/Release`, but stripped in `.github/publish.ps1`.)*

### Embedded Resources in `PreySense.Core.dll` (`PreySense.Core/Resources/`)

| Resource | Size (bytes) | Notes |
| --- | ---: | --- |
| `PreySenseDriver.sys` | 50,216 | Signed kernel driver extracted on demand to `%ProgramData%\PreySense\Drivers` |
| `Rgb\OemUsbKeyboardLayouts.json.gz` | 6,184 | Gzip-compressed OEM USB keyboard layouts (uncompressed `OemUsbKeyboardLayouts.json` is 357,799 B — already achieving ~98.3% compression) |

## Safe Optimization Options (Zero Functionality or Startup Regression)

1. **`EnableCompressionInSingleFile=true`:** Compresses managed assemblies inside the single-file bundle; trades a small one-time decompression cost on cold start for ~40–50% smaller `PreySense.exe` download/disk size. Measure cold-start impact before adopting.
2. **Add `DebugType=None` / `DebugSymbols=false` to `PreySense.GpuPower.csproj` in `Release`:** Matches `PreySense.Core.csproj` and `PreySense.Overlay.csproj` so `PreySense.GpuPower.pdb` (40,688 B) is not emitted in Release builds.
3. **Avoid `PublishReadyToRun` unless startup benchmarks justify it:** R2R increases single-file size substantially (often 2–3×) and is unnecessary while cold start is already fast.
4. **Avoid `PublishTrimmed` for WPF/WMI:** WPF BAML reflection and `System.Management` COM interop carry high regression risk without full trimming descriptors.
